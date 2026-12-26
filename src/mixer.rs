//! Runs inside the output callback: plays every peer, applies volume and pan, and feeds the recorder.

use crate::{dsp::Limiter, playout::Playout, state::*, wire};
use rtrb::{Consumer, Producer};
use std::sync::{Arc, atomic::Ordering::Relaxed};

/// Largest block handled at once; longer callbacks are split.
pub const MAX_BLOCK: usize = 512;
pub const TRACK_MIX: u64 = 0;
pub const TRACK_ME: u64 = 1;

pub struct Packet {
    pub at: f64,
    pub len: u16,
    pub data: [u8; wire::MAX_PACKET],
}

pub struct Voice {
    pub peer: Arc<Peer>,
    pub packets: Consumer<Packet>,
    pub mono: Playout,
    pub stereo: Playout,
    pub ch: usize,
    pub gains: [f32; 2],
}

pub enum Change {
    Add(Box<Voice>),
    Remove(u64),
}

/// A piece of one recorded track, stamped with its position so that all tracks line up.
pub struct Chunk {
    pub track: u64,
    pub start: u64,
    pub frames: u16,
    pub data: [f32; MAX_BLOCK * 2],
}

pub struct Mixer {
    pub shared: Arc<Shared>,
    pub changes: Consumer<Change>,
    /// Removed voices go back to be freed outside the audio thread.
    pub trash: Producer<Box<Voice>>,
    pub voices: Vec<Box<Voice>>,
    pub limiter: Limiter,
    pub record: Option<Producer<Chunk>>,
    /// Interleaved stereo to play on top.
    pub play: Option<Consumer<f32>>,
    pub clock: u64,
    pub tmp: Vec<f32>,
    pub wide: Vec<f32>,
}

impl Voice {
    pub fn new(peer: Arc<Peer>, packets: Consumer<Packet>) -> Result<Self, opus::Error> {
        Ok(Self { peer, packets, mono: Playout::new(1)?, stereo: Playout::new(2)?, ch: 1, gains: [0.0; 2] })
    }

    fn take_packets(&mut self) {
        while let Ok(p) = self.packets.pop() {
            let Some(a) = wire::parse_audio(&p.data[..p.len as usize]) else { continue };
            self.ch = a.ch as usize;
            let play = if a.ch == 1 { &mut self.mono } else { &mut self.stereo };
            play.insert(a.seq, a.stride as u32, a.frames, p.at);
        }
    }
}

impl Mixer {
    pub fn new(shared: Arc<Shared>, changes: Consumer<Change>, trash: Producer<Box<Voice>>) -> Self {
        Self {
            shared,
            changes,
            trash,
            voices: Vec::with_capacity(64),
            limiter: Default::default(),
            record: None,
            play: None,
            clock: 0,
            tmp: vec![0.0; MAX_BLOCK * 2],
            wide: vec![0.0; MAX_BLOCK * 2],
        }
    }

    /// A mixer without a room.
    pub fn alone(shared: Arc<Shared>) -> Self {
        Self::new(shared, rtrb::RingBuffer::new(1).1, rtrb::RingBuffer::new(1).0)
    }

    pub fn add_record(&mut self, p: Option<Producer<Chunk>>) -> Option<Producer<Chunk>> {
        self.clock = 0;
        std::mem::replace(&mut self.record, p)
    }

    fn tap(record: &mut Option<Producer<Chunk>>, track: u64, start: u64, stereo: &[f32]) {
        if let Some(r) = record {
            let mut c = Chunk { track, start, frames: (stereo.len() / 2) as u16, data: [0.0; MAX_BLOCK * 2] };
            c.data[..stereo.len()].copy_from_slice(stereo);
            let _ = r.push(c);
        }
    }

    /// Fills interleaved stereo. `me` is our own processed input for recording and monitoring.
    pub fn render(&mut self, out: &mut [f32], me: &[f32], monitor: f32, now: f64) {
        while let Ok(c) = self.changes.pop() {
            match c {
                Change::Add(v) => self.voices.push(v),
                Change::Remove(id) => {
                    while let Some(i) = self.voices.iter().position(|v| v.peer.id == id) {
                        let _ = self.trash.push(self.voices.swap_remove(i));
                    }
                }
            }
        }
        for (i, block) in out.chunks_mut(MAX_BLOCK * 2).enumerate() {
            let from = (i * MAX_BLOCK * 2).min(me.len());
            let mine = &me[from..(from + block.len()).min(me.len())];
            self.block(block, mine, monitor, now + i as f64 * MAX_BLOCK as f64 / 48.0);
        }
    }

    fn block(&mut self, out: &mut [f32], me: &[f32], monitor: f32, now: f64) {
        let n = out.len() / 2;
        out.fill(0.0);
        for (o, m) in out.iter_mut().zip(me) {
            *o = m * monitor;
        }
        if let Some(p) = &mut self.play {
            out.iter_mut().for_each(|o| *o += p.pop().unwrap_or(0.0));
        }
        let solo = self.voices.iter().any(|v| v.peer.solo.load(Relaxed));
        for v in &mut self.voices {
            v.take_packets();
            let play = if v.ch == 1 { &mut v.mono } else { &mut v.stereo };
            play.set_smoothness(v.peer.smoothness.get());
            let tmp = &mut self.tmp[..n * v.ch];
            play.pull(tmp, now);
            let s = play.stats();
            let p = &v.peer;
            p.buffer.set(s.buffer_ms);
            p.loss.set(s.raw_loss);
            p.concealed.set(s.concealed);
            p.jitter.set(s.jitter_ms);
            p.want_depth.store(s.want_depth, Relaxed);
            p.want_stride.store(s.want_stride, Relaxed);

            let wide = &mut self.wide[..n * 2];
            for (w, i) in wide.chunks_exact_mut(2).zip(0..) {
                w.copy_from_slice(&if v.ch == 1 { [tmp[i]; 2] } else { [tmp[i * 2], tmp[i * 2 + 1]] });
            }
            Self::tap(&mut self.record, p.id, self.clock, wide);
            p.level.meter(wide.iter().fold(0f32, |m, x| m.max(x.abs())));

            let heard = !p.muted.load(Relaxed) && (!solo || p.solo.load(Relaxed));
            let g = if heard { p.volume.get() } else { 0.0 };
            let pan = p.pan.get();
            let want = [g * (1.0 - pan.max(0.0)), g * (1.0 + pan.min(0.0))];
            for (o, w) in out.chunks_exact_mut(2).zip(wide.chunks_exact(2)) {
                for c in 0..2 {
                    v.gains[c] += (want[c] - v.gains[c]) * 0.005;
                    o[c] += w[c] * v.gains[c];
                }
            }
        }
        if me.len() == out.len() {
            Self::tap(&mut self.record, TRACK_ME, self.clock, me);
        }
        let master = self.shared.master.get();
        for f in out.chunks_exact_mut(2) {
            f.iter_mut().for_each(|x| *x *= master);
            self.limiter.process(f);
        }
        self.shared.out_level.meter(out.iter().fold(0f32, |m, x| m.max(x.abs())));
        Self::tap(&mut self.record, TRACK_MIX, self.clock, out);
        self.clock += n as u64;
    }
}
