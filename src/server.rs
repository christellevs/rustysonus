//! Introduces peers to each other and relays for pairs that cannot connect directly.
//! It sees hashed room ids and encrypted packets, never names, passwords or audio.

use crate::{crypto::random_u64, wire::*};
use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    io,
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub const DEFAULT_PORT: u16 = 47900;
const MAX_ROOM: usize = 32;
const MAX_CLIENTS: usize = 10_000;
const TIMEOUT: Duration = Duration::from_secs(15);
/// Relay allowance per client, in bytes per second.
const RELAY_RATE: f64 = 1_000_000.0;
/// Relay allowance for everyone together, so that abuse cannot swamp a machine that does other work.
const TOTAL_RATE: f64 = 6_000_000.0;
/// People behind one internet address, such as a school.
const MAX_PER_IP: usize = 64;

struct Client {
    room: [u8; 16],
    addr: SocketAddr,
    locals: Vec<SocketAddr>,
    seen: Instant,
    allowance: Allowance,
}

struct Allowance {
    left: f64,
    at: Instant,
    rate: f64,
}

impl Allowance {
    fn new(rate: f64) -> Self {
        Self { left: rate, at: Instant::now(), rate }
    }

    fn refill(&mut self) -> f64 {
        let now = Instant::now();
        self.left = (self.left + (now - self.at).as_secs_f64() * self.rate).min(self.rate);
        self.at = now;
        self.left
    }
}

pub fn serve(port: Option<&String>) -> Result<(), String> {
    let port = match port {
        Some(p) => p.parse().map_err(|_| format!("{p} is not a port number"))?,
        None => DEFAULT_PORT,
    };
    let s = Server::bind(([0, 0, 0, 0], port).into()).map_err(|e| format!("Could not use UDP port {port}: {e}"))?;
    println!("Listening on UDP port {port}");
    s.run(Arc::new(AtomicBool::new(false)));
    Ok(())
}

pub struct Server {
    socket: UdpSocket,
    clients: HashMap<u64, Client>,
    by_addr: HashMap<SocketAddr, u64>,
    hasher: RandomState,
    salt: u64,
    total: Allowance,
}

impl Server {
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        let socket = UdpSocket::bind(addr)?;
        // Relayed audio deserves the same WiFi priority as direct audio.
        let _ = socket2::SockRef::from(&socket).set_tos_v4(0xB8);
        socket.set_read_timeout(Some(Duration::from_millis(500)))?;
        Ok(Self { socket, clients: HashMap::new(), by_addr: HashMap::new(), hasher: RandomState::new(), salt: random_u64(), total: Allowance::new(TOTAL_RATE) })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    pub fn run(mut self, stop: Arc<AtomicBool>) {
        let mut buf = [0u8; 2048];
        let mut swept = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            if let Ok((n, from)) = self.socket.recv_from(&mut buf) {
                self.handle(&buf[..n], from);
            }
            if swept.elapsed() > Duration::from_secs(1) {
                swept = Instant::now();
                let gone: Vec<u64> = self.clients.iter().filter(|c| c.1.seen.elapsed() > TIMEOUT).map(|c| *c.0).collect();
                gone.into_iter().for_each(|id| self.remove(id));
            }
        }
    }

    fn remove(&mut self, id: u64) {
        if let Some(c) = self.clients.remove(&id) {
            self.by_addr.remove(&c.addr);
        }
    }

    /// Proves the sender really owns its address, so the server cannot be used to flood others.
    fn token(&self, from: SocketAddr) -> u64 {
        self.hasher.hash_one((from, self.salt))
    }

    fn handle(&mut self, b: &[u8], from: SocketAddr) -> Option<()> {
        let mut r = Reader(b);
        match r.u8()? {
            JOIN => {
                let (room, id, token): ([u8; 16], _, _) = (r.array()?, r.u64()?, r.u64()?);
                let locals = r.addrs()?;
                if token != self.token(from) {
                    let mut v = vec![TOKEN];
                    v.extend_from_slice(&self.token(from).to_le_bytes());
                    let _ = self.socket.send_to(&v, from);
                    return None;
                }
                self.join(room, id, from, locals);
            }
            LEAVE => {
                let id = *self.by_addr.get(&from)?;
                self.remove(id);
            }
            RELAY => {
                let src = *self.by_addr.get(&from)?;
                let dst = r.u64()?;
                let room = self.clients.get(&dst)?.room;
                let c = self.clients.get_mut(&src)?;
                if c.room != room {
                    return None;
                }
                let size = b.len() as f64;
                if c.allowance.refill() < size || self.total.refill() < size {
                    return None;
                }
                c.allowance.left -= size;
                self.total.left -= size;
                let mut v = Vec::with_capacity(b.len());
                v.push(RELAYED);
                v.extend_from_slice(&src.to_le_bytes());
                v.extend_from_slice(r.0);
                let _ = self.socket.send_to(&v, self.clients[&dst].addr);
            }
            _ => {}
        }
        Some(())
    }

    fn join(&mut self, room: [u8; 16], id: u64, from: SocketAddr, locals: Vec<SocketAddr>) {
        let now = Instant::now();
        let others: Vec<u64> = self.clients.iter().filter(|c| c.1.room == room && *c.0 != id).map(|c| *c.0).collect();
        if !self.clients.contains_key(&id)
            && (others.len() >= MAX_ROOM || self.clients.len() >= MAX_CLIENTS || self.clients.values().filter(|c| c.addr.ip() == from.ip()).count() >= MAX_PER_IP)
        {
            return;
        }
        let old = self.clients.remove(&id);
        if let Some(o) = &old {
            self.by_addr.remove(&o.addr);
        }
        let allowance = old.map_or_else(|| Allowance::new(RELAY_RATE), |c| c.allowance);
        if let Some(old) = self.by_addr.insert(from, id) {
            self.clients.remove(&old);
        }
        self.clients.insert(id, Client { room, addr: from, locals, seen: now, allowance });
        let mut v = vec![PEERS];
        put_addr(&mut v, &from);
        for o in others {
            let c = &self.clients[&o];
            let mut e = o.to_le_bytes().to_vec();
            put_addr(&mut e, &c.addr);
            put_addrs(&mut e, &c.locals[..c.locals.len().min(2)]);
            if v.len() + e.len() > MAX_PACKET {
                let _ = self.socket.send_to(&v, from);
                v.truncate(1);
                put_addr(&mut v, &from);
            }
            v.extend(e);
        }
        let _ = self.socket.send_to(&v, from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn join(s: &mut Server, id: u64, from: SocketAddr, honest: bool) {
        let mut v = vec![JOIN];
        v.extend([7u8; 16]);
        v.extend(id.to_le_bytes());
        v.extend(if honest { s.token(from) } else { 1 }.to_le_bytes());
        put_addrs(&mut v, &[]);
        s.handle(&v, from);
    }

    #[test]
    fn limits_hold() {
        let mut s = Server::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        for n in 0..200u16 {
            join(&mut s, n as u64, ([127, 0, 0, 1], 20_000 + n).into(), false);
        }
        assert!(s.clients.is_empty(), "nobody gets in without proving their address");
        for n in 0..200u16 {
            join(&mut s, n as u64, ([127, 0, 0, 1], 20_000 + n).into(), true);
        }
        assert_eq!(s.clients.len(), MAX_ROOM);
        // A known person may come back from another address.
        join(&mut s, 3, ([127, 0, 0, 1], 30_000).into(), true);
        assert_eq!((s.clients.len(), s.by_addr.len()), (MAX_ROOM, MAX_ROOM));

        let mut m = vec![RELAY];
        m.extend(4u64.to_le_bytes());
        m.resize(1200, 0);
        // Allowances refill while the test runs, so the limit depends on how long that took.
        let t = Instant::now();
        let most = |rate: f64, t: Instant| ((1.0 + t.elapsed().as_secs_f64()) * rate / 1200.0) as usize + 1;
        let sent = (0..5000).filter(|_| s.handle(&m, ([127, 0, 0, 1], 30_000).into()).is_some()).count();
        assert!(sent >= 833 && sent <= most(RELAY_RATE, t), "one person's allowance: {sent}");
        let mut all = 0;
        for n in 5..20u16 {
            all += (0..2000).filter(|_| s.handle(&m, ([127, 0, 0, 1], 20_000 + n).into()).is_some()).count();
        }
        assert!(sent + all <= most(TOTAL_RATE, t), "everyone's allowance: {all}");
    }

    #[test]
    fn nonsense_is_ignored() {
        let mut s = Server::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let from: SocketAddr = ([127, 0, 0, 1], 20_000).into();
        join(&mut s, 1, from, true);
        for n in 0..200_000u32 {
            let len = random_u64() as usize % 80;
            let mut b: Vec<u8> = (0..len).map(|_| random_u64() as u8).collect();
            if let Some(k) = b.first_mut() {
                *k = [JOIN, RELAY, LEAVE, n as u8][n as usize % 4];
            }
            s.handle(&b, from);
        }
    }
}
