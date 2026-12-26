//! Bytes on the wire. Everything a peer sends beyond the handshake is encrypted.

use std::net::SocketAddr;

/// Stays under the smallest common path MTU, so WiFi and VPN links never fragment.
pub const MAX_PACKET: usize = 1200;

pub const JOIN: u8 = 0x01;
pub const RELAY: u8 = 0x03;
pub const LEAVE: u8 = 0x04;
pub const TOKEN: u8 = 0x81;
pub const PEERS: u8 = 0x82;
pub const RELAYED: u8 = 0x83;
pub const HELLO: u8 = 0x10;
pub const WELCOME: u8 = 0x11;
pub const DATA: u8 = 0x12;
pub const PUNCH: u8 = 0x13;

pub const M_AUDIO: u8 = 0;
pub const M_PING: u8 = 1;
pub const M_PONG: u8 = 2;
pub const M_REPORT: u8 = 3;
pub const M_INFO: u8 = 4;
pub const M_CHAT: u8 = 5;
pub const M_CHAT_ACK: u8 = 6;
pub const M_BYE: u8 = 7;
pub const M_BEAT: u8 = 8;

pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    pub fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    pub fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }
    pub fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }
    pub fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }
    pub fn f32(&mut self) -> Option<f32> {
        self.array().map(f32::from_le_bytes).filter(|v| v.is_finite())
    }
    pub fn addr(&mut self) -> Option<SocketAddr> {
        let n = self.u8()? as usize;
        std::str::from_utf8(self.take(n)?).ok()?.parse().ok()
    }
    pub fn addrs(&mut self) -> Option<Vec<SocketAddr>> {
        let n = self.u8()?.min(8);
        (0..n).map(|_| self.addr()).collect()
    }
}

pub fn put_addr(v: &mut Vec<u8>, a: &SocketAddr) {
    let s = a.to_string();
    v.push(s.len() as u8);
    v.extend_from_slice(s.as_bytes());
}

pub fn put_addrs(v: &mut Vec<u8>, a: &[SocketAddr]) {
    let n = a.len().min(8);
    v.push(n as u8);
    a[..n].iter().for_each(|x| put_addr(v, x));
}

/// Lays out one audio packet: the newest frame, then as many repeats as asked for and fit.
pub fn put_audio<'a>(v: &mut Vec<u8>, ch: u8, stride: u8, seq: u32, frames: impl Iterator<Item = &'a [u8]>) {
    v.extend_from_slice(&[M_AUDIO, ch, stride]);
    v.extend_from_slice(&seq.to_le_bytes());
    for f in frames {
        if v.len() + 2 + f.len() > MAX_PACKET - 64 {
            break;
        }
        v.extend_from_slice(&(f.len() as u16).to_le_bytes());
        v.extend_from_slice(f);
    }
}

pub struct AudioPacket<'a> {
    pub ch: u8,
    pub stride: u8,
    pub seq: u32,
    pub frames: Frames<'a>,
}

pub struct Frames<'a>(Reader<'a>);

impl<'a> Iterator for Frames<'a> {
    type Item = &'a [u8];
    fn next(&mut self) -> Option<&'a [u8]> {
        let n = self.0.u16()? as usize;
        self.0.take(n)
    }
}

/// Parses the part of an audio message after its type byte.
pub fn parse_audio(b: &[u8]) -> Option<AudioPacket<'_>> {
    let mut r = Reader(b);
    let (ch, stride, seq) = (r.u8()?, r.u8()?, r.u32()?);
    ((1..=2).contains(&ch) && (1..=4).contains(&stride)).then_some(AudioPacket { ch, stride, seq, frames: Frames(r) })
}
