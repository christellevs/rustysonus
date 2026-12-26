//! State shared between the network, audio and interface threads.

use std::{
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    time::Instant,
};

#[derive(Default)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed)
    }
    /// Rises at once, falls slowly: a level meter.
    pub fn meter(&self, v: f32) {
        self.set(v.max(self.get() * 0.93));
    }
}

/// Milliseconds since the program started. Every thread uses this one clock.
pub fn now_ms() -> f64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

pub struct Peer {
    pub id: u64,
    pub name: Mutex<String>,
    pub connected: AtomicBool,
    pub relayed: AtomicBool,
    pub rtt: AtomicF32,

    pub volume: AtomicF32,
    /// Someone moved the volume themselves.
    pub volume_by_hand: AtomicBool,
    /// Less delay (0) or fewer dropouts (1), for this person.
    pub smoothness: AtomicF32,
    pub pan: AtomicF32,
    pub muted: AtomicBool,
    pub solo: AtomicBool,
    pub level: AtomicF32,

    // How we receive them.
    pub buffer: AtomicF32,
    pub loss: AtomicF32,
    pub concealed: AtomicF32,
    pub jitter: AtomicF32,
    pub want_depth: AtomicU8,
    pub want_stride: AtomicU8,

    // What they report about receiving us, and about their sound device.
    pub their_depth: AtomicU8,
    pub their_stride: AtomicU8,
    pub their_loss: AtomicF32,
    pub their_concealed: AtomicF32,
    pub their_input_ms: AtomicF32,
    /// Their version shares the metronome.
    pub shares_beat: AtomicBool,
}

impl Peer {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            name: Mutex::new("Connecting…".into()),
            connected: false.into(),
            relayed: false.into(),
            rtt: AtomicF32::default(),
            volume: AtomicF32::new(1.0),
            volume_by_hand: false.into(),
            smoothness: AtomicF32::new(0.5),
            pan: AtomicF32::default(),
            muted: false.into(),
            solo: false.into(),
            level: AtomicF32::default(),
            buffer: AtomicF32::default(),
            loss: AtomicF32::default(),
            concealed: AtomicF32::default(),
            jitter: AtomicF32::default(),
            want_depth: 4.into(),
            want_stride: 1.into(),
            their_depth: 4.into(),
            their_stride: 1.into(),
            their_loss: AtomicF32::default(),
            their_concealed: AtomicF32::default(),
            their_input_ms: AtomicF32::default(),
            shares_beat: false.into(),
        }
    }
}

/// The room's one metronome. Everyone holds a copy, anyone may change it, and the newest change wins.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Beat {
    pub turn: u32,
    /// Who made the latest change. Settles two changes made at the same moment.
    pub by: u64,
    /// Whose sound carries the click, so that it stays in time with their playing. 0 while stopped.
    pub keeper: u64,
    pub bpm: f32,
    pub beats: u32,
}

impl Default for Beat {
    fn default() -> Self {
        Self { turn: 0, by: 0, keeper: 0, bpm: 100.0, beats: 4 }
    }
}

impl Beat {
    pub const BPM: std::ops::RangeInclusive<f32> = 30.0..=300.0;
    pub const BEATS: std::ops::RangeInclusive<u32> = 1..=12;

    pub fn new(bpm: f32, beats: u32) -> Self {
        Self { bpm: bpm.clamp(*Self::BPM.start(), *Self::BPM.end()), beats: beats.clamp(*Self::BEATS.start(), *Self::BEATS.end()), ..Self::default() }
    }

    pub fn newer_than(&self, o: &Self) -> bool {
        (self.turn, self.by) > (o.turn, o.by)
    }
}

pub struct ChatLine {
    pub from: String,
    pub text: String,
    pub mine: bool,
}

pub struct Shared {
    pub me: u64,
    pub peers: RwLock<Vec<Arc<Peer>>>,
    pub chat: Mutex<Vec<ChatLine>>,
    pub beat: Mutex<Beat>,
    pub server_ok: AtomicBool,
    pub stereo: AtomicBool,
    pub kbps: AtomicU32,
    /// Bitrate in use now; lower than `kbps` while someone's link is struggling.
    pub kbps_now: AtomicU32,
    /// 0 while no microphone is open.
    pub input_ms: AtomicF32,
    pub output_ms: AtomicF32,
    pub master: AtomicF32,
    pub out_level: AtomicF32,
    pub sent_bytes: AtomicU64,
}

impl Shared {
    pub fn new(me: u64) -> Self {
        Self {
            me,
            peers: RwLock::default(),
            chat: Mutex::default(),
            beat: Mutex::default(),
            server_ok: false.into(),
            stereo: false.into(),
            kbps: 96.into(),
            kbps_now: 96.into(),
            input_ms: AtomicF32::default(),
            output_ms: AtomicF32::default(),
            master: AtomicF32::new(1.0),
            out_level: AtomicF32::default(),
            sent_bytes: 0.into(),
        }
    }

    /// Whether this person's sound can carry the click.
    fn can_keep(&self, id: u64) -> bool {
        if id == self.me {
            return self.input_ms.get() > 0.0;
        }
        self.peers.read().unwrap().iter().any(|p| p.id == id && p.connected.load(Relaxed) && p.shares_beat.load(Relaxed) && p.their_input_ms.get() > 0.0)
    }

    /// Who would carry the click if it started now: us, or a friend when we only listen.
    pub fn next_keeper(&self) -> Option<u64> {
        let friends: Vec<u64> = self.peers.read().unwrap().iter().map(|p| p.id).collect();
        std::iter::once(self.me).chain(friends).find(|id| self.can_keep(*id))
    }

    /// The metronome stops by itself when the person carrying it leaves or loses their microphone.
    pub fn beat_on(&self) -> bool {
        let keeper = self.beat.lock().unwrap().keeper;
        keeper != 0 && self.can_keep(keeper)
    }

    pub fn start_beat(&self, on: bool) {
        let keeper = if on { self.next_keeper() } else { Some(0) };
        if let Some(k) = keeper {
            // A long step, so that it wins over someone dragging the tempo at the same moment.
            self.change_beat(1000, |b| b.keeper = k);
        }
    }

    pub fn tune_beat(&self, bpm: f32, beats: u32) {
        let new = Beat::new(bpm, beats);
        self.change_beat(1, |b| (b.bpm, b.beats) = (new.bpm, new.beats));
    }

    fn change_beat(&self, turns: u32, f: impl FnOnce(&mut Beat)) {
        let mut b = self.beat.lock().unwrap();
        f(&mut b);
        (b.turn, b.by) = (b.turn.saturating_add(turns), self.me);
    }

    /// Estimated time from their microphone to our ears, in ms.
    pub fn delay_from(&self, p: &Peer) -> f32 {
        // Frame length plus codec look-ahead, both 2.5 ms.
        p.their_input_ms.get() + 5.0 + p.rtt.get() / 2.0 + p.buffer.get() + self.output_ms.get()
    }
}
