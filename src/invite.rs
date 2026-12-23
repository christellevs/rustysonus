//! One piece of text that holds everything needed to join a room.

use std::net::{Ipv4Addr, SocketAddrV4};

pub const SCHEME: &str = "rustysonus://join/";
const VERSION: u8 = 1;
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

#[derive(Clone, Debug, PartialEq)]
pub struct Invite {
    pub name: String,
    pub secret: [u8; 10],
    /// Ways to reach the meeting server, all tried at once.
    pub addrs: Vec<SocketAddrV4>,
    /// A server by name. Empty when someone in the room is the host.
    pub server: String,
}

/// Catches links that were cut short or mistyped.
fn check(b: &[u8]) -> [u8; 3] {
    let h = b.iter().fold(0x811c_9dc5u32, |a, x| (a ^ *x as u32).wrapping_mul(0x0100_0193)).to_be_bytes();
    [h[0], h[1], h[2]]
}

impl Invite {
    pub fn new_secret() -> [u8; 10] {
        let mut s = [0; 10];
        getrandom::fill(&mut s).expect("the system has randomness");
        s
    }

    pub fn password(&self) -> String {
        self.secret.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn servers(&self) -> String {
        let mut v: Vec<String> = self.addrs.iter().map(|a| a.to_string()).collect();
        if !self.server.is_empty() {
            v.push(self.server.clone());
        }
        v.join(",")
    }

    pub fn link(&self) -> String {
        let mut b = vec![VERSION];
        b.extend(self.secret);
        b.push(self.addrs.len() as u8);
        for a in &self.addrs {
            b.extend(a.ip().octets());
            b.extend(a.port().to_be_bytes());
        }
        b.push(self.server.len() as u8);
        b.extend(self.server.bytes());
        b.extend(self.name.chars().take(40).collect::<String>().bytes());
        b.extend(check(&b));
        let mut s = SCHEME.to_string();
        for c in b.chunks(3) {
            let v = c.iter().fold(0u32, |a, x| a << 8 | *x as u32) << (8 * (3 - c.len()));
            s.extend((0..=c.len()).map(|i| ALPHABET[(v >> (18 - 6 * i)) as usize & 63] as char));
        }
        s
    }

    /// Finds an invite anywhere in `text`, so a whole chat message can be pasted.
    pub fn find(text: &str) -> Option<Self> {
        let code = &text[text.find(SCHEME)? + SCHEME.len()..];
        let (mut b, mut acc, mut bits) = (vec![], 0u32, 0);
        for c in code.bytes().map_while(|c| ALPHABET.iter().position(|a| *a == c)) {
            acc = (acc << 6 | c as u32) & 0xffff;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                b.push((acc >> bits) as u8);
            }
        }
        let sum = b.split_off(b.len().checked_sub(3)?);
        if check(&b)[..] != sum {
            return None;
        }
        let mut r = crate::wire::Reader(&b);
        if r.u8()? != VERSION {
            return None;
        }
        let secret = r.array()?;
        let n = r.u8()?.min(8);
        let addrs = (0..n)
            .map(|_| {
                let ip = Ipv4Addr::from(r.array::<4>()?);
                Some(SocketAddrV4::new(ip, u16::from_be_bytes(r.array()?)))
            })
            .collect::<Option<Vec<_>>>()?;
        let n = r.u8()? as usize;
        let server = std::str::from_utf8(r.take(n)?).ok()?.to_string();
        let name = std::str::from_utf8(r.0).ok()?.chars().filter(|c| !c.is_control()).collect();
        (!addrs.is_empty() || !server.is_empty()).then_some(Self { name, secret, addrs, server })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_being_pasted_in_a_message() {
        for name in ["", "A", "Chris's room", "Zoé 🎸 Jam"] {
            let i = Invite {
                name: name.into(),
                secret: Invite::new_secret(),
                addrs: vec!["203.0.113.9:47900".parse().unwrap(), "192.168.1.20:47900".parse().unwrap()],
                server: "meet.example.org".into(),
            };
            let link = i.link();
            assert_eq!(Invite::find(&format!("Come play!\n{link}\nSee you")), Some(i));
            assert_eq!(Invite::find(&link[..link.len() - 3]), None, "cut short");
        }
        assert_eq!(Invite::find("hello"), None);
        assert_eq!(Invite::find(SCHEME), None);
    }
}
