//! Input effects, limiter and metronome.

use crate::codec::RATE;

const SR: f32 = RATE as f32;

fn coef(ms: f32) -> f32 {
    1.0 - (-1000.0 / (ms * SR)).exp()
}
pub fn db(x: f32) -> f32 {
    20.0 * x.max(1e-6).log10()
}
pub fn from_db(x: f32) -> f32 {
    10f32.powf(x / 20.0)
}

/// Second-order high-pass: removes rumble and handling noise.
#[derive(Default, Clone)]
pub struct LowCut {
    z: [f32; 2],
}

impl LowCut {
    pub fn process(&mut self, x: f32, hz: f32) -> f32 {
        let g = (std::f32::consts::PI * hz / SR).tan();
        let k = std::f32::consts::SQRT_2;
        let a = 1.0 / (1.0 + g * (g + k));
        let v3 = x - self.z[1];
        let v1 = a * (self.z[0] + g * v3);
        let v2 = self.z[1] + g * v1;
        self.z = [2.0 * v1 - self.z[0], 2.0 * v2 - self.z[1]];
        x - k * v1 - v2
    }
}

#[derive(Default, Clone)]
pub struct Gate {
    env: f32,
    gain: f32,
    hold: u32,
}

impl Gate {
    /// `closed` is what is left through while closed, 0 to 1.
    pub fn process(&mut self, x: f32, threshold_db: f32, closed: f32) -> f32 {
        self.env += (x.abs() - self.env) * if x.abs() > self.env { coef(1.0) } else { coef(50.0) };
        if db(self.env) > threshold_db {
            self.hold = RATE as u32 / 5;
        }
        self.hold = self.hold.saturating_sub(1);
        let (to, ms) = if self.hold > 0 { (1.0, 2.0) } else { (closed, 80.0) };
        self.gain += (to - self.gain) * coef(ms);
        x * self.gain
    }
}

/// Soft 3:1 compressor with make-up gain, driven by one "amount" control.
#[derive(Default, Clone)]
pub struct Compressor {
    env: f32,
}

impl Compressor {
    pub fn process(&mut self, x: f32, amount: f32) -> f32 {
        self.env += (x.abs() - self.env) * if x.abs() > self.env { coef(4.0) } else { coef(120.0) };
        let threshold = -36.0 * amount;
        let over = (db(self.env) - threshold).max(0.0);
        x * from_db(-over * 2.0 / 3.0 + 12.0 * amount)
    }
}

/// Keeps peaks under full scale. Linked across channels.
#[derive(Clone)]
pub struct Limiter {
    gain: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self { gain: 1.0 }
    }
}

impl Limiter {
    pub fn process(&mut self, frame: &mut [f32]) {
        const CEIL: f32 = 0.97;
        let peak = frame.iter().fold(0f32, |m, v| m.max(v.abs()));
        let want = if peak > CEIL { CEIL / peak } else { 1.0 };
        self.gain = if want < self.gain { want } else { self.gain + (want - self.gain) * coef(150.0) };
        frame.iter_mut().for_each(|v| *v *= self.gain);
    }
}

#[derive(Default)]
pub struct Metronome {
    at: f64,
    beat: u32,
    t: f32,
}

impl Metronome {
    pub fn next(&mut self, bpm: f32, beats: u32) -> f32 {
        self.at += 1.0;
        let period = 60.0 * SR as f64 / bpm.clamp(20.0, 400.0) as f64;
        if self.at >= period {
            self.at -= period;
            self.beat = (self.beat + 1) % beats.max(1);
            self.t = 0.0;
        }
        self.t += 1.0 / SR;
        let hz = if self.beat == 0 { 1500.0 } else { 1000.0 };
        (std::f32::consts::TAU * hz * self.t).sin() * (-self.t * 90.0).exp() * 0.5
    }

    /// Whether the last sample began a beat.
    pub fn struck(&self) -> bool {
        self.t <= 1.0 / SR
    }
}

const HALF: usize = 16;
const PHASES: usize = 256;

/// Converts interleaved stereo between sample rates without allocating while running.
pub struct Resampler {
    /// Input frames per output frame.
    step: f64,
    table: Vec<[f32; HALF * 2]>,
    held: Vec<[f32; 2]>,
    /// Where the next output frame lies in `held`.
    pos: f64,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        // When going down, also remove what the lower rate cannot carry.
        let cut = (to as f64 / from as f64).min(1.0) * 0.95;
        let row = |p: usize| {
            let at = |i: usize| i as f64 - (HALF - 1) as f64 - p as f64 / PHASES as f64;
            let w: [f64; HALF * 2] = std::array::from_fn(|i| {
                let x = at(i);
                let arc = std::f64::consts::PI * x * cut;
                let sinc = if arc.abs() < 1e-9 { 1.0 } else { arc.sin() / arc };
                let t = (std::f64::consts::PI * x / HALF as f64).cos();
                sinc * if x.abs() < HALF as f64 { 0.42 + 0.5 * t + 0.08 * (2.0 * t * t - 1.0) } else { 0.0 }
            });
            let sum: f64 = w.iter().sum();
            w.map(|v| (v / sum) as f32)
        };
        let mut held = Vec::with_capacity(1 << 15);
        held.resize(HALF * 2, [0.0; 2]);
        Self { step: from as f64 / to as f64, table: (0..=PHASES).map(row).collect(), held, pos: 0.0 }
    }

    fn at_pos(&mut self) -> [f32; 2] {
        let i = self.pos as usize;
        let p = (self.pos - i as f64) * PHASES as f64;
        let (k, f) = (p as usize, p.fract() as f32);
        let (a, b) = (&self.table[k], &self.table[k + 1]);
        let mut y = [0f32; 2];
        for (j, x) in self.held[i..i + HALF * 2].iter().enumerate() {
            let c = a[j] + (b[j] - a[j]) * f;
            y[0] += x[0] * c;
            y[1] += x[1] * c;
        }
        self.pos += self.step;
        y
    }

    fn forget(&mut self) {
        let used = (self.pos as usize).min(self.held.len());
        self.held.drain(..used);
        self.pos -= used as f64;
    }

    /// Takes one input frame and hands over whatever output it completes.
    pub fn push(&mut self, frame: [f32; 2], mut out: impl FnMut([f32; 2])) {
        self.held.push(frame);
        while self.pos as usize + HALF * 2 <= self.held.len() {
            let y = self.at_pos();
            out(y);
        }
        self.forget();
    }

    /// How many input frames `pull` needs for `n` output frames.
    pub fn needs(&self, n: usize) -> usize {
        let last = self.pos + self.step * n.saturating_sub(1) as f64;
        (last as usize + HALF * 2 + 1).saturating_sub(self.held.len())
    }

    pub fn pull(&mut self, input: &[f32], out: &mut [f32]) {
        self.held.extend(input.chunks_exact(2).map(|f| [f[0], f[1]]));
        for f in out.chunks_exact_mut(2) {
            let y = self.at_pos();
            f.copy_from_slice(&y);
        }
        self.forget();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: u32, n: usize) -> Vec<f32> {
        (0..n).flat_map(|i| [(std::f64::consts::TAU * hz * i as f64 / rate as f64).sin() as f32; 2]).collect()
    }

    /// Everything that is not the tone, relative to the tone, in dB.
    fn dirt(v: &[f32], hz: f64, rate: u32) -> f64 {
        let v: Vec<f64> = v.chunks_exact(2).map(|f| f[0] as f64).collect();
        let w = |i: usize| std::f64::consts::TAU * hz * i as f64 / rate as f64;
        let n = v.len() as f64;
        let (s, c) = v.iter().enumerate().fold((0.0, 0.0), |(s, c), (i, x)| (s + x * w(i).sin() * 2.0 / n, c + x * w(i).cos() * 2.0 / n));
        assert!(((s * s + c * c).sqrt() - 1.0).abs() < 0.02, "level {}", (s * s + c * c).sqrt());
        let rest: f64 = v.iter().enumerate().map(|(i, x)| (x - s * w(i).sin() - c * w(i).cos()).powi(2)).sum::<f64>() / n;
        10.0 * (rest * 2.0).log10()
    }

    #[test]
    fn resampling_is_clean_both_ways() {
        for (from, to) in [(48000, 44100), (48000, 96000), (44100, 48000), (16000, 48000), (24000, 48000), (96000, 48000), (48000, 16000)] {
            // A whole number of cycles in one second, so the measurement itself adds nothing.
            let x = tone(1000.0, from, from as usize * 2);
            let (mut a, mut b) = (Resampler::new(from, to), Resampler::new(from, to));
            let mut pushed = vec![];
            x.chunks_exact(2).for_each(|f| a.push([f[0], f[1]], |y| pushed.extend(y)));
            let (mut pulled, mut at) = (vec![], 0);
            for n in [1usize, 117, 128, 512].iter().cycle() {
                let need = b.needs(*n) * 2;
                if at + need > x.len() {
                    break;
                }
                let mut o = vec![0.0; n * 2];
                b.pull(&x[at..at + need], &mut o);
                at += need;
                pulled.extend(o);
            }
            for v in [pushed, pulled] {
                let sec = &v[4000..4000 + to as usize * 2];
                let d = dirt(sec, 1000.0, to);
                assert!(d < -60.0, "{from} to {to}: {d:.0} dB");
            }
        }
    }
}
