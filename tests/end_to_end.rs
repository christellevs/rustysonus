//! Real sockets, real threads, real time: a server and two people on this machine.

use rustysonus::{
    mixer::Mixer,
    server::Server,
    session::*,
    state::{Shared, now_ms},
};
use std::{
    f32::consts::TAU,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

const BLOCK: usize = 128;

struct Room {
    addr: String,
    stop: Arc<AtomicBool>,
}

impl Room {
    fn new() -> Self {
        let s = Server::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = s.local_addr().unwrap().to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        thread::spawn(move || s.run(st));
        Self { addr, stop }
    }
    fn enter(&self, name: &str, password: &str, impair: Option<Impair>, relay_only: bool) -> (Handle, Mic, Mixer) {
        start(Config { name: name.into(), room: "test".into(), password: password.into(), server: self.addr.clone(), port: 0, impair, relay_only }).unwrap()
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// Plays a tone into one side and returns what the other hears.
fn talk(a: &mut Mic, b: &mut Mixer, secs: f32) -> Vec<f32> {
    timed_talk(a, b, secs).0
}

/// Repeats until this thread, unlike a real sound card, was never woken late. Late wake-ups make gaps of their own.
fn steady_talk(a: &mut Mic, b: &mut Mixer, secs: f32) -> Vec<f32> {
    for _ in 0..10 {
        let (heard, late) = timed_talk(a, b, secs);
        if late < Duration::from_millis(5) {
            return heard;
        }
    }
    panic!("this computer is too busy to judge sound");
}

fn timed_talk(a: &mut Mic, b: &mut Mixer, secs: f32) -> (Vec<f32>, Duration) {
    let (mut heard, mut out, mut mic) = (vec![], [0f32; BLOCK * 2], [0f32; BLOCK * 2]);
    let (start, mut late) = (Instant::now(), Duration::ZERO);
    for k in 0..(secs * 48000.0) as usize / BLOCK {
        for i in 0..BLOCK {
            let v = (TAU * 440.0 * ((k * BLOCK + i) % 48000) as f32 / 48000.0).sin() * 0.4;
            mic[i * 2] = v;
            mic[i * 2 + 1] = v;
        }
        a.push(&mic);
        b.render(&mut out, &[], 0.0, now_ms());
        heard.extend(out.chunks_exact(2).map(|f| f[0]));
        let due = start + Duration::from_secs_f64((k + 1) as f64 * BLOCK as f64 / 48000.0);
        // Sleeping alone wakes too late on a busy computer.
        thread::sleep(due.saturating_duration_since(Instant::now()).saturating_sub(Duration::from_millis(2)));
        while Instant::now() < due {
            std::hint::spin_loop();
        }
        late = late.max(Instant::now().saturating_duration_since(due));
    }
    (heard, late)
}

/// Share of 10 ms windows in which the 440 Hz tone is present and clean.
fn clean(v: &[f32]) -> f32 {
    let ok = v.chunks_exact(480).filter(|w| {
        let (mut s, mut c, mut e) = (0f32, 0f32, 1e-9f32);
        for (i, x) in w.iter().enumerate() {
            let p = TAU * 440.0 * i as f32 / 48000.0;
            s += x * p.sin();
            c += x * p.cos();
            e += x * x;
        }
        let tone = (s * s + c * c) * 2.0 / 480.0;
        e / 480.0 > 0.02 && tone / e > 0.9
    });
    ok.count() as f32 / (v.len() / 480) as f32
}

fn wait_connected(h: &Handle) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) {
        if h.shared.peers.read().unwrap().iter().any(|p| p.connected.load(Relaxed)) {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn audio_and_chat_get_through_directly() {
    let room = Room::new();
    let (ha, mut mic, _ma) = room.enter("Sam", "pw", None, false);
    let (hb, _mb, mut mix) = room.enter("Alex", "pw", None, false);
    assert!(wait_connected(&ha) && wait_connected(&hb));
    let heard = steady_talk(&mut mic, &mut mix, 4.0);
    let score = clean(&heard[48000..]);
    let p = hb.shared.peers.read().unwrap()[0].clone();
    println!("direct: clean {score:.3}, buffer {:.1} ms, rtt {:.2} ms", p.buffer.get(), p.rtt.get());
    assert!(score > 0.98, "{score}");
    assert!(!p.relayed.load(Relaxed));
    assert_eq!(*p.name.lock().unwrap(), "Sam");
    ha.chat("héllo");
    thread::sleep(Duration::from_millis(700));
    let chat = hb.shared.chat.lock().unwrap();
    assert_eq!(chat.len(), 1);
    assert_eq!(chat[0].text, "héllo");
}

#[test]
fn relay_works_when_direct_is_impossible() {
    let room = Room::new();
    let (ha, mut mic, _ma) = room.enter("Sam", "", None, true);
    let (hb, _mb, mut mix) = room.enter("Alex", "", None, true);
    assert!(wait_connected(&ha) && wait_connected(&hb));
    let score = clean(&steady_talk(&mut mic, &mut mix, 3.0)[48000..]);
    println!("relayed: clean {score:.3}");
    assert!(score > 0.98, "{score}");
    assert!(hb.shared.peers.read().unwrap()[0].relayed.load(Relaxed));
}

#[test]
fn survives_bad_wifi() {
    let room = Room::new();
    let wifi = Impair { loss: 0.10, burst: 3, freeze_every_ms: 900.0, freeze_ms: 40.0 };
    let (ha, mut mic, _ma) = room.enter("Sam", "pw", Some(wifi), false);
    let (hb, _mb, mut mix) = room.enter("Alex", "pw", None, false);
    assert!(wait_connected(&ha) && wait_connected(&hb));
    let heard = steady_talk(&mut mic, &mut mix, 12.0);
    let score = clean(&heard[48000 * 4..]);
    let p = hb.shared.peers.read().unwrap()[0].clone();
    println!(
        "bad wifi: network loss {:.1}%, concealed {:.1}%, clean {score:.3}, buffer {:.1} ms, repeats {}",
        p.loss.get() * 100.0,
        p.concealed.get() * 100.0,
        p.buffer.get(),
        p.want_depth.load(Relaxed)
    );
    assert!(p.loss.get() > 0.03, "the test must really lose packets");
    assert!(score > 0.95, "{score}");
}

#[test]
fn wrong_password_never_connects_and_leaving_is_noticed() {
    let room = Room::new();
    let (ha, _a, _ma) = room.enter("Sam", "right", None, false);
    let (hb, _b, _mb) = room.enter("Alex", "right", None, false);
    let (hc, _c, _mc) = room.enter("Eve", "wrong", None, false);
    assert!(wait_connected(&ha) && wait_connected(&hb));
    thread::sleep(Duration::from_millis(1000));
    assert!(hc.shared.peers.read().unwrap().is_empty());
    drop(hb);
    thread::sleep(Duration::from_millis(500));
    assert!(ha.shared.peers.read().unwrap().is_empty());
}

#[test]
fn recordings_line_up() {
    use rustysonus::record::Recorder;
    let room = Room::new();
    let (ha, mut mic, _ma) = room.enter("Sam", "", None, false);
    let (hb, _mb, mut mix) = room.enter("Alex", "", None, false);
    let dir = std::env::temp_dir().join(format!("rustysonus-test-{}", std::process::id()));
    let (mut rec, tx) = Recorder::start(dir.clone(), hb.shared.clone()).unwrap();
    mix.add_record(Some(tx));
    // Recording starts before Sam is connected, so that file must begin with silence.
    talk(&mut mic, &mut mix, 0.05);
    assert!(wait_connected(&ha) && wait_connected(&hb));
    thread::sleep(Duration::from_millis(300));
    talk(&mut mic, &mut mix, 2.0);
    mix.add_record(None);
    rec.finish();
    assert!(!rec.failed());
    let len = |n: &str| hound::WavReader::open(dir.join(n)).unwrap().duration();
    assert_eq!(len("Everyone mixed.wav"), len("Sam.wav"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn finds_the_right_server_among_several() {
    // A silent address, a stranger's server that answers but has nobody, and the real one.
    let (stranger, real) = (Room::new(), Room::new());
    let (ha, _ma, _xa) = real.enter("Sam", "", None, false);
    let cfg = Config { name: "Alex".into(), room: "test".into(), server: format!("127.0.0.1:9,{},{}", stranger.addr, real.addr), ..Default::default() };
    let (hb, _mb, _xb) = start(cfg).unwrap();
    let t = Instant::now();
    while !(wait_connected(&ha) && wait_connected(&hb)) {
        assert!(t.elapsed() < Duration::from_secs(20));
    }
}

fn soon(what: &str, ok: impl Fn() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed() < Duration::from_secs(15), "never happened: {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn anyone_can_change_the_metronome() {
    let room = Room::new();
    let wifi = Impair { loss: 0.10, burst: 3, freeze_every_ms: 900.0, freeze_ms: 40.0 };
    let (ha, _a, _ma) = room.enter("Sam", "", Some(wifi), false);
    let (hb, _b, _mb) = room.enter("Alex", "", None, false);
    let (a, b) = (&ha.shared, &hb.shared);
    let beat = |s: &Shared| *s.beat.lock().unwrap();
    let tempo = |s: &Shared| (beat(s).bpm, beat(s).beats);
    assert!(wait_connected(&ha) && wait_connected(&hb));
    b.start_beat(true);
    assert!(!b.beat_on(), "nobody has a microphone yet");

    // Only Sam has one, so Sam's sound carries the click that Alex starts.
    a.input_ms.set(3.0);
    soon("Alex may start it", || b.next_keeper() == Some(a.me));
    b.start_beat(true);
    soon("it runs for both", || a.beat_on() && b.beat_on() && a.beat.lock().unwrap().keeper == a.me);

    b.tune_beat(140.0, 3);
    soon("Sam follows Alex", || tempo(a) == (140.0, 3));
    a.tune_beat(90.0, 4);
    soon("Alex follows Sam", || tempo(b) == (90.0, 4));

    // Both at once must end up the same.
    a.tune_beat(100.0, 4);
    b.tune_beat(200.0, 4);
    soon("they agree", || beat(a) == beat(b));

    let (hc, _c, _mc) = room.enter("Robin", "", None, false);
    let c = &hc.shared;
    soon("someone late hears about it", || c.beat_on() && beat(c) == beat(b));
    c.start_beat(false);
    soon("Robin stops it for all", || !a.beat_on() && !b.beat_on());

    c.start_beat(true);
    soon("it runs again", || b.beat_on() && c.beat_on());
    drop(ha);
    soon("it stops when Sam leaves", || !b.beat_on() && !c.beat_on());
}

#[test]
fn eight_play_together() {
    let room = Room::new();
    let mut all: Vec<_> = (0..8).map(|i| room.enter(&format!("Player {i}"), "", None, false)).collect();
    let connected = |h: &Handle| h.shared.peers.read().unwrap().iter().filter(|p| p.connected.load(Relaxed)).count();
    soon("everyone is connected to everyone", || all.iter().all(|p| connected(&p.0) == 7));
    // Sound cards call on time, so this has to as well.
    rustysonus::hurry::hurry();
    let (start, mut out) = (Instant::now(), [0f32; BLOCK * 2]);
    for k in 0..6 * 48000 / BLOCK {
        for (n, (_, mic, mix)) in all.iter_mut().enumerate() {
            let mut b = [0f32; BLOCK * 2];
            for (i, f) in b.chunks_exact_mut(2).enumerate() {
                f.fill((TAU * (220.0 + 40.0 * n as f32) * ((k * BLOCK + i) % 48000) as f32 / 48000.0).sin() * 0.1);
            }
            mic.push(&b);
            mix.render(&mut out, &[], 0.0, now_ms());
        }
        let due = start + Duration::from_secs_f64((k + 1) as f64 * BLOCK as f64 / 48000.0);
        thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    let peers: Vec<_> = all.iter().flat_map(|p| p.0.shared.peers.read().unwrap().clone()).collect();
    let mean = |f: fn(&rustysonus::state::Peer) -> f32| peers.iter().map(|p| f(p)).sum::<f32>() / peers.len() as f32;
    let (buffer, lost) = (mean(|p| p.buffer.get()), mean(|p| p.loss.get()));
    println!("eight: buffer {buffer:.1} ms, lost {:.2}%, concealed {:.2}%", lost * 100.0, mean(|p| p.concealed.get()) * 100.0);
    assert_eq!(peers.len(), 56);
    assert!(lost < 0.02, "{lost}");
}
