//! Runs this engine and SonoBus's own AOO engine through the same simulated network.
//! `bench/run.sh` builds the reference and drives this.

use rustysonus::{codec::*, playout::*};
use std::{env, fs, io::Write};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn exp(&mut self, mean: f64) -> f64 {
        -mean * (1.0 - self.next()).ln()
    }
    fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next()
    }
}

/// Per millisecond: extra delay for a packet sent then, loss probability, mean per-packet jitter.
struct Channel(Vec<[f64; 3]>);
const BASE_MS: f64 = 10.0;

fn wifi(rng: &mut Rng, ms: usize, jitter: f64, gap_s: f64, freeze: (f64, f64), burst_gap_s: f64, burst_ms: f64) -> Vec<[f64; 3]> {
    let mut v = vec![[0.0, 0.0002, jitter]; ms];
    let mut t = 0.0;
    loop {
        // A gap of 0 means never.
        t += if gap_s > 0.0 { rng.exp(gap_s * 1000.0) } else { f64::MAX };
        let len = rng.range(freeze.0, freeze.1);
        if t as usize >= ms {
            break;
        }
        for i in 0..len as usize {
            if let Some(x) = v.get_mut(t as usize + i) {
                x[0] = f64::max(x[0], len - i as f64);
            }
        }
        t += len;
    }
    t = 0.0;
    loop {
        // A gap of 0 means never.
        t += if burst_gap_s > 0.0 { rng.exp(burst_gap_s * 1000.0) } else { f64::MAX };
        let len = 1.0 + rng.exp(burst_ms);
        if t as usize >= ms {
            break;
        }
        for i in 0..len as usize {
            if let Some(x) = v.get_mut(t as usize + i) {
                x[1] = 0.85;
            }
        }
        t += len;
    }
    v
}

fn channel(name: &str, seed: u64, ms: usize) -> Channel {
    let mut r = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1);
    Channel(match name {
        "ethernet" => wifi(&mut r, ms, 0.2, 0.0, (0.0, 0.0), 0.0, 0.0),
        "good" => wifi(&mut r, ms, 1.0, 4.0, (5.0, 20.0), 3.0, 6.0),
        "bad" => wifi(&mut r, ms, 2.5, 1.5, (15.0, 70.0), 0.5, 12.0),
        "awful" => wifi(&mut r, ms, 4.0, 0.9, (30.0, 140.0), 0.3, 20.0),
        "recovers" => {
            let mut v = wifi(&mut r, ms / 3, 4.0, 0.9, (30.0, 140.0), 0.3, 20.0);
            v.extend(wifi(&mut r, ms - ms / 3, 0.5, 0.0, (0.0, 0.0), 0.0, 0.0));
            v
        }
        _ => panic!("unknown scenario {name}"),
    })
}

/// Plucked notes over shaped noise: every moment is unique, so delay can be measured by matching.
fn signal(seconds: usize) -> Vec<f32> {
    let mut r = Rng(77);
    let n = seconds * RATE;
    let mut out = vec![0f32; n];
    let mut t = 0;
    while t < n {
        let f = 110.0 * 2f64.powf((r.next() * 36.0).floor() / 12.0);
        let len = (RATE as f64 * 0.7) as usize;
        for i in 0..len.min(n - t) {
            let x = i as f64 / RATE as f64;
            let mut s = 0.0;
            for h in 1..6 {
                s += (std::f64::consts::TAU * f * h as f64 * x).sin() / h as f64 * (-x * 4.0 * h as f64).exp();
            }
            out[t + i] += (s * 0.18 * (i as f64 / 100.0).min(1.0)) as f32;
        }
        t += (RATE as f64 * r.range(0.08, 0.2)) as usize;
    }
    let mut lp = 0.0;
    for v in &mut out {
        lp += 0.15 * (r.next() * 2.0 - 1.0 - lp);
        *v = *v * 0.6 + (lp * 0.45) as f32;
    }
    out
}

fn ours(input: &[f32], ch: &Channel, seed: u64, smooth: f32, block: usize) -> Vec<f32> {
    let mut r = Rng(seed * 7919 + 3);
    let mut enc = Encoder::new(1, 96).unwrap();
    let mut play = Playout::new(1).unwrap();
    play.set_smoothness(smooth);
    let mut out = vec![0f32; input.len()];
    let mut wire: Vec<(f64, u32, u32, Vec<Vec<u8>>)> = vec![];
    let mut history: Vec<Vec<u8>> = vec![];
    let (mut last_arrival, mut seq, mut taken) = (0f64, 0u32, 0usize);
    let mut depths = std::collections::VecDeque::from(vec![(4u8, 1u8); (300.0 / (block as f64 / 48.0)) as usize]);
    let mut buf = [0u8; MAX_FRAME_BYTES];
    let trace = env::var_os("TRACE").is_some();
    for b in 0..input.len() / block {
        let now = (b * block) as f64 / 48.0;
        while wire.first().is_some_and(|p| p.0 <= now) {
            let p = wire.remove(0);
            play.insert(p.1, p.2, p.3.iter().map(|f| &f[..]), p.0);
        }
        play.pull(&mut out[b * block..(b + 1) * block], now);
        let s = play.stats();
        if trace && b % 188 == 0 {
            eprintln!("{:6.1}s {s:?}", now / 1000.0);
        }
        depths.push_back((s.want_depth, s.want_stride));
        let (depth, stride) = depths.pop_front().unwrap();
        while taken + FRAME <= (b + 1) * block {
            // A captured block is handed over when its last sample exists, like the reference harness.
            let n = enc.encode(&input[taken..taken + FRAME], &mut buf).unwrap();
            taken += FRAME;
            history.insert(0, buf[..n].to_vec());
            history.truncate(MAX_DEPTH + 1);
            seq += 1;
            if seq % stride as u32 != 0 {
                continue;
            }
            let c = ch.0[(now as usize).min(ch.0.len() - 1)];
            if r.next() >= c[1] {
                last_arrival = f64::max(last_arrival, now + BASE_MS + c[0] + r.exp(c[2]));
                wire.push((last_arrival, seq, stride as u32, history.iter().take(depth as usize + 1).cloned().collect()));
            }
        }
    }
    out
}

fn match_at(x: &[f32], y: &[f32]) -> f32 {
    let (mut xy, mut xx, mut yy) = (0f32, 1e-9f32, 1e-9f32);
    for (a, b) in x.iter().zip(y) {
        xy += a * b;
        xx += a * a;
        yy += b * b;
    }
    xy / (xx * yy).sqrt()
}

/// For each 20 ms of output: how late it is, or `None` if it matches nothing in the input.
/// Searches coarsely on every 8th sample, then to the exact sample, below about 3 kHz.
fn measure(input: &[f32], output: &[f32]) -> Vec<Option<f64>> {
    const D: usize = 8;
    let smooth = |v: &[f32]| (0..v.len() - D).map(|i| v[i..i + D].iter().sum::<f32>() / D as f32).collect::<Vec<f32>>();
    let (fa, fb) = (smooth(input), smooth(output));
    let thin = |v: &[f32]| v.iter().step_by(D).copied().collect::<Vec<f32>>();
    let (a, b) = (thin(&fa), thin(&fb));
    let (win, max_lag) = (20 * RATE / 1000 / D, 500 * RATE / 1000 / D);
    let (mut res, mut t, mut near) = (vec![], max_lag + 1, 0i64);
    let mut corr = vec![0f32; max_lag];
    while t + win < b.len() {
        for (lag, c) in corr.iter_mut().enumerate() {
            *c = match_at(&a[t - lag..t - lag + win], &b[t..t + win]);
        }
        let top = corr.iter().copied().fold(0f32, f32::max);
        let y = &fb[t * D..(t + win) * D];
        let mut fine: Vec<(f32, i64)> = vec![];
        for l in 0..max_lag {
            let peak = corr[l] >= corr[l.saturating_sub(1)] && corr[l] >= corr[(l + 1).min(max_lag - 1)];
            if peak && corr[l] > top - 0.2 && corr[l] > 0.5 {
                for f in (l * D).saturating_sub(D)..=l * D + D {
                    let from = t * D - f;
                    fine.push((match_at(&fa[from..from + win * D], y), f as i64));
                }
            }
        }
        // Music repeats itself, so of the delays that match about equally well take the one nearest the last.
        let top = fine.iter().map(|f| f.0).fold(0f32, f32::max);
        let best = fine.iter().filter(|f| f.0 >= top - 0.01).min_by_key(|f| (f.1 - near).abs());
        res.push(best.filter(|_| top > 0.9).map(|f| {
            near = f.1;
            f.1 as f64 / 48.0
        }));
        t += win;
    }
    res
}

fn read_f32(p: &str) -> Vec<f32> {
    fs::read(p).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect()
}
fn write_f32(p: &str, v: &[f32]) {
    fs::write(p, v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
}

fn report(label: &str, input: &[f32], output: &[f32]) {
    // The first five seconds are start-up for both engines.
    let m = measure(input, output);
    let m = &m[250.min(m.len())..];
    if env::var_os("TRACE").is_some() {
        for (i, c) in m.chunks(25).enumerate() {
            let v: Vec<f64> = c.iter().flatten().copied().collect();
            eprintln!("{:5.1}s  {:.1} ms  damaged {}", 5.5 + i as f64 * 0.5, v.iter().sum::<f64>() / v.len().max(1) as f64, c.len() - v.len());
        }
    }
    let mut good: Vec<f64> = m.iter().flatten().copied().collect();
    good.sort_by(f64::total_cmp);
    let q = |p: f64| good.get(((good.len() as f64 - 1.0) * p) as usize).copied().unwrap_or(f64::NAN);
    let tail: Vec<f64> = m[m.len() * 9 / 10..].iter().flatten().copied().collect();
    let end = tail.iter().sum::<f64>() / tail.len().max(1) as f64;
    let bad = 100.0 * (1.0 - good.len() as f64 / m.len() as f64);
    println!("{label}\t{:.1}\t{:.1}\t{end:.1}\t{bad:.2}", q(0.5), q(0.95));
}

fn main() {
    let a: Vec<String> = env::args().collect();
    let arg = |i: usize| a.get(i).map(String::as_str).unwrap_or_else(|| panic!("missing argument {i}"));
    match arg(1) {
        "prepare" => {
            let (dir, name, seed, secs) = (arg(2), arg(3), arg(4).parse().unwrap(), arg(5).parse::<usize>().unwrap());
            write_f32(&format!("{dir}/in.f32"), &signal(secs));
            let mut f = std::io::BufWriter::new(fs::File::create(format!("{dir}/{name}-{seed}.csv")).unwrap());
            for c in channel(name, seed, secs * 1000).0 {
                writeln!(f, "{} {} {}", c[0], c[1], c[2]).unwrap();
            }
        }
        "ours" => {
            let (dir, name, seed) = (arg(2), arg(3), arg(4).parse().unwrap());
            // "0.5" or "0.5@64", where 64 is the sound card's buffer.
            let (smooth, block) = arg(5).split_once('@').unwrap_or((arg(5), "128"));
            let input = read_f32(&format!("{dir}/in.f32"));
            let out = ours(&input, &channel(name, seed, input.len() / 48), seed, smooth.parse().unwrap(), block.parse().unwrap());
            report(&format!("{name}\t{seed}\trusty-{}", arg(5)), &input, &out);
        }
        "score" => report(arg(4), &read_f32(arg(2)), &read_f32(arg(3))),
        _ => panic!("usage: bench prepare|ours|score"),
    }
}
