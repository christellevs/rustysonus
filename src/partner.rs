//! A pretend musician for trying a room alone.

use crate::{codec::RATE, invite::Invite, session::*, state::*};
use std::{
    sync::atomic::Ordering::Relaxed,
    thread,
    time::{Duration, Instant},
};

/// `Err(None)` means the arguments made no sense.
pub fn run(a: &[String]) -> Result<(), Option<String>> {
    let plain: Vec<&String> = a.iter().take_while(|s| !s.starts_with("--")).collect();
    let invite = plain.first().and_then(|s| Invite::find(s));
    let (server, room, password) = match (&invite, &plain[..]) {
        (Some(i), _) => (i.servers(), INVITED.to_string(), i.password()),
        (None, [server, room, rest @ ..]) => (server.to_string(), room.to_string(), rest.first().map(|s| s.to_string()).unwrap_or_default()),
        _ => return Err(None),
    };
    let bad = a.iter().any(|s| s == "--bad-wifi");
    let secs = a.iter().position(|s| s == "--for").and_then(|i| a.get(i + 1)).and_then(|s| s.parse().ok()).unwrap_or(u64::MAX);
    let impair = bad.then_some(Impair { loss: 0.08, burst: 4, freeze_every_ms: 1200.0, freeze_ms: 60.0 });
    let named = a.iter().position(|s| s == "--name").and_then(|i| a.get(i + 1)).map(String::as_str);
    let name = named.unwrap_or(if bad { "Test partner on bad WiFi" } else { "Test partner" });
    let cfg = Config { name: name.into(), room, password, server, impair, ..Default::default() };
    let (h, mut mic, mut mix) = start(cfg).map_err(|e| Some(e.to_string()))?;
    let (start, mut n, mut out) = (Instant::now(), 0usize, [0f32; 256]);
    let notes = [0, 3, 7, 10, 12, 10, 7, 3];
    while start.elapsed().as_secs() < secs {
        let mut b = [0f32; 256];
        for f in b.chunks_exact_mut(2) {
            let step = RATE / 4;
            let (k, t) = (n / step, (n % step) as f32 / RATE as f32);
            let hz = 220.0 * 2f32.powf(notes[k % notes.len()] as f32 / 12.0);
            let v = (std::f32::consts::TAU * hz * t).sin() * (-t * 9.0).exp() * (t * 400.0).min(1.0) * 0.25;
            f.fill(v);
            n += 1;
        }
        mic.push(&b);
        mix.render(&mut out, &[], 0.0, now_ms());
        if n % (RATE * 2) < 128 {
            for p in h.shared.peers.read().unwrap().iter().filter(|p| p.connected.load(Relaxed)) {
                println!(
                    "{}: buffer {:.0} ms, loss {:.1}%, concealed {:.1}%, round trip {:.1} ms{}",
                    p.name.lock().unwrap(),
                    p.buffer.get(),
                    p.loss.get() * 100.0,
                    p.concealed.get() * 100.0,
                    p.rtt.get(),
                    if p.relayed.load(Relaxed) { ", relayed" } else { "" }
                );
            }
        }
        thread::sleep((start + Duration::from_secs_f64(n as f64 / RATE as f64)).saturating_duration_since(Instant::now()));
    }
    Ok(())
}
