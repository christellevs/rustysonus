//! One stay in a room: finds peers, keeps encrypted links alive, and moves audio.

use crate::{codec::*, crypto::*, mixer::*, playout::MAX_DEPTH, state::*, wire::*};
use rtrb::{Consumer, Producer, RingBuffer};
use snow::HandshakeState;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io,
    net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle, Thread},
    time::{Duration, Instant},
};

/// Upload allowance for all peers together, in bits per second. Repeats give way first.
const UPLOAD: f64 = 5_000_000.0;

/// Pretend bad WiFi on our outgoing packets, for tests and demonstrations.
#[derive(Clone, Copy)]
pub struct Impair {
    pub loss: f32,
    pub burst: u32,
    pub freeze_every_ms: f32,
    pub freeze_ms: f32,
}

/// Room name used with invites. The invite's secret is what tells rooms apart.
pub const INVITED: &str = "invite";

#[derive(Clone, Default)]
pub struct Config {
    pub name: String,
    pub room: String,
    pub password: String,
    /// One or more addresses, separated by commas. The first to answer is used.
    pub server: String,
    /// 0 picks any free port.
    pub port: u16,
    pub impair: Option<Impair>,
    /// Never connect directly. For testing the relay.
    pub relay_only: bool,
}

struct Outbox {
    socket: UdpSocket,
    server: Mutex<SocketAddr>,
    me: u64,
    delayed: Option<mpsc::Sender<(Vec<u8>, SocketAddr)>>,
    shared: Arc<Shared>,
}

impl Outbox {
    fn raw(&self, b: &[u8], to: SocketAddr) {
        self.shared.sent_bytes.fetch_add(b.len() as u64 + 28, Relaxed);
        let _ = match &self.delayed {
            Some(tx) => tx.send((b.to_vec(), to)).map_err(|_| ()),
            None => self.socket.send_to(b, to).map(|_| ()).map_err(|_| ()),
        };
    }

    fn to_peer(&self, id: u64, route: Option<SocketAddr>, b: &[u8]) {
        match route {
            Some(a) => self.raw(b, a),
            None => {
                let mut v = Vec::with_capacity(b.len() + 9);
                v.push(RELAY);
                v.extend_from_slice(&id.to_le_bytes());
                v.extend_from_slice(b);
                self.raw(&v, *self.server.lock().unwrap());
            }
        }
    }

    fn sealed(&self, s: &Session, msg: &[u8]) -> Vec<u8> {
        let mut v = Vec::with_capacity(msg.len() + 33);
        v.push(DATA);
        v.extend_from_slice(&self.me.to_le_bytes());
        s.seal(msg, &mut v);
        v
    }
}

fn impair_thread(socket: UdpSocket, rx: mpsc::Receiver<(Vec<u8>, SocketAddr)>, im: Impair) {
    let (mut held, mut lost_run) = (VecDeque::new(), 0u32);
    let mut next_freeze = now_ms() + im.freeze_every_ms as f64;
    loop {
        match rx.recv_timeout(Duration::from_millis(1)) {
            Ok(p) => {
                if lost_run == 0 && (random_u64() % 1_000_000) as f32 / 1e6 < im.loss / im.burst.max(1) as f32 {
                    lost_run = im.burst;
                }
                if lost_run > 0 {
                    lost_run -= 1;
                } else {
                    held.push_back(p);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
        let now = now_ms();
        if im.freeze_every_ms > 0.0 && now > next_freeze {
            if now < next_freeze + im.freeze_ms as f64 {
                continue;
            }
            next_freeze = now + im.freeze_every_ms as f64;
        }
        while let Some((b, to)) = held.pop_front() {
            let _ = socket.send_to(&b, to);
        }
    }
}

pub struct Link {
    pub peer: Arc<Peer>,
    session: Session,
    /// `None` means through the server.
    route: Mutex<Option<SocketAddr>>,
}

type Links = Arc<RwLock<Vec<Arc<Link>>>>;

struct Contact {
    peer: Arc<Peer>,
    candidates: Vec<SocketAddr>,
    hello: Option<(HandshakeState, Vec<u8>)>,
    /// Responder only: a new session waits here until the other side proves it is live.
    pending: Option<(Vec<u8>, Vec<u8>, Arc<Link>)>,
    link: Option<Arc<Link>>,
    audio: Option<Producer<Packet>>,
    since: Instant,
    heard: Instant,
    heard_direct: Option<Instant>,
    chat_seen: VecDeque<u32>,
}

struct Unacked {
    to: u64,
    id: u32,
    msg: Vec<u8>,
    tries: u32,
}

pub enum Command {
    Chat(String),
}

/// Where the input callback puts processed audio, as interleaved stereo.
pub struct Mic {
    ring: Producer<f32>,
    /// Who sends it on. Nobody, when only recording.
    wake: Option<Thread>,
}

impl Mic {
    /// Keeps the sound instead of sending it, until `len` samples are full.
    pub fn tape(len: usize) -> (Self, Consumer<f32>) {
        let (ring, take) = RingBuffer::new(len);
        (Self { ring, wake: None }, take)
    }

    pub fn push(&mut self, stereo: &[f32]) {
        if self.ring.slots() >= stereo.len() {
            for s in stereo {
                let _ = self.ring.push(*s);
            }
        }
        if let Some(w) = &self.wake {
            w.unpark();
        }
    }
}

pub struct Handle {
    pub shared: Arc<Shared>,
    commands: mpsc::Sender<Command>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Handle {
    pub fn chat(&self, text: &str) {
        let _ = self.commands.send(Command::Chat(text.chars().take(500).collect()));
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        for t in self.threads.drain(..) {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

fn open_socket(port: u16) -> io::Result<UdpSocket> {
    use socket2::{Domain, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
    let _ = s.set_recv_buffer_size(1 << 20);
    let _ = s.set_send_buffer_size(1 << 19);
    // Expedited forwarding: WiFi access points map this to their voice queue.
    let _ = s.set_tos_v4(0xB8);
    // Apple systems choose the queue by service type instead.
    #[cfg(target_vendor = "apple")]
    unsafe {
        use std::os::fd::AsRawFd;
        let voice: libc::c_int = 4;
        const SO_NET_SERVICE_TYPE: libc::c_int = 0x1116;
        libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, SO_NET_SERVICE_TYPE, &raw const voice as _, size_of_val(&voice) as _);
    }
    s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
    let s: UdpSocket = s.into();
    s.set_read_timeout(Some(Duration::from_millis(5)))?;
    Ok(s)
}

/// This computer's address on its own network. Nothing is sent.
pub fn local_ip() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match s.local_addr().ok()? {
        SocketAddr::V4(a) => Some(*a.ip()),
        _ => None,
    }
}

/// Accepts `host`, `host:port` or an address.
pub fn resolve(server: &str) -> io::Result<SocketAddr> {
    let s = server.trim();
    let full = if s.contains(':') { s.to_string() } else { format!("{s}:{}", crate::server::DEFAULT_PORT) };
    full.to_socket_addrs()?.find(SocketAddr::is_ipv4).ok_or_else(|| io::Error::other("no IPv4 address for that server"))
}

pub fn start(cfg: Config) -> io::Result<(Handle, Mic, Mixer)> {
    let mut servers = vec![];
    let mut failed = io::Error::other("no meeting server given");
    for s in cfg.server.split(',') {
        match resolve(s) {
            Ok(a) => servers.push(a),
            Err(e) => failed = e,
        }
    }
    let Some(&server) = servers.first() else { return Err(failed) };
    let socket = open_socket(cfg.port)?;
    let port = socket.local_addr()?.port();
    let me = random_u64();
    let shared = Arc::new(Shared::new(me));
    let stop = Arc::new(AtomicBool::new(false));
    let links: Links = Arc::default();
    let mut threads = vec![];

    let delayed = match cfg.impair {
        Some(im) => {
            let (tx, rx) = mpsc::channel();
            let s = socket.try_clone()?;
            threads.push(thread::spawn(move || impair_thread(s, rx, im)));
            Some(tx)
        }
        None => None,
    };
    let out = Arc::new(Outbox { socket: socket.try_clone()?, server: Mutex::new(server), me, delayed, shared: shared.clone() });
    let (mic_tx, mic_rx) = RingBuffer::new(RATE);
    let (change_tx, change_rx) = RingBuffer::new(256);
    let (trash_tx, trash_rx) = RingBuffer::new(256);
    let (cmd_tx, cmd_rx) = mpsc::channel();

    let sender = {
        let (out, links, shared, stop) = (out.clone(), links.clone(), shared.clone(), stop.clone());
        thread::Builder::new().name("send".into()).spawn(move || send_loop(mic_rx, out, links, shared, stop))?
    };
    let wake = sender.thread().clone();
    let net = Net {
        room: Room::new(&cfg.room, &cfg.password),
        locals: local_ip().map(|ip| vec![SocketAddr::from((ip, port))]).unwrap_or_default(),
        cfg,
        out,
        links,
        shared: shared.clone(),
        contacts: HashMap::new(),
        token: 0,
        servers,
        avoid: None,
        raced: Instant::now(),
        changes: change_tx,
        trash: trash_rx,
        unacked: vec![],
        beat_sent: Beat::default(),
        gone: HashSet::new(),
    };
    threads.push(sender);
    let stop2 = stop.clone();
    threads.push(thread::Builder::new().name("net".into()).spawn(move || net.run(socket, cmd_rx, stop2))?);
    // The sender holds the impairment channel, so it must finish before that thread can.
    threads.reverse();

    let mixer = Mixer::new(shared.clone(), change_rx, trash_tx);
    Ok((Handle { shared, commands: cmd_tx, stop, threads }, Mic { ring: mic_tx, wake: Some(wake) }, mixer))
}

fn send_loop(mut mic: Consumer<f32>, out: Arc<Outbox>, links: Links, shared: Arc<Shared>, stop: Arc<AtomicBool>) {
    crate::hurry::hurry();
    let mut encoders = [Encoder::new(1, 96).expect("valid settings"), Encoder::new(2, 96).expect("valid settings")];
    let mut set = [96u32; 2];
    let mut history: VecDeque<Vec<u8>> = VecDeque::new();
    let (mut seq, mut last_ch) = (0u32, 0usize);
    let mut pcm = [0f32; FRAME * 2];
    let mut buf = [0u8; MAX_FRAME_BYTES];
    let mut calm_since = Instant::now();
    while !stop.load(Relaxed) {
        if mic.slots() < FRAME * 2 {
            thread::park_timeout(Duration::from_millis(20));
            continue;
        }
        // After a stall, skip to the present instead of sending old audio late.
        while mic.slots() > RATE / 10 * 2 {
            for _ in 0..FRAME * 2 {
                let _ = mic.pop();
            }
            seq += 1;
            history.clear();
        }
        pcm.iter_mut().for_each(|v| *v = mic.pop().unwrap_or(0.0));
        let ch = if shared.stereo.load(Relaxed) { 2 } else { 1 };
        if ch == 1 {
            for i in 0..FRAME {
                pcm[i] = (pcm[i * 2] + pcm[i * 2 + 1]) * 0.5;
            }
        }
        if ch != last_ch {
            history.clear();
            last_ch = ch;
        }

        let links = links.read().unwrap();
        // Heavy loss usually means a crowded link, so send less until it has been calm for ten seconds.
        let worst = links.iter().map(|l| l.peer.their_loss.get()).fold(0f32, f32::max);
        if worst > 0.05 {
            calm_since = Instant::now();
        }
        let user = shared.kbps.load(Relaxed);
        let now_kbps = shared.kbps_now.load(Relaxed);
        let kbps = if worst > 0.10 || (now_kbps < user && calm_since.elapsed() < Duration::from_secs(10)) { user.min(64) } else { user };
        shared.kbps_now.store(kbps, Relaxed);
        if set[ch - 1] != kbps {
            set[ch - 1] = kbps;
            let _ = encoders[ch - 1].set_bitrate(ch, kbps);
        }
        let Ok(n) = encoders[ch - 1].encode(&pcm[..FRAME * ch], &mut buf) else { continue };
        history.push_front(buf[..n].to_vec());
        history.truncate(MAX_DEPTH + 4);

        for l in links.iter() {
            let stride = l.peer.their_stride.load(Relaxed).clamp(1, 4) as u32;
            if seq % stride != stride - 1 {
                continue;
            }
            let packets_per_s = 400.0 / stride as f64;
            let room = UPLOAD / 8.0 / links.len() as f64 / packets_per_s;
            let fits = (room / (n + 2) as f64) as usize;
            let depth = (l.peer.their_depth.load(Relaxed) as usize).clamp(stride as usize - 1, MAX_DEPTH).min(fits.max(stride as usize - 1));
            let mut msg = Vec::with_capacity(MAX_PACKET);
            put_audio(&mut msg, ch as u8, stride as u8, seq, history.iter().take(depth + 1).map(|f| &f[..]));
            let packet = out.sealed(&l.session, &msg);
            let route = *l.route.lock().unwrap();
            out.to_peer(l.peer.id, route, &packet);
        }
        seq += 1;
    }
}

struct Net {
    cfg: Config,
    room: Room,
    locals: Vec<SocketAddr>,
    out: Arc<Outbox>,
    links: Links,
    shared: Arc<Shared>,
    contacts: HashMap<u64, Contact>,
    token: u64,
    servers: Vec<SocketAddr>,
    /// A server that answered but had nobody in our room. Others get a chance first.
    avoid: Option<SocketAddr>,
    raced: Instant,
    changes: Producer<Change>,
    trash: Consumer<Box<Voice>>,
    unacked: Vec<Unacked>,
    beat_sent: Beat,
    gone: HashSet<u64>,
}

impl Net {
    fn run(mut self, socket: UdpSocket, commands: mpsc::Receiver<Command>, stop: Arc<AtomicBool>) {
        crate::hurry::hurry();
        let mut buf = [0u8; 2048];
        let mut plain = [0u8; 2048];
        let (mut join_at, mut tick_at, mut report_at) = (Instant::now(), Instant::now(), Instant::now());
        let (mut heard_server, mut beat_at) = (Instant::now(), Instant::now());
        while !stop.load(Relaxed) {
            if let Ok((n, from)) = socket.recv_from(&mut buf) {
                let at = now_ms();
                if buf[0] & 0x80 != 0 && self.accepts(from) {
                    heard_server = Instant::now();
                    if self.from_server(&buf[..n], at, &mut plain) == Some(true) {
                        join_at = Instant::now();
                    }
                } else if !self.cfg.relay_only {
                    self.from_peer(&buf[..n], Some(from), at, &mut plain);
                }
            }
            let now = Instant::now();
            if now >= join_at {
                self.choose_server(heard_server);
                self.join();
                // Quick at first, so that people who arrive together meet at once.
                join_at = now + Duration::from_millis(if self.contacts.values().all(|c| c.link.is_some()) { 1000 } else { 400 });
                self.shared.server_ok.store(self.token != 0 && heard_server.elapsed() < Duration::from_secs(5), Relaxed);
            }
            if now >= tick_at {
                tick_at = now + Duration::from_millis(250);
                self.tick();
                while let Ok(Command::Chat(t)) = commands.try_recv() {
                    self.send_chat(&t);
                }
                while self.trash.pop().is_ok() {}
            }
            let beat = *self.shared.beat.lock().unwrap();
            if beat != self.beat_sent && now >= beat_at {
                // Dragging the tempo makes many changes a second.
                beat_at = now + Duration::from_millis(50);
                self.beat_sent = beat;
                self.links.read().unwrap().iter().for_each(|l| self.tell_beat(l));
            }
            if now >= report_at {
                report_at = now + Duration::from_millis(100);
                self.report();
            }
        }
        // Bad WiFi loses packets several at a time, so the copies are spread out.
        for _ in 0..3 {
            self.links.read().unwrap().iter().for_each(|l| self.tell(l, &[M_BYE]));
            thread::sleep(Duration::from_millis(10));
        }
        self.out.raw(&[LEAVE], self.server());
        self.links.write().unwrap().clear();
    }

    fn server(&self) -> SocketAddr {
        *self.out.server.lock().unwrap()
    }

    /// Takes the first server to answer while none is chosen.
    fn accepts(&mut self, from: SocketAddr) -> bool {
        if self.token != 0 {
            return from == self.server();
        }
        let ok = self.servers.contains(&from) && self.avoid != Some(from);
        if ok {
            *self.out.server.lock().unwrap() = from;
        }
        ok
    }

    fn choose_server(&mut self, heard: Instant) {
        let waited = self.raced.elapsed();
        if self.token == 0 {
            if waited > Duration::from_secs(2) {
                self.avoid = None;
            }
        } else if heard.elapsed() > Duration::from_secs(5) {
            self.token = 0;
            self.raced = Instant::now();
        } else if self.contacts.is_empty() && self.servers.len() > 1 && waited > Duration::from_secs(5) {
            // A private address in an invite can belong to a stranger's host on this network.
            self.avoid = Some(self.server());
            self.token = 0;
            self.raced = Instant::now();
        }
    }

    fn join(&self) {
        let mut v = vec![JOIN];
        v.extend_from_slice(&self.room.id);
        v.extend_from_slice(&self.shared.me.to_le_bytes());
        v.extend_from_slice(&self.token.to_le_bytes());
        put_addrs(&mut v, if self.cfg.relay_only { &[] } else { &self.locals });
        if self.token != 0 {
            self.out.raw(&v, self.server());
        } else {
            self.servers.iter().filter(|s| self.avoid != Some(**s)).for_each(|s| self.out.raw(&v, *s));
        }
    }

    fn tell(&self, l: &Link, msg: &[u8]) {
        let packet = self.out.sealed(&l.session, msg);
        let route = *l.route.lock().unwrap();
        self.out.to_peer(l.peer.id, route, &packet);
    }

    /// Returns true when we should join again straight away.
    fn from_server(&mut self, b: &[u8], at: f64, plain: &mut [u8]) -> Option<bool> {
        let mut r = Reader(b);
        match r.u8()? {
            TOKEN => {
                self.token = r.u64()?;
                return Some(true);
            }
            PEERS => {
                r.addr()?;
                while !r.0.is_empty() {
                    let id = r.u64()?;
                    let public = r.addr()?;
                    let mut found = r.addrs()?;
                    found.push(public);
                    // The server may list someone for a moment after they said goodbye. Everyone returns under a new id.
                    if id == self.shared.me || self.gone.contains(&id) {
                        continue;
                    }
                    let c = self.contacts.entry(id).or_insert_with(|| {
                        let peer = Arc::new(Peer::new(id));
                        self.shared.peers.write().unwrap().push(peer.clone());
                        let now = Instant::now();
                        Contact {
                            peer,
                            candidates: vec![],
                            hello: None,
                            pending: None,
                            link: None,
                            audio: None,
                            since: now,
                            heard: now,
                            heard_direct: None,
                            chat_seen: VecDeque::new(),
                        }
                    });
                    c.candidates = found;
                    if c.link.is_none() {
                        c.heard = Instant::now();
                    }
                }
            }
            RELAYED => {
                r.u64()?;
                self.from_peer(r.0, None, at, plain);
            }
            _ => {}
        }
        Some(false)
    }

    fn from_peer(&mut self, b: &[u8], via: Option<SocketAddr>, at: f64, plain: &mut [u8]) -> Option<()> {
        let mut r = Reader(b);
        let kind = r.u8()?;
        let id = r.u64()?;
        let me = self.shared.me;
        let c = self.contacts.get_mut(&id)?;
        match kind {
            HELLO if id < me => {
                if c.pending.as_ref().is_none_or(|p| p.0 != r.0) {
                    let (session, welcome) = self.room.welcome(me, id, r.0)?;
                    let link = Arc::new(Link { peer: c.peer.clone(), session, route: Mutex::new(via) });
                    c.pending = Some((r.0.to_vec(), welcome, link));
                }
                let mut v = vec![WELCOME];
                v.extend_from_slice(&me.to_le_bytes());
                v.extend_from_slice(&c.pending.as_ref()?.1);
                self.out.to_peer(id, via, &v);
            }
            WELCOME if id > me && c.link.is_none() => {
                let (hs, _) = c.hello.take()?;
                let session = Session::finish(hs, r.0)?;
                let link = Arc::new(Link { peer: c.peer.clone(), session, route: Mutex::new(via) });
                self.connect(id, link, via);
            }
            DATA => {
                let nonce = r.u64()?;
                let known = c.link.as_ref().and_then(|l| l.session.open(nonce, r.0, plain).map(<[u8]>::len));
                let n = match known {
                    Some(n) => n,
                    None => {
                        let link = c.pending.as_ref()?.2.clone();
                        let n = link.session.open(nonce, r.0, plain)?.len();
                        c.pending = None;
                        self.connect(id, link, via);
                        n
                    }
                };
                self.message(id, via, &plain[..n], at);
            }
            _ => {}
        }
        Some(())
    }

    fn connect(&mut self, id: u64, link: Arc<Link>, via: Option<SocketAddr>) -> Option<()> {
        let c = self.contacts.get_mut(&id)?;
        c.heard = Instant::now();
        c.heard_direct = via.map(|_| Instant::now());
        c.hello = None;
        c.link = Some(link.clone());
        c.peer.relayed.store(via.is_none(), Relaxed);
        c.peer.connected.store(true, Relaxed);
        if c.audio.is_none() {
            let (tx, rx) = RingBuffer::new(1024);
            c.audio = Some(tx);
            let _ = self.changes.push(Change::Add(Box::new(Voice::new(c.peer.clone(), rx).ok()?)));
        }
        let mut l = self.links.write().unwrap();
        l.retain(|x| x.peer.id != id);
        l.push(link.clone());
        drop(l);
        self.greet(&link);
        Some(())
    }

    fn greet(&self, l: &Link) {
        let mut v = vec![M_INFO];
        v.extend_from_slice(&self.shared.input_ms.get().to_le_bytes());
        v.extend(self.cfg.name.bytes().take(60));
        self.tell(l, &v);
        // Repeated along with the rest, so losing one or arriving late does no harm.
        self.tell_beat(l);
        self.ping(l);
    }

    fn tell_beat(&self, l: &Link) {
        let b = *self.shared.beat.lock().unwrap();
        let mut v = vec![M_BEAT];
        v.extend_from_slice(&b.turn.to_le_bytes());
        v.extend_from_slice(&b.by.to_le_bytes());
        v.extend_from_slice(&b.keeper.to_le_bytes());
        v.extend_from_slice(&b.bpm.to_le_bytes());
        v.push(b.beats as u8);
        self.tell(l, &v);
    }

    fn ping(&self, l: &Link) {
        let mut v = vec![M_PING];
        v.extend_from_slice(&now_ms().to_le_bytes());
        self.tell(l, &v);
    }

    fn message(&mut self, id: u64, via: Option<SocketAddr>, m: &[u8], at: f64) -> Option<()> {
        let c = self.contacts.get_mut(&id)?;
        let link = c.link.clone()?;
        c.heard = Instant::now();
        if let Some(a) = via {
            // Follow them when their address changes, for example from WiFi to a phone hotspot.
            c.heard_direct = Some(c.heard);
            *link.route.lock().unwrap() = Some(a);
            c.peer.relayed.store(false, Relaxed);
        }
        let mut r = Reader(m);
        match r.u8()? {
            M_AUDIO if r.0.len() <= MAX_PACKET => {
                let mut p = Packet { at, len: r.0.len() as u16, data: [0; MAX_PACKET] };
                p.data[..r.0.len()].copy_from_slice(r.0);
                let _ = c.audio.as_mut()?.push(p);
            }
            M_PING => {
                let mut v = vec![M_PONG];
                v.extend_from_slice(r.take(8)?);
                self.tell(&link, &v);
            }
            M_PONG => {
                let rtt = (now_ms() - f64::from_le_bytes(r.array()?)) as f32;
                if (0.0..10_000.0).contains(&rtt) {
                    // Mostly follow the low values: high ones are WiFi delay the buffer already counts.
                    let old = c.peer.rtt.get();
                    c.peer.rtt.set(if old == 0.0 || rtt < old { rtt } else { old + (rtt - old) * 0.05 });
                }
            }
            M_REPORT => {
                let (d, s) = (r.u8()?, r.u8()?);
                c.peer.their_depth.store(d.min(MAX_DEPTH as u8), Relaxed);
                c.peer.their_stride.store(s.clamp(1, 4), Relaxed);
                c.peer.their_loss.set(r.f32()?);
                c.peer.their_concealed.set(r.f32()?);
            }
            M_INFO => {
                c.peer.their_input_ms.set(r.f32()?.clamp(0.0, 500.0));
                let name: String = String::from_utf8_lossy(r.0).chars().filter(|c| !c.is_control()).take(40).collect();
                *c.peer.name.lock().unwrap() = if name.trim().is_empty() { "Guest".into() } else { name };
            }
            M_CHAT => {
                let n = r.u32()?;
                if !c.chat_seen.contains(&n) {
                    c.chat_seen.push_back(n);
                    if c.chat_seen.len() > 64 {
                        c.chat_seen.pop_front();
                    }
                    let from = c.peer.name.lock().unwrap().clone();
                    let text = String::from_utf8_lossy(r.0).into_owned();
                    self.shared.chat.lock().unwrap().push(ChatLine { from, text, mine: false });
                }
                let mut v = vec![M_CHAT_ACK];
                v.extend_from_slice(&n.to_le_bytes());
                self.tell(&link, &v);
            }
            M_CHAT_ACK => {
                let n = r.u32()?;
                self.unacked.retain(|u| u.to != id || u.id != n);
            }
            M_BEAT => {
                let (turn, by, keeper) = (r.u32()?, r.u64()?, r.u64()?);
                // Nobody gets this far by hand, and nobody could change it after.
                if turn > u32::MAX / 2 {
                    return None;
                }
                let new = Beat { turn, by, keeper, ..Beat::new(r.f32()?, r.u8()? as u32) };
                c.peer.shares_beat.store(true, Relaxed);
                let mut now = self.shared.beat.lock().unwrap();
                if new.newer_than(&now) {
                    *now = new;
                }
            }
            M_BYE => {
                self.gone.insert(id);
                self.forget(id);
            }
            _ => {}
        }
        Some(())
    }

    fn send_chat(&mut self, text: &str) {
        let id = random_u64() as u32;
        let mut msg = vec![M_CHAT];
        msg.extend_from_slice(&id.to_le_bytes());
        msg.extend(text.char_indices().take_while(|(i, _)| *i < 1000).flat_map(|(_, c)| c.to_string().into_bytes()));
        for l in self.links.read().unwrap().iter() {
            self.tell(l, &msg);
            self.unacked.push(Unacked { to: l.peer.id, id, msg: msg.clone(), tries: 0 });
        }
        self.shared.chat.lock().unwrap().push(ChatLine { from: self.cfg.name.clone(), text: text.into(), mine: true });
    }

    fn forget(&mut self, id: u64) {
        self.links.write().unwrap().retain(|l| l.peer.id != id);
        self.shared.peers.write().unwrap().retain(|p| p.id != id);
        self.unacked.retain(|u| u.to != id);
        if self.contacts.remove(&id).is_some_and(|c| c.audio.is_some()) {
            let _ = self.changes.push(Change::Remove(id));
        }
    }

    fn report(&self) {
        for l in self.links.read().unwrap().iter() {
            let p = &l.peer;
            let mut v = vec![M_REPORT, p.want_depth.load(Relaxed), p.want_stride.load(Relaxed)];
            v.extend_from_slice(&p.loss.get().to_le_bytes());
            v.extend_from_slice(&p.concealed.get().to_le_bytes());
            self.tell(l, &v);
        }
    }

    fn tick(&mut self) {
        let me = self.shared.me;
        let dead: Vec<u64> = self.contacts.iter().filter(|c| c.1.heard.elapsed() > Duration::from_secs(12)).map(|c| *c.0).collect();
        dead.into_iter().for_each(|id| self.forget(id));

        for l in self.links.read().unwrap().iter() {
            self.greet(l);
        }
        for (&id, c) in &mut self.contacts {
            let direct = !self.cfg.relay_only;
            if let Some(l) = &c.link {
                let direct_ok = c.heard_direct.is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
                if !direct_ok {
                    // Fall back to the server, and keep trying the direct paths behind it.
                    *l.route.lock().unwrap() = None;
                    c.peer.relayed.store(true, Relaxed);
                    if direct {
                        let probe = self.out.sealed(&l.session, &[&[M_PING][..], &now_ms().to_le_bytes()].concat());
                        c.candidates.iter().for_each(|a| self.out.raw(&probe, *a));
                    }
                }
                continue;
            }
            let mut packet = vec![PUNCH];
            packet.extend_from_slice(&me.to_le_bytes());
            if me < id {
                if c.hello.is_none() {
                    c.hello = self.room.hello(me, id);
                }
                if let Some((_, h)) = &c.hello {
                    packet[0] = HELLO;
                    packet.extend_from_slice(h);
                }
            }
            if direct {
                c.candidates.iter().for_each(|a| self.out.raw(&packet, *a));
            }
            if packet[0] == HELLO && (!direct || c.since.elapsed() > Duration::from_millis(1500)) {
                self.out.to_peer(id, None, &packet);
            }
            if c.since.elapsed() > Duration::from_secs(6) {
                *c.peer.name.lock().unwrap() = "Someone with a different version, or unreachable".into();
            }
        }

        let links = self.links.read().unwrap().clone();
        for u in &mut self.unacked {
            u.tries += 1;
            if let Some(l) = links.iter().find(|l| l.peer.id == u.to) {
                let packet = self.out.sealed(&l.session, &u.msg);
                let route = *l.route.lock().unwrap();
                self.out.to_peer(u.to, route, &packet);
            }
        }
        self.unacked.retain(|u| u.tries < 40);
    }
}
