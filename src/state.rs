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
            smoothness: AtomicF32::new(0.7),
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
        }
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
    pub server_ok: AtomicBool,
    pub stereo: AtomicBool,
    pub kbps: AtomicU32,
    /// Bitrate in use now; lower than `kbps` while someone's link is struggling.
    pub kbps_now: AtomicU32,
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

    /// Estimated time from their microphone to our ears, in ms.
    pub fn delay_from(&self, p: &Peer) -> f32 {
        // Frame length plus codec look-ahead, both 2.5 ms.
        p.their_input_ms.get() + 5.0 + p.rtt.get() / 2.0 + p.buffer.get() + self.output_ms.get()
    }
}
