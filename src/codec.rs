//! Thin wrapper over Opus in its low-delay mode.

use opus::{Application, Bitrate, Channels};

pub const RATE: usize = 48_000;
/// 2.5 ms, the shortest Opus frame. On poor links two frames share a packet, see `Playout::stats`.
pub const FRAME: usize = 120;
pub const FRAME_MS: f64 = FRAME as f64 * 1000.0 / RATE as f64;
pub const MAX_FRAME_BYTES: usize = 400;

fn channels(n: usize) -> Channels {
    if n == 1 { Channels::Mono } else { Channels::Stereo }
}

pub struct Encoder(opus::Encoder);

impl Encoder {
    pub fn new(ch: usize, kbps_per_channel: u32) -> Result<Self, opus::Error> {
        let mut e = opus::Encoder::new(RATE as u32, channels(ch), Application::LowDelay)?;
        e.set_complexity(9)?;
        let mut s = Self(e);
        s.set_bitrate(ch, kbps_per_channel)?;
        Ok(s)
    }

    pub fn set_bitrate(&mut self, ch: usize, kbps_per_channel: u32) -> Result<(), opus::Error> {
        self.0.set_bitrate(Bitrate::Bits((kbps_per_channel * 1000 * ch as u32) as i32))
    }

    pub fn encode(&mut self, pcm: &[f32], out: &mut [u8]) -> Result<usize, opus::Error> {
        self.0.encode_float(pcm, out)
    }
}

pub struct Decoder {
    inner: opus::Decoder,
    ch: usize,
}

impl Decoder {
    pub fn new(ch: usize) -> Result<Self, opus::Error> {
        Ok(Self { inner: opus::Decoder::new(RATE as u32, channels(ch))?, ch })
    }

    /// Decodes one frame, or conceals a missing one when `data` is `None`.
    pub fn decode(&mut self, data: Option<&[u8]>, out: &mut [f32]) {
        let n = FRAME * self.ch;
        if self.inner.decode_float(data.unwrap_or(&[]), &mut out[..n], false).is_err() {
            out[..n].fill(0.0);
        }
        // Damaged data can decode to enormous values, which would hurt in headphones.
        out[..n].iter_mut().for_each(|v| *v = if v.is_finite() { v.clamp(-2.0, 2.0) } else { 0.0 });
    }
}
