//! Receive side: decides how late to play, repairs gaps, and moves the delay up or down without clicks.
//!
//! The delay is chosen by minimising `delay + k * P(frame late)` over a fading histogram of when each
//! frame first became available. Repairs from redundant copies count as arrivals, so the histogram
//! already includes the benefit of redundancy. The playhead always follows real time: a WiFi freeze is
//! concealed and then skipped, never turned into lasting delay.

use crate::codec::{Decoder, FRAME, FRAME_MS, MAX_FRAME_BYTES, RATE};

const SLOTS: usize = 512;
const BINS: usize = 400;
const TAPS: usize = 16;
const PHASES: usize = 128;
const MS: f64 = RATE as f64 / 1000.0;
/// How long the delay statistics remember, in ms.
const MEMORY_MS: f64 = 8000.0;
/// Arrival statistics are kept in this many slices and dropped a slice at a time, so old trouble is
/// forgotten completely instead of lingering.
const SLICES: usize = 5;
const SLICE_MS: f64 = 2000.0;
/// A frame still missing after this many newer frames is counted as lost.
const GIVE_UP: u32 = 96;
/// Most earlier frames a packet can repeat.
pub const MAX_DEPTH: usize = 16;

#[derive(Clone)]
struct Slot {
    seq: u32,
    seen: bool,
    primary: bool,
    len: usize,
    data: [u8; MAX_FRAME_BYTES],
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    /// Time between a frame's best-case arrival and its playback, in ms.
    pub buffer_ms: f32,
    pub target_ms: f32,
    /// Share of packets lost on the network before repair, 0 to 1.
    pub raw_loss: f32,
    /// Share of audio that had to be concealed, 0 to 1.
    pub concealed: f32,
    pub jitter_ms: f32,
    /// Earlier frames each packet should repeat.
    pub want_depth: u8,
    /// Frames between packets.
    pub want_stride: u8,
}

pub struct Playout {
    ch: usize,
    dec: Decoder,
    slots: Vec<Slot>,
    /// Next frame to decode. `None` until the first packet.
    next: Option<u32>,
    newest: u32,
    judged: u32,
    pcm: Vec<f32>,
    pos: f64,
    frame_buf: Vec<f32>,
    sinc: Vec<[f32; TAPS]>,

    mins: [f64; 10],
    min_epoch: i64,
    base: f64,
    hist: Vec<[u32; SLICES]>,
    slice: usize,
    slice_start: f64,
    hist_shift: f64,
    caution: f64,
    target: f64,

    delay: f64,
    delay_init: bool,
    since_splice: f64,

    burst: u32,
    bursts: [f64; MAX_DEPTH + 1],
    raw_loss: f64,
    concealed: f64,
}

fn sinc_table() -> Vec<[f32; TAPS]> {
    (0..=PHASES)
        .map(|p| {
            let frac = p as f64 / PHASES as f64;
            let mut t = [0f64; TAPS];
            for (i, v) in t.iter_mut().enumerate() {
                let x = i as f64 - (TAPS / 2 - 1) as f64 - frac;
                let s = if x.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
                let w = (std::f64::consts::PI * x / TAPS as f64).cos().powi(2);
                *v = s * w;
            }
            let sum: f64 = t.iter().sum();
            t.map(|v| (v / sum) as f32)
        })
        .collect()
}

impl Playout {
    pub fn new(ch: usize) -> Result<Self, opus::Error> {
        let empty = Slot { seq: 0, seen: false, primary: false, len: 0, data: [0; MAX_FRAME_BYTES] };
        Ok(Self {
            ch,
            dec: Decoder::new(ch)?,
            slots: vec![empty; SLOTS],
            next: None,
            newest: 0,
            judged: 0,
            pcm: Vec::with_capacity(RATE * ch),
            pos: 0.0,
            frame_buf: vec![0.0; FRAME * ch],
            sinc: sinc_table(),
            mins: [f64::MAX; 10],
            min_epoch: i64::MIN,
            base: 0.0,
            hist: vec![[0; SLICES]; BINS],
            slice: 0,
            slice_start: f64::MIN,
            hist_shift: 0.0,
            caution: 1500.0,
            target: 12.0,
            delay: 0.0,
            delay_init: false,
            since_splice: 1e9,
            burst: 0,
            bursts: [0.0; MAX_DEPTH + 1],
            raw_loss: 0.0,
            concealed: 0.0,
        })
    }

    /// 0 = lowest delay, 1 = fewest dropouts.
    pub fn set_smoothness(&mut self, s: f32) {
        self.caution = 300.0 * 40f64.powf(s.clamp(0.0, 1.0) as f64);
    }

    pub fn channels(&self) -> usize {
        self.ch
    }

    fn reset(&mut self) {
        self.next = None;
        self.pcm.clear();
        self.pos = 0.0;
        self.slots.iter_mut().for_each(|s| s.seen = false);
        self.mins = [f64::MAX; 10];
        self.min_epoch = i64::MIN;
        self.hist.fill([0; SLICES]);
        self.slice_start = f64::MIN;
        self.hist_shift = 0.0;
        self.delay_init = false;
        self.burst = 0;
    }

    /// Feeds one packet: frame `seq` first, then `seq-1`, `seq-2`, and so on. The first `stride` frames
    /// are new; the rest repeat earlier packets.
    pub fn insert<'a>(&mut self, seq: u32, stride: u32, frames: impl Iterator<Item = &'a [u8]>, now_ms: f64) {
        if self.next.is_some() && (seq as i64 - self.newest as i64).unsigned_abs() > SLOTS as u64 / 2 {
            self.reset();
        }
        // Four months of audio. Anything beyond is nonsense and would overflow the arithmetic below.
        if seq > u32::MAX / 2 {
            return;
        }
        self.turn_slice(now_ms);
        let first = self.next.is_none();
        if first {
            self.newest = seq;
            self.judged = seq;
        }
        for (k, data) in frames.enumerate() {
            let Some(s) = seq.checked_sub(k as u32) else { break };
            if data.is_empty() || data.len() > MAX_FRAME_BYTES || s < self.judged || (first && k > 0) {
                continue;
            }
            let slot = &mut self.slots[s as usize % SLOTS];
            if slot.seen && slot.seq == s {
                slot.primary |= (k as u32) < stride;
                continue;
            }
            slot.seq = s;
            slot.seen = true;
            slot.primary = (k as u32) < stride;
            slot.len = data.len();
            slot.data[..data.len()].copy_from_slice(data);
            self.note_arrival(now_ms - s as f64 * FRAME_MS, now_ms);
        }
        // Without one usable frame there is no clock to start from.
        if first && self.min_epoch == i64::MIN {
            return;
        }
        self.newest = self.newest.max(seq);
        self.judge_losses();
        if first {
            self.next = Some(seq);
        }
        self.choose_target();
    }

    fn note_arrival(&mut self, d: f64, now: f64) {
        let epoch = (now / 1000.0).floor() as i64;
        if self.min_epoch == i64::MIN {
            self.min_epoch = epoch;
            self.base = d;
        }
        while self.min_epoch < epoch {
            self.min_epoch += 1;
            self.mins[self.min_epoch.rem_euclid(10) as usize] = f64::MAX;
        }
        let m = &mut self.mins[epoch.rem_euclid(10) as usize];
        *m = m.min(d);
        let base = self.mins.iter().copied().fold(f64::MAX, f64::min);
        let step = base - self.base;
        if step != 0.0 {
            self.base = base;
            self.delay -= step;
            self.shift_hist(step);
        }
        self.add_hist((d - self.base).max(0.0) as usize);
    }

    fn shift_hist(&mut self, step: f64) {
        self.hist_shift += step;
        let bins = self.hist_shift.trunc() as i64;
        self.hist_shift -= bins as f64;
        if bins == 0 {
            return;
        }
        let old = self.hist.clone();
        self.hist.fill([0; SLICES]);
        for (i, w) in old.into_iter().enumerate() {
            let j = if i == BINS - 1 { i as i64 } else { (i as i64 - bins).clamp(0, BINS as i64 - 2) };
            self.hist[j as usize].iter_mut().zip(w).for_each(|(a, b)| *a += b);
        }
    }

    fn add_hist(&mut self, bin: usize) {
        self.hist[bin.min(BINS - 1)][self.slice] += 1;
    }

    fn turn_slice(&mut self, now: f64) {
        if self.slice_start == f64::MIN {
            self.slice_start = now;
        }
        while now - self.slice_start > SLICE_MS {
            self.slice_start += SLICE_MS;
            self.slice = (self.slice + 1) % SLICES;
            let k = self.slice;
            self.hist.iter_mut().for_each(|b| b[k] = 0);
        }
    }

    fn counts(&self) -> impl Iterator<Item = f64> + '_ {
        self.hist.iter().map(|b| b.iter().sum::<u32>() as f64)
    }

    fn judge_losses(&mut self) {
        while self.judged + GIVE_UP < self.newest {
            let s = self.judged;
            self.judged += 1;
            let slot = &self.slots[s as usize % SLOTS];
            let here = slot.seen && slot.seq == s;
            let primary = here && slot.primary;
            self.raw_loss += ((!primary) as u8 as f64 - self.raw_loss) * FRAME_MS / MEMORY_MS;
            if !here {
                self.add_hist(BINS - 1);
            }
            if primary {
                if self.burst > 0 {
                    self.bursts.iter_mut().for_each(|b| *b *= 0.97);
                    self.bursts[(self.burst as usize).min(MAX_DEPTH)] += 1.0;
                }
                self.burst = 0;
            } else {
                self.burst += 1;
            }
        }
    }

    fn choose_target(&mut self) {
        let total: f64 = self.counts().sum();
        if total <= 0.0 {
            return;
        }
        // A short history says little about rare spikes, so start from a cautious prior.
        let seen = total * FRAME_MS;
        let prior = 12.0 * (1.0 - seen / 2000.0).max(0.0);
        let mut late = total;
        let mut best = (f64::MAX, 0.0);
        for (i, w) in self.counts().enumerate().take(250) {
            late -= w;
            let t = i as f64 + 1.0;
            let cost = t + self.caution * late.max(0.0) / total;
            if cost < best.0 {
                best = (cost, t);
            }
        }
        self.target = best.1.max(prior);
    }

    fn wanted_depth(&self) -> u8 {
        let total: f64 = self.bursts.iter().sum();
        if self.raw_loss < 0.0005 || total < 0.5 {
            return 2;
        }
        let mut tail = total;
        for (k, w) in self.bursts.iter().enumerate() {
            tail -= w;
            if k >= 4 && tail / total < 0.02 {
                return k as u8;
            }
        }
        MAX_DEPTH as u8
    }

    pub fn stats(&self) -> Stats {
        let total: f64 = self.counts().sum::<f64>().max(1e-9);
        let mut acc = 0.0;
        let jitter = self.counts().position(|w| {
            acc += w;
            acc >= total * 0.95
        });
        let stride = if jitter.unwrap_or(0) > 2 || self.raw_loss > 0.003 { 2 } else { 1 };
        Stats {
            buffer_ms: self.delay as f32,
            target_ms: self.target as f32,
            raw_loss: self.raw_loss as f32,
            concealed: self.concealed as f32,
            jitter_ms: jitter.unwrap_or(0) as f32,
            // The first `stride` frames of a packet are new, so they do not count as repeats.
            want_depth: (self.wanted_depth() + stride - 1).min(MAX_DEPTH as u8),
            want_stride: stride,
        }
    }

    fn buffered(&self) -> f64 {
        (self.pcm.len() / self.ch) as f64 - self.pos
    }

    fn has(&self, s: u32) -> bool {
        let slot = &self.slots[s as usize % SLOTS];
        slot.seen && slot.seq == s && slot.len > 0
    }

    fn decode_next(&mut self) {
        let Some(s) = self.next else { return };
        let here = self.has(s);
        let slot = &self.slots[s as usize % SLOTS];
        self.dec.decode(here.then(|| &slot.data[..slot.len]), &mut self.frame_buf);
        self.pcm.extend_from_slice(&self.frame_buf);
        self.concealed += ((!here) as u8 as f64 - self.concealed) * FRAME_MS / MEMORY_MS;
        self.next = Some(s + 1);
    }

    /// Fills `out` (interleaved). Call from the audio callback with the callback's own time.
    pub fn pull(&mut self, out: &mut [f32], now_ms: f64) {
        let n = out.len() / self.ch;
        let block_ms = n as f64 / MS;
        if self.next.is_none() {
            out.fill(0.0);
            return;
        }
        // Nothing for two seconds: the sender stopped. Go quiet and start clean when it returns.
        if now_ms - self.base - self.newest as f64 * FRAME_MS > 2000.0 {
            self.reset();
            out.fill(0.0);
            return;
        }

        let goal = self.target + block_ms;
        if !self.delay_init {
            self.delay_init = true;
            // Lead in with silence so that playback starts exactly at the goal.
            let have = now_ms - self.base - self.next.unwrap() as f64 * FRAME_MS;
            let lead = ((goal - have).clamp(0.0, 500.0) * MS) as usize + TAPS;
            self.pcm.resize(lead * self.ch, 0.0);
            self.pos = (TAPS / 2) as f64;
            self.delay = goal;
        }
        let play_ms = self.next.unwrap() as f64 * FRAME_MS - self.buffered() / MS;
        let measured = now_ms - self.base - play_ms;
        self.delay += (measured - self.delay) * (block_ms / 200.0).min(1.0);
        let err = self.delay - goal;

        if err.abs() > 200.0 {
            self.jump(err);
        } else {
            self.since_splice += block_ms;
            if self.since_splice > 30.0 {
                self.splice(err);
            }
        }

        let err = self.delay - goal;
        let rate = if err.abs() < 0.4 { 0.0 } else { (err / 1500.0).clamp(-0.003, 0.003) };
        let step = 1.0 + rate;
        while self.buffered() < n as f64 * step + (TAPS / 2 + 1) as f64 {
            self.decode_next();
        }
        self.render(out, step);
        self.delay -= rate * block_ms;
        self.compact();
    }

    fn render(&mut self, out: &mut [f32], step: f64) {
        let half = TAPS / 2 - 1;
        for o in out.chunks_exact_mut(self.ch) {
            let i = self.pos as usize;
            let frac = self.pos - i as f64;
            if frac < 1e-6 {
                o.copy_from_slice(&self.pcm[i * self.ch..(i + 1) * self.ch]);
            } else {
                let p = frac * PHASES as f64;
                let (a, b, m) = (p as usize, p as usize + 1, (p - p.floor()) as f32);
                for (c, v) in o.iter_mut().enumerate() {
                    let mut acc = 0.0;
                    for t in 0..TAPS {
                        let w = self.sinc[a][t] * (1.0 - m) + self.sinc[b][t] * m;
                        acc += w * self.pcm[(i + t - half) * self.ch + c];
                    }
                    *v = acc;
                }
            }
            self.pos += step;
        }
    }

    fn compact(&mut self) {
        let keep = RATE / 40;
        let i = self.pos as usize;
        if i > keep * 4 {
            let drop = i - keep;
            self.pcm.drain(..drop * self.ch);
            self.pos -= drop as f64;
        }
    }

    fn jump(&mut self, err: f64) {
        let frames = (err / FRAME_MS).round() as i64;
        let next = self.next.unwrap() as i64 + frames;
        if next >= 0 {
            self.next = Some(next as u32);
            self.delay -= frames as f64 * FRAME_MS;
        }
    }

    /// Removes or repeats one well-matched stretch of audio, crossfaded over 4 ms.
    fn splice(&mut self, err: f64) {
        let (min_lag, max_lag) = ((2.0 * MS) as usize, (12.0 * MS) as usize);
        let fade = (4.0 * MS) as usize;
        if err > 4.0 {
            let max_lag = max_lag.min((err * MS) as usize);
            // Only shorten when the audio needed is really here; concealed audio is no saving.
            while self.buffered() < (max_lag + fade + TAPS) as f64 {
                if !self.has(self.next.unwrap()) {
                    return;
                }
                self.decode_next();
            }
            let at = self.pos as usize + TAPS / 2;
            let (lag, corr) = self.best_lag(at, min_lag, max_lag, fade);
            if corr < self.needed_corr(err) {
                return;
            }
            self.crossfade(at, at + lag, fade);
            self.pcm.drain((at + fade) * self.ch..(at + fade + lag) * self.ch);
            self.delay -= lag as f64 / MS;
            self.since_splice = 0.0;
        } else if err < -3.0 {
            let at = self.pos as usize + TAPS / 2;
            if at < max_lag {
                return;
            }
            while self.buffered() < (fade + TAPS) as f64 {
                if !self.has(self.next.unwrap()) {
                    return;
                }
                self.decode_next();
            }
            // Repeat what was just played: fade from `at` back to `at - lag`, then continue.
            let (lag, corr) = self.best_lag_back(at, min_lag, max_lag, fade);
            if corr < self.needed_corr(err) {
                return;
            }
            let ch = self.ch;
            let mut seg = self.pcm[(at - lag) * ch..(at + fade) * ch].to_vec();
            for i in 0..fade {
                let g = i as f32 / fade as f32;
                for c in 0..ch {
                    seg[i * ch + c] = seg[i * ch + c] * g + self.pcm[(at + i) * ch + c] * (1.0 - g);
                }
            }
            self.pcm.splice(at * ch..(at + fade) * ch, seg);
            self.delay += lag as f64 / MS;
            self.since_splice = 0.0;
        }
    }

    fn needed_corr(&self, err: f64) -> f64 {
        // Become less picky the longer a correction is overdue.
        (0.9 - self.since_splice / 1500.0 - err.abs() / 150.0).max(0.0)
    }

    fn corr(&self, a: usize, b: usize, len: usize) -> f64 {
        let ch = self.ch;
        let (mut ab, mut aa, mut bb) = (0f64, 1e-9f64, 1e-9f64);
        for i in (0..len).step_by(2) {
            let x = self.pcm[(a + i) * ch] as f64;
            let y = self.pcm[(b + i) * ch] as f64;
            ab += x * y;
            aa += x * x;
            bb += y * y;
        }
        if aa < 1e-6 && bb < 1e-6 { 1.0 } else { ab / (aa * bb).sqrt() }
    }

    fn best_lag(&self, at: usize, lo: usize, hi: usize, len: usize) -> (usize, f64) {
        (lo..=hi.max(lo)).step_by(2).map(|l| (l, self.corr(at, at + l, len))).fold((lo, -2.0), |b, x| if x.1 > b.1 { x } else { b })
    }

    fn best_lag_back(&self, at: usize, lo: usize, hi: usize, len: usize) -> (usize, f64) {
        (lo..=hi).step_by(2).map(|l| (l, self.corr(at, at - l, len))).fold((lo, -2.0), |b, x| if x.1 > b.1 { x } else { b })
    }

    fn crossfade(&mut self, a: usize, b: usize, len: usize) {
        for i in 0..len {
            let g = i as f32 / len as f32;
            for c in 0..self.ch {
                let y = self.pcm[(b + i) * self.ch + c];
                let x = &mut self.pcm[(a + i) * self.ch + c];
                *x = *x * (1.0 - g) + y * g;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::Encoder;

    /// Loss, reordering, repeats, stalls, sequence jumps and odd callback sizes must never panic
    /// or produce invalid audio.
    #[test]
    fn survives_hostile_input() {
        let mut x = 0x1234_5678_9abc_def1u64;
        let mut r = move |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        let mut enc = Encoder::new(1, 96).unwrap();
        let mut buf = [0u8; MAX_FRAME_BYTES];
        let pcm: Vec<f32> = (0..FRAME).map(|i| (i as f32 * 0.1).sin() * 0.5).collect();
        let n = enc.encode(&pcm, &mut buf).unwrap();
        let junk: Vec<u8> = (0..60).map(|_| r(256) as u8).collect();
        for ch in [1, 2] {
            let mut p = Playout::new(ch).unwrap();
            let (mut seq, mut now) = (0u32, 0f64);
            for _ in 0..60_000 {
                now += r(6) as f64;
                match r(1000) {
                    0 => seq = r(1 << 32) as u32,
                    1 => now += r(3000) as f64,
                    2 => p.set_smoothness(r(100) as f32 / 99.0),
                    _ => {}
                }
                for _ in 0..r(4) {
                    seq = seq.wrapping_add(1);
                    let s = seq.wrapping_sub(r(5) as u32);
                    let f: &[u8] = if r(20) == 0 { &junk } else { &buf[..n] };
                    if r(5) > 0 {
                        p.insert(s, 1 + r(4) as u32, (0..r(18)).map(|_| f), now);
                    }
                }
                let mut out = vec![0f32; (1 + r(512) as usize) * ch];
                p.pull(&mut out, now);
                assert!(out.iter().all(|v| v.is_finite() && v.abs() < 8.0));
            }
        }
    }
}
