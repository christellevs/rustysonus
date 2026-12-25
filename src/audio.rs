//! Sound devices: opens input and output, runs input effects, and keeps both ends short.

use crate::{
    codec::RATE,
    dsp::*,
    mixer::{MAX_BLOCK, Mixer},
    session::Mic,
    state::*,
};
use cpal::{BufferSize, InterfaceType, SampleFormat, StreamConfig, SupportedBufferSize, traits::*};
use rtrb::RingBuffer;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
};

/// Settings the input callback reads live.
pub struct Controls {
    pub gain: AtomicF32,
    pub muted: AtomicBool,
    pub monitor: AtomicF32,
    pub low_cut: AtomicBool,
    pub gate: AtomicBool,
    pub gate_db: AtomicF32,
    /// What a closed gate leaves through, 0 to 1.
    pub gate_left: AtomicF32,
    pub compress: AtomicF32,
    pub metronome: AtomicBool,
    pub bpm: AtomicF32,
    pub beats: AtomicU32,
    pub level: AtomicF32,
    /// Level before the gate and gain.
    pub raw_level: AtomicF32,
    /// Times the sound card ran dry.
    pub glitches: AtomicU32,
    /// First input channel to use, from 0.
    pub channel: AtomicU32,
    pub broken: AtomicBool,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            gain: AtomicF32::new(1.0),
            muted: false.into(),
            monitor: AtomicF32::default(),
            low_cut: true.into(),
            gate: false.into(),
            gate_db: AtomicF32::new(-50.0),
            gate_left: AtomicF32::default(),
            compress: AtomicF32::default(),
            metronome: false.into(),
            bpm: AtomicF32::new(100.0),
            beats: 4.into(),
            level: AtomicF32::default(),
            raw_level: AtomicF32::default(),
            glitches: 0.into(),
            channel: 0.into(),
            broken: false.into(),
        }
    }
}

impl Controls {
    /// Only some reports mean that the device has to be opened again.
    fn trouble(&self, kind: cpal::ErrorKind) {
        match kind {
            cpal::ErrorKind::RealtimeDenied => {}
            cpal::ErrorKind::Xrun => _ = self.glitches.fetch_add(1, Relaxed),
            _ => self.broken.store(true, Relaxed),
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct DeviceInfo {
    pub name: String,
    pub bluetooth: bool,
    pub speakers: bool,
    pub channels: u16,
}

/// Choosing this as the input means listening only.
pub const NO_INPUT: &str = "None, just listen";

pub enum Input {
    /// Still opening. The system may be asking for permission, which can take as long as the person likes.
    Opening,
    Ready(DeviceInfo, cpal::Stream),
    Off(String),
}

pub struct Audio {
    _output: cpal::Stream,
    pub output: DeviceInfo,
    pub input: Arc<Mutex<Input>>,
}

fn info(d: &cpal::Device, channels: u16) -> DeviceInfo {
    let desc = d.description().ok();
    let name = desc.as_ref().map(|d| d.name().to_string()).unwrap_or_else(|| "Unknown device".into());
    let bluetooth = desc.is_some_and(|d| d.interface_type() == InterfaceType::Bluetooth) || name.contains("AirPods");
    let speakers = name.contains("Speaker");
    DeviceInfo { name, bluetooth, speakers, channels }
}

pub fn device_names() -> (Vec<String>, Vec<String>) {
    let host = cpal::default_host();
    let names = |it: Vec<cpal::Device>| it.iter().map(|d| info(d, 0).name).collect();
    (names(host.input_devices().map(Iterator::collect).unwrap_or_default()), names(host.output_devices().map(Iterator::collect).unwrap_or_default()))
}

fn pick(all: Vec<cpal::Device>, want: &str, default: Option<cpal::Device>) -> Option<cpal::Device> {
    all.into_iter().find(|d| !want.is_empty() && info(d, 0).name == want).or(default)
}

/// Prefers our own rate, then whatever the device already runs at. Bluetooth headsets rarely offer 48 kHz.
fn config(ranges: Vec<cpal::SupportedStreamConfigRange>, now: Option<u32>, prefer_ch: u16, frames: u32) -> Option<StreamConfig> {
    let all: Vec<_> = ranges.into_iter().filter(|r| r.sample_format() == SampleFormat::F32).collect();
    let rate = [Some(RATE as u32), now].into_iter().flatten().find(|x| all.iter().any(|r| r.contains_rate(*x)));
    let rate = rate.or_else(|| all.iter().map(|r| r.max_sample_rate()).max())?;
    let best = all.into_iter().filter(|r| r.contains_rate(rate)).min_by_key(|r| (r.channels() < prefer_ch, r.channels()))?;
    let buffer_size = match best.buffer_size() {
        SupportedBufferSize::Range { min, max } => BufferSize::Fixed(frames.clamp(*min, *max)),
        SupportedBufferSize::Unknown => BufferSize::Default,
    };
    Some(StreamConfig { channels: best.channels(), sample_rate: rate, buffer_size })
}

/// The system's choice, except that a Bluetooth microphone drags its headphones down to phone-call quality.
fn usual_input(host: &cpal::Host) -> Option<cpal::Device> {
    let d = host.default_input_device();
    if d.as_ref().is_some_and(|d| info(d, 0).bluetooth) {
        let built_in = |d: &cpal::Device| d.description().is_ok_and(|d| d.interface_type() == InterfaceType::BuiltIn);
        if let Some(b) = host.input_devices().ok().and_then(|mut all| all.find(built_in)) {
            return Some(b);
        }
    }
    d
}

struct InputChain {
    cut: [LowCut; 2],
    gate: [Gate; 2],
    comp: [Compressor; 2],
    limit: Limiter,
    click: Metronome,
    on: f32,
    /// Loudest sample since last asked, before the gate and gain.
    raw: f32,
}

impl InputChain {
    fn frame(&mut self, mut f: [f32; 2], c: &Controls) -> [f32; 2] {
        self.on += (if c.muted.load(Relaxed) { 0.0 } else { 1.0 } - self.on) * 0.005;
        let (gain, amount) = (c.gain.get() * self.on, c.compress.get());
        for (i, x) in f.iter_mut().enumerate() {
            if c.low_cut.load(Relaxed) {
                *x = self.cut[i].process(*x, 70.0);
            }
            self.raw = self.raw.max(x.abs());
            if c.gate.load(Relaxed) {
                *x = self.gate[i].process(*x, c.gate_db.get(), c.gate_left.get());
            }
            if amount > 0.01 {
                *x = self.comp[i].process(*x, amount);
            }
            *x *= gain;
        }
        if c.metronome.load(Relaxed) {
            let k = self.click.next(c.bpm.get(), c.beats.load(Relaxed));
            f.iter_mut().for_each(|x| *x += k);
        }
        self.limit.process(&mut f);
        f
    }
}

pub fn open(in_name: &str, out_name: &str, frames: u32, c: Arc<Controls>, shared: Arc<Shared>, mic: Arc<Mutex<Mic>>, mixer: Arc<Mutex<Mixer>>) -> Result<Audio, String> {
    let host = cpal::default_host();
    let out_dev = pick(host.output_devices().map(Iterator::collect).unwrap_or_default(), out_name, host.default_output_device()).ok_or("No sound output found.")?;
    let out_cfg = out_dev
        .supported_output_configs()
        .ok()
        .and_then(|r| config(r.collect(), out_dev.default_output_config().ok().map(|c| c.sample_rate()), 2, frames))
        .ok_or("This output uses a format we cannot play. Pick another one.")?;
    let output = info(&out_dev, out_cfg.channels);
    c.broken.store(false, Relaxed);
    let listen_only = in_name == NO_INPUT;

    // Our own sound travels from the input callback to the output callback for monitoring and recording.
    let (mut own_tx, mut own_rx) = RingBuffer::<f32>::new(RATE / 4 * 2);

    let shared_out = shared.clone();
    let (c3, in_name) = (c.clone(), in_name.to_string());
    let open_input = move || -> Result<(cpal::Stream, DeviceInfo), String> {
        let host = cpal::default_host();
        let dev = pick(host.input_devices().map(Iterator::collect).unwrap_or_default(), &in_name, usual_input(&host)).ok_or("No microphone found.")?;
        let cfg = dev
            .supported_input_configs()
            .ok()
            .and_then(|r| config(r.collect(), dev.default_input_config().ok().map(|c| c.sample_rate()), 1, frames))
            .ok_or("This input uses a format we cannot read.")?;
        let inf = info(&dev, cfg.channels);
        let ch = cfg.channels as usize;
        let c2 = c.clone();
        let mut chain =
            InputChain { cut: Default::default(), gate: Default::default(), comp: Default::default(), limit: Limiter::default(), click: Metronome::default(), on: 0.0, raw: 0.0 };
        let rate = cfg.sample_rate;
        let mut convert = (rate != RATE as u32).then(|| Resampler::new(rate, RATE as u32));
        let mut buf: Vec<f32> = Vec::with_capacity(MAX_BLOCK * 16);
        let stream = dev
            .build_input_stream(
                cfg,
                move |data: &[f32], i| {
                    let t = i.timestamp();
                    let late = t.callback.saturating_duration_since(t.capture).as_secs_f32() * 1000.0;
                    shared.input_ms.set(late.max(data.len() as f32 / ch as f32 * 1000.0 / rate as f32));
                    let first = (c.channel.load(Relaxed) as usize).min(ch - 1);
                    let second = if shared.stereo.load(Relaxed) { (first + 1).min(ch - 1) } else { first };
                    let mut peak = 0f32;
                    for part in data.chunks(MAX_BLOCK * ch) {
                        buf.clear();
                        let mut take = |f: [f32; 2]| {
                            let y = chain.frame(f, &c);
                            peak = peak.max(y[0].abs()).max(y[1].abs());
                            buf.extend(y);
                        };
                        for f in part.chunks_exact(ch).map(|f| [f[first], f[second]]) {
                            match &mut convert {
                                Some(r) => r.push(f, &mut take),
                                None => take(f),
                            }
                        }
                        if let Ok(mut m) = mic.try_lock() {
                            m.push(&buf);
                        }
                        buf.iter().for_each(|v| _ = own_tx.push(*v));
                    }
                    c.level.meter(peak);
                    c.raw_level.meter(std::mem::take(&mut chain.raw));
                },
                move |e| {
                    c2.trouble(e.kind());
                },
                None,
            )
            .map_err(|e| format!("The microphone would not open: {e}"))?;
        stream.play().map_err(|e| format!("The microphone would not start: {e}"))?;
        Ok((stream, inf))
    };
    let ch = out_cfg.channels as usize;
    let (c, c2, shared) = (c3.clone(), c3, shared_out);
    let rate = out_cfg.sample_rate;
    let mut convert = (rate != RATE as u32).then(|| Resampler::new(RATE as u32, rate));
    let mut stereo = vec![0f32; 8192 * 2];
    let mut converted = vec![0f32; 8192 * 2];
    let mut own = vec![0f32; 8192 * 2];
    let mut due = f64::MAX;
    let stream = out_dev
        .build_output_stream(
            out_cfg,
            move |data: &mut [f32], i| {
                let now = now_ms();
                let t = i.timestamp();
                let wanted = data.len() / ch;
                // Not every system reports running dry, but being called a whole block late means it did.
                let block = wanted as f64 * 1000.0 / rate as f64;
                if now > due + block + 2.0 {
                    c.glitches.fetch_add(1, Relaxed);
                }
                due = now + block;
                let n = convert.as_ref().map_or(wanted, |r| r.needs(wanted));
                let late = t.playback.saturating_duration_since(t.callback).as_secs_f32() * 1000.0;
                shared.output_ms.set(late);
                let (Some(buf), Some(converted), Ok(mut mix)) = (stereo.get_mut(..n * 2), converted.get_mut(..wanted * 2), mixer.try_lock()) else {
                    data.fill(0.0);
                    return;
                };
                while own_rx.slots() > n * 2 + RATE / 50 * 2 {
                    let _ = own_rx.pop();
                }
                let me = &mut own[..n * 2];
                me.iter_mut().for_each(|v| *v = own_rx.pop().unwrap_or(0.0));
                mix.render(buf, me, c.monitor.get(), now);
                let ready: &[f32] = match &mut convert {
                    Some(r) => {
                        r.pull(buf, converted);
                        converted
                    }
                    None => buf,
                };
                for (d, s) in data.chunks_exact_mut(ch).zip(ready.chunks_exact(2)) {
                    if ch == 1 {
                        d[0] = (s[0] + s[1]) * 0.5;
                    } else {
                        d.fill(0.0);
                        d[..2].copy_from_slice(s);
                    }
                }
            },
            move |e| {
                c2.trouble(e.kind());
            },
            None,
        )
        .map_err(|e| format!("The output would not open: {e}"))?;
    stream.play().map_err(|e| format!("The output would not start: {e}"))?;
    let input = Arc::new(Mutex::new(Input::Opening));
    if listen_only {
        *input.lock().unwrap() = Input::Off("Listening only.".into());
    } else {
        let slot = input.clone();
        std::thread::spawn(move || {
            let r = match open_input() {
                Ok((s, i)) => Input::Ready(i, s),
                Err(e) => Input::Off(format!("Listening only. {e}")),
            };
            *slot.lock().unwrap() = r;
        });
    }
    Ok(Audio { _output: stream, output, input })
}
