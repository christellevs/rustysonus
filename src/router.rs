//! Asks the home router to let friends in, so nobody has to forward a port by hand.

use crate::local_link::gateway;
use igd_next::{AddPortError, Gateway, PortMappingProtocol::UDP, SearchOptions, search_gateway};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Seconds the router keeps the port open if we vanish without closing it.
const LEASE: u32 = 3600;
const NOTE: &str = "RustySonus";

#[derive(Clone, Debug, PartialEq)]
pub enum Reach {
    Trying,
    /// Reachable from the internet at this address, as far as the router says.
    Open(SocketAddrV4),
    Closed(String),
}

/// Where to look for the router. Tests point this at a pretend one.
#[derive(Clone)]
pub struct Where {
    pub pmp: Option<SocketAddr>,
    pub upnp: SocketAddr,
    /// Routers are normally distrusted when they claim to be this computer.
    pub trust: Vec<IpAddr>,
}

impl Where {
    pub fn home() -> Self {
        let gw = gateway().and_then(|g| g.parse::<Ipv4Addr>().ok());
        Self { pmp: gw.map(|g| (g, 5351).into()), upnp: ([239, 255, 255, 250], 1900).into(), trust: vec![] }
    }
}

/// Keeps a port open until dropped.
pub struct Opening {
    state: Arc<Mutex<Reach>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Opening {
    pub fn start(at: Option<Where>, me: Ipv4Addr, port: u16) -> Self {
        let state = Arc::new(Mutex::new(Reach::Trying));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (state.clone(), stop.clone());
        let thread = thread::spawn(move || {
            let at = at.unwrap_or_else(Where::home);
            let mut open: Option<Mapping> = None;
            while !sp.load(Relaxed) {
                let r = match &open {
                    Some(m) => m.renew(me, port).map(|_| m.outside),
                    None => Mapping::new(&at, me, port).map(|m| open.insert(m).outside),
                };
                let good = r.is_ok();
                *st.lock().unwrap() = r.map_or_else(Reach::Closed, Reach::Open);
                if !good {
                    open = None;
                }
                let next = Instant::now() + Duration::from_secs(if good { LEASE as u64 / 3 } else { 60 });
                while Instant::now() < next && !sp.load(Relaxed) {
                    thread::park_timeout(Duration::from_secs(1));
                }
            }
            if let Some(m) = open {
                m.close(port);
            }
        });
        Self { state, stop, thread: Some(thread) }
    }

    pub fn reach(&self) -> Reach {
        self.state.lock().unwrap().clone()
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        let t = self.thread.take().unwrap();
        t.thread().unpark();
        // While still searching nothing is open yet, and the thread closes whatever it finds.
        if matches!(self.reach(), Reach::Open(_)) {
            let _ = t.join();
        }
    }
}

enum Via {
    Pmp(SocketAddr),
    Upnp(Box<Gateway>),
}

struct Mapping {
    via: Via,
    outside: SocketAddrV4,
}

fn usable(ip: Ipv4Addr) -> Result<Ipv4Addr, String> {
    let o = ip.octets();
    let shared = o[0] == 100 && (64..128).contains(&o[1]);
    if ip.is_private() || shared || ip.is_unspecified() || ip.is_loopback() || ip.is_link_local() {
        return Err("your router is itself behind another one, often the internet provider's".into());
    }
    Ok(ip)
}

fn ask(to: SocketAddr, msg: &[u8], len: usize) -> io::Result<Vec<u8>> {
    let s = UdpSocket::bind("0.0.0.0:0")?;
    s.connect(to)?;
    let mut b = [0; 64];
    for wait in [150, 300, 600] {
        s.send(msg)?;
        s.set_read_timeout(Some(Duration::from_millis(wait)))?;
        if let Ok(n) = s.recv(&mut b)
            && n >= len
            && b[1] == msg[1] | 0x80
        {
            return if b[2..4] == [0, 0] { Ok(b[..n].to_vec()) } else { Err(io::Error::other("the router refused")) };
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

/// NAT-PMP, RFC 6886. Returns the outside port.
fn pmp_map(gw: SocketAddr, port: u16, secs: u32) -> io::Result<u16> {
    let mut m = vec![0, 1, 0, 0];
    m.extend(port.to_be_bytes());
    m.extend(if secs == 0 { 0 } else { port }.to_be_bytes());
    m.extend(secs.to_be_bytes());
    let r = ask(gw, &m, 16)?;
    Ok(u16::from_be_bytes([r[10], r[11]]))
}

fn pmp_outside(gw: SocketAddr) -> io::Result<Ipv4Addr> {
    let r = ask(gw, &[0, 0], 12)?;
    Ok(Ipv4Addr::new(r[8], r[9], r[10], r[11]))
}

fn upnp(at: &Where) -> Result<(Gateway, Ipv4Addr), String> {
    let mut o = SearchOptions::default();
    o.broadcast_address = at.upnp;
    o.allowed_gateway_ips = at.trust.clone();
    o.timeout = Some(Duration::from_secs(4));
    o.single_search_timeout = Some(Duration::from_secs(3));
    let g = search_gateway(o).map_err(|_| "your router does not open ports by itself, or that setting (UPnP) is off")?;
    match g.get_external_ip() {
        Ok(IpAddr::V4(ip)) => Ok((g, ip)),
        _ => Err("your router did not say what its internet address is".into()),
    }
}

impl Mapping {
    fn new(at: &Where, me: Ipv4Addr, port: u16) -> Result<Self, String> {
        if let Some(gw) = at.pmp
            && let Ok(ip) = pmp_outside(gw)
        {
            let ip = usable(ip)?;
            if let Ok(p) = pmp_map(gw, port, LEASE) {
                return Ok(Self { via: Via::Pmp(gw), outside: SocketAddrV4::new(ip, p) });
            }
        }
        let (g, ip) = upnp(at)?;
        let ip = usable(ip)?;
        let p = upnp_map(&g, me, port)?;
        Ok(Self { via: Via::Upnp(Box::new(g)), outside: SocketAddrV4::new(ip, p) })
    }

    fn renew(&self, me: Ipv4Addr, port: u16) -> Result<(), String> {
        let p = match &self.via {
            Via::Pmp(gw) => pmp_map(*gw, port, LEASE).map_err(|e| e.to_string())?,
            Via::Upnp(g) => upnp_map(g, me, port)?,
        };
        if p == self.outside.port() { Ok(()) } else { Err("the router changed its mind".into()) }
    }

    fn close(&self, port: u16) {
        match &self.via {
            Via::Pmp(gw) => _ = pmp_map(*gw, port, 0),
            Via::Upnp(g) => _ = g.remove_port(UDP, self.outside.port()),
        }
    }
}

fn upnp_map(g: &Gateway, me: Ipv4Addr, port: u16) -> Result<u16, String> {
    let to = SocketAddr::from((me, port));
    match g.add_port(UDP, port, to, LEASE, NOTE) {
        Ok(()) => return Ok(port),
        // Some routers only know "until told otherwise".
        Err(AddPortError::OnlyPermanentLeasesSupported) => {
            if g.add_port(UDP, port, to, 0, NOTE).is_ok() {
                return Ok(port);
            }
        }
        Err(_) => {}
    }
    g.add_any_port(UDP, to, LEASE, NOTE).map_err(|_| "your router refused to open a port".into())
}

/// Looks, without changing anything.
pub fn check() -> Result<(&'static str, Ipv4Addr), String> {
    let at = Where::home();
    if let Some(Ok(ip)) = at.pmp.map(pmp_outside) {
        return usable(ip).map(|ip| ("NAT-PMP", ip));
    }
    usable(upnp(&at)?.1).map(|ip| ("UPnP", ip))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    const ME: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 20);

    fn wait(o: &Opening) -> Reach {
        let t = Instant::now();
        while o.reach() == Reach::Trying && t.elapsed() < Duration::from_secs(10) {
            thread::sleep(Duration::from_millis(10));
        }
        o.reach()
    }

    fn nowhere() -> SocketAddr {
        ([127, 0, 0, 1], 9).into()
    }

    fn pretend_pmp(ip: [u8; 4]) -> (SocketAddr, Arc<Mutex<Vec<u32>>>) {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        let (at, log) = (s.local_addr().unwrap(), Arc::new(Mutex::new(vec![])));
        let l = log.clone();
        thread::spawn(move || {
            let mut b = [0; 64];
            while let Ok((n, from)) = s.recv_from(&mut b) {
                let mut r = vec![0, b[1] | 0x80, 0, 0, 0, 0, 0, 1];
                if n == 2 {
                    r.extend(ip);
                } else {
                    l.lock().unwrap().push(u32::from_be_bytes(b[8..12].try_into().unwrap()));
                    r.extend(&b[4..12]);
                }
                s.send_to(&r, from).unwrap();
            }
        });
        (at, log)
    }

    #[test]
    fn opens_and_closes_with_nat_pmp() {
        let (gw, log) = pretend_pmp([203, 0, 113, 9]);
        let o = Opening::start(Some(Where { pmp: Some(gw), upnp: nowhere(), trust: vec![] }), ME, 47900);
        assert_eq!(wait(&o), Reach::Open("203.0.113.9:47900".parse().unwrap()));
        drop(o);
        assert_eq!(*log.lock().unwrap(), [LEASE, 0]);
    }

    #[test]
    fn notices_a_shared_internet_address() {
        let (gw, log) = pretend_pmp([100, 70, 1, 2]);
        let o = Opening::start(Some(Where { pmp: Some(gw), upnp: nowhere(), trust: vec![] }), ME, 47900);
        assert!(matches!(wait(&o), Reach::Closed(_)));
        assert!(log.lock().unwrap().is_empty());
    }

    #[test]
    fn opens_and_closes_with_upnp() {
        let web = TcpListener::bind("127.0.0.1:0").unwrap();
        let ssdp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let (at, web_at) = (ssdp.local_addr().unwrap(), web.local_addr().unwrap());
        thread::spawn(move || {
            let mut b = [0; 1024];
            while let Ok((_, from)) = ssdp.recv_from(&mut b) {
                let r = format!("HTTP/1.1 200 OK\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\nLOCATION: http://{web_at}/root.xml\r\n\r\n");
                ssdp.send_to(r.as_bytes(), from).unwrap();
            }
        });
        let log = Arc::new(Mutex::new(vec![]));
        let l = log.clone();
        thread::spawn(move || {
            const KIND: &str = "urn:schemas-upnp-org:service:WANIPConnection:1";
            for mut c in web.incoming().flatten() {
                c.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
                let (mut q, mut b) = (vec![], [0; 4096]);
                while let Ok(n) = c.read(&mut b)
                    && n > 0
                {
                    q.extend(&b[..n]);
                }
                let q = String::from_utf8_lossy(&q);
                let arg = |name: &str, v: &str| format!("<argument><name>{name}</name><direction>{v}</direction><relatedStateVariable>x</relatedStateVariable></argument>");
                let answer = |what: &str, body: &str| {
                    format!(
                        "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><u:{what}Response xmlns:u=\"{KIND}\">{body}</u:{what}Response></s:Body></s:Envelope>"
                    )
                };
                let body = if q.starts_with("GET /root.xml") {
                    format!(
                        "<root><device><deviceList><device><deviceList><device><serviceList><service><serviceType>{KIND}</serviceType><controlURL>/ctl</controlURL><SCPDURL>/scpd.xml</SCPDURL></service></serviceList></device></deviceList></device></deviceList></device></root>"
                    )
                } else if q.starts_with("GET") {
                    let names =
                        ["NewRemoteHost", "NewExternalPort", "NewProtocol", "NewInternalPort", "NewInternalClient", "NewEnabled", "NewPortMappingDescription", "NewLeaseDuration"];
                    let add: String = names.iter().map(|n| arg(n, "in")).collect();
                    let del: String = names[..3].iter().map(|n| arg(n, "in")).collect();
                    format!(
                        "<scpd><actionList><action><name>AddPortMapping</name><argumentList>{add}</argumentList></action><action><name>DeletePortMapping</name><argumentList>{del}</argumentList></action></actionList></scpd>"
                    )
                } else if q.contains("GetExternalIPAddress") {
                    answer("GetExternalIPAddress", "<NewExternalIPAddress>203.0.113.9</NewExternalIPAddress>")
                } else {
                    let what = if q.contains("DeletePortMapping") { "DeletePortMapping" } else { "AddPortMapping" };
                    l.lock().unwrap().push(format!("{what} {}", q.contains("47900")));
                    answer(what, "")
                };
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let o = Opening::start(Some(Where { pmp: None, upnp: at, trust: vec![[127, 0, 0, 1].into()] }), ME, 47900);
        assert_eq!(wait(&o), Reach::Open("203.0.113.9:47900".parse().unwrap()));
        drop(o);
        assert_eq!(*log.lock().unwrap(), ["AddPortMapping true", "DeletePortMapping true"]);
    }
}
