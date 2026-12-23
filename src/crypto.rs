//! Room secrets and per-pair encrypted sessions.

use argon2::{Algorithm, Argon2, Params, Version};
use snow::{Builder, HandshakeState, StatelessTransportState};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};

const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";

/// What a room name and password turn into. The server only ever sees `id`.
#[derive(Clone)]
pub struct Room {
    pub id: [u8; 16],
    key: [u8; 32],
}

impl Room {
    /// Deliberately slow (about 50 ms) so that a server operator cannot cheaply guess passwords.
    pub fn new(name: &str, password: &str) -> Self {
        let mut out = [0u8; 48];
        let salt = format!("rustysonus/1/{}", name.trim().to_lowercase());
        Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(32 * 1024, 2, 1, Some(48)).unwrap())
            .hash_password_into(password.as_bytes(), salt.as_bytes(), &mut out)
            .expect("fixed sizes are valid");
        Self { id: out[..16].try_into().unwrap(), key: out[16..].try_into().unwrap() }
    }

    fn prologue(&self, initiator: u64, responder: u64) -> Vec<u8> {
        [&self.id[..], &initiator.to_le_bytes(), &responder.to_le_bytes()].concat()
    }

    /// Starts a handshake. Returns the state and the message to send.
    pub fn hello(&self, me: u64, them: u64) -> Option<(HandshakeState, Vec<u8>)> {
        let p = self.prologue(me, them);
        let mut hs = Builder::new(PATTERN.parse().ok()?).psk(0, &self.key).ok()?.prologue(&p).ok()?.build_initiator().ok()?;
        let mut buf = [0u8; 128];
        let n = hs.write_message(&[], &mut buf).ok()?;
        Some((hs, buf[..n].to_vec()))
    }

    /// Answers a handshake. `None` means the other side does not know the password.
    pub fn welcome(&self, me: u64, them: u64, hello: &[u8]) -> Option<(Session, Vec<u8>)> {
        let p = self.prologue(them, me);
        let mut hs = Builder::new(PATTERN.parse().ok()?).psk(0, &self.key).ok()?.prologue(&p).ok()?.build_responder().ok()?;
        let mut buf = [0u8; 128];
        hs.read_message(hello, &mut buf).ok()?;
        let n = hs.write_message(&[], &mut buf).ok()?;
        Some((Session::new(hs)?, buf[..n].to_vec()))
    }
}

pub struct Session {
    noise: StatelessTransportState,
    sent: AtomicU64,
    window: Mutex<Window>,
}

impl Session {
    fn new(hs: HandshakeState) -> Option<Self> {
        Some(Self { noise: hs.into_stateless_transport_mode().ok()?, sent: AtomicU64::new(1), window: Mutex::default() })
    }

    pub fn finish(mut hs: HandshakeState, welcome: &[u8]) -> Option<Self> {
        hs.read_message(welcome, &mut [0u8; 128]).ok()?;
        Self::new(hs)
    }

    /// Appends the nonce and ciphertext of `msg` to `out`.
    pub fn seal(&self, msg: &[u8], out: &mut Vec<u8>) -> bool {
        let nonce = self.sent.fetch_add(1, Ordering::Relaxed);
        out.extend_from_slice(&nonce.to_le_bytes());
        let at = out.len();
        out.resize(at + msg.len() + 16, 0);
        self.noise.write_message(nonce, msg, &mut out[at..]).is_ok()
    }

    /// Decrypts and rejects anything forged or already seen.
    pub fn open<'a>(&self, nonce: u64, data: &[u8], out: &'a mut [u8]) -> Option<&'a [u8]> {
        if !self.window.lock().unwrap().fresh(nonce) {
            return None;
        }
        let n = self.noise.read_message(nonce, data, out).ok()?;
        self.window.lock().unwrap().mark(nonce);
        Some(&out[..n])
    }
}

const WINDOW: u64 = 2048;

struct Window {
    top: u64,
    bits: [u64; (WINDOW / 64) as usize],
}

impl Default for Window {
    fn default() -> Self {
        Self { top: 0, bits: [0; (WINDOW / 64) as usize] }
    }
}

impl Window {
    fn at(n: u64) -> (usize, u64) {
        ((n % WINDOW / 64) as usize, 1 << (n % 64))
    }
    fn fresh(&self, n: u64) -> bool {
        let (i, bit) = Self::at(n);
        n > self.top || (n + WINDOW > self.top && self.bits[i] & bit == 0)
    }
    fn mark(&mut self, n: u64) {
        if n > self.top {
            if n - self.top >= WINDOW {
                self.bits.fill(0);
            } else {
                for k in self.top + 1..n {
                    let (i, bit) = Self::at(k);
                    self.bits[i] &= !bit;
                }
            }
            self.top = n;
        }
        let (i, bit) = Self::at(n);
        self.bits[i] |= bit;
    }
}

pub fn random_u64() -> u64 {
    getrandom::u64().expect("the operating system provides randomness")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(a: &Room, b: &Room) -> Option<(Session, Session)> {
        let (hs, hello) = a.hello(1, 2)?;
        let (sb, welcome) = b.welcome(2, 1, &hello)?;
        Some((Session::finish(hs, &welcome)?, sb))
    }

    #[test]
    fn same_password_talks_and_wrong_password_does_not() {
        let room = Room::new("jam", "secret");
        let (a, b) = pair(&room, &Room::new(" Jam", "secret")).unwrap();
        let mut wire = vec![];
        assert!(a.seal(b"hi", &mut wire));
        let nonce = u64::from_le_bytes(wire[..8].try_into().unwrap());
        let mut buf = [0u8; 64];
        assert_eq!(b.open(nonce, &wire[8..], &mut buf), Some(&b"hi"[..]));
        assert_eq!(b.open(nonce, &wire[8..], &mut buf), None, "replay");
        assert!(pair(&room, &Room::new("jam", "wrong")).is_none());
    }

    #[test]
    fn replay_window_accepts_reordering_once() {
        let mut w = Window::default();
        for n in [5, 3, 4000, 3999, 1953] {
            assert!(w.fresh(n), "{n}");
            w.mark(n);
            assert!(!w.fresh(n), "{n} twice");
        }
        assert!(!w.fresh(1900), "too old");
        assert!(w.fresh(3000));
    }
}
