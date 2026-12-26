//! Connects the autopilot to a room, and puts what is going on into words. Shared by the desktop and phone apps.

use crate::{audio::Controls, autopilot::*, state::*};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// Where rooms meet unless told otherwise. It introduces people and passes on sound it cannot understand.
pub const MEET: &str = "46.225.26.245";

/// Runs the autopilot apart from the window, which may be hidden and then draws nothing.
pub struct Pilot {
    pub by_hand: Arc<Mutex<ByHand>>,
    pub plan: Arc<Mutex<Plan>>,
    pub speakers: Arc<AtomicBool>,
    pub frames: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
}

impl Pilot {
    pub fn start(shared: Arc<Shared>, c: Arc<Controls>, hand: ByHand, gain: f32, buffer: u32) -> Self {
        let me = Self { by_hand: Arc::new(Mutex::new(hand)), plan: Arc::default(), speakers: Arc::default(), frames: Arc::new(buffer.into()), stop: Arc::default() };
        let mut auto = Autopilot::new(gain, buffer);
        let (by_hand, plan, speakers, frames, stop) = (me.by_hand.clone(), me.plan.clone(), me.speakers.clone(), me.frames.clone(), me.stop.clone());
        std::thread::spawn(move || {
            let (mut last, mut silent) = (Instant::now(), 0.0);
            while !stop.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(20));
                let dt = last.elapsed().as_secs_f32().min(0.2);
                last = Instant::now();
                let hand = *by_hand.lock().unwrap();
                if hand.level {
                    auto.set_gain(c.gain.get());
                }
                let beat = *shared.beat.lock().unwrap();
                let peers = shared.peers.read().unwrap().clone();
                let friends: Vec<Friend> = peers
                    .iter()
                    .filter(|p| p.connected.load(Relaxed))
                    .map(|p| Friend {
                        id: p.id,
                        level: p.level.get(),
                        volume: if p.muted.load(Relaxed) { 0.0 } else { p.volume.get() },
                        delay_ms: shared.delay_from(p),
                        concealed: p.concealed.get(),
                        their_loss: p.their_loss.get(),
                        clicks: p.id == beat.keeper,
                    })
                    .collect();
                let now = auto.step(
                    &Seen {
                        mic: c.raw_level.get(),
                        muted: c.muted.load(Relaxed),
                        speakers: speakers.load(Relaxed),
                        glitches: c.glitches.load(Relaxed),
                        frames: frames.load(Relaxed),
                        friends: &friends,
                    },
                    dt,
                );
                // A short gap is only a change of device. After that, nobody should be surprised by a click.
                if beat.keeper != shared.me || shared.input_ms.get() > 0.0 {
                    silent = 0.0;
                } else {
                    silent += dt;
                    if silent > 5.0 {
                        shared.start_beat(false);
                    }
                }
                c.bpm.set(beat.bpm);
                c.beats.store(beat.beats, Relaxed);
                c.metronome.store(beat.keeper == shared.me, Relaxed);
                if !hand.level {
                    c.gain.set(now.gain);
                }
                if !hand.noise {
                    let (at, left) = now.gate.unwrap_or((c.gate_db.get(), 0.0));
                    c.gate_db.set(at);
                    c.gate_left.set(left);
                    c.gate.store(now.gate.is_some(), Relaxed);
                }
                if !hand.quality {
                    shared.kbps.store(now.kbps, Relaxed);
                }
                for p in &peers {
                    let Some(t) = now.friends.get(&p.id) else { continue };
                    if !hand.delay {
                        p.smoothness.set(t.smoothness);
                    }
                    if !p.volume_by_hand.load(Relaxed) && !p.muted.load(Relaxed) {
                        p.volume.set(t.volume);
                    }
                }
                *plan.lock().unwrap() = now.clone();
            }
        });
        me
    }
}

impl Drop for Pilot {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// Sound buffer for a computer we know nothing about.
pub const FIRST_FRAMES: u32 = 64;
const LEAST_FRAMES: u32 = 32;
/// Rooms to wait after a buffer proved too short before trying it again.
const WAIT_ROOMS: u32 = 5;

/// The buffer for the next room, and how many more rooms to keep it. Changing it interrupts the sound,
/// so a shorter one is only tried between rooms.
pub fn next_frames(frames: u32, wait: u32, raised: bool, clean: bool) -> (u32, u32) {
    match (raised, clean, wait) {
        (true, ..) => (frames, WAIT_ROOMS),
        (_, false, _) => (frames, wait),
        (_, true, 0) => ((frames / 2).max(LEAST_FRAMES).min(frames), 0),
        (_, true, n) => (frames, n - 1),
    }
}

/// What the autopilot is doing now, in a few words each.
pub fn adjusted(pilot: &Pilot, peers: &[Arc<Peer>], hand: ByHand, gain: f32, frames: u32) -> Vec<String> {
    let plan = pilot.plan.lock().unwrap();
    let mut v = vec![];
    if !hand.delay {
        let names = |want: fn(f32) -> bool| {
            let n: Vec<String> = peers.iter().filter(|p| plan.friends.get(&p.id).is_some_and(|t| want(t.smoothness))).map(|p| p.name.lock().unwrap().clone()).collect();
            (!n.is_empty()).then(|| n.join(" and "))
        };
        v.extend(names(|s| s < 0.4).map(|n| format!("shortest delay with {n}")));
        v.extend(names(|s| s > 0.6).map(|n| format!("clean sound first with {n}")));
    }
    if !hand.level && !(0.7..=1.4).contains(&gain) {
        v.push(if gain > 1.0 { "your microphone turned up" } else { "your microphone turned down" }.into());
    }
    if !hand.noise {
        if plan.echo {
            v.push("speaker echo held back".into());
        } else if plan.noise {
            v.push("room noise turned down".into());
        }
    }
    if !hand.buffer && frames > 128 {
        v.push(if cfg!(target_os = "ios") { "more time for your busy phone" } else { "more time for your busy computer" }.into());
    }
    v
}

/// One plain sentence on how a connection is doing, and whether it is trouble.
pub fn health(p: &Peer) -> (String, bool) {
    let (loss, gone, buf) = (p.loss.get() * 100.0, p.concealed.get() * 100.0, p.buffer.get());
    if gone > 2.0 && loss > 8.0 {
        (format!("Breaking up: the network loses {loss:.0}% of packets"), true)
    } else if gone > 2.0 {
        ("Breaking up: the connection pauses".into(), true)
    } else if loss > 0.5 {
        (format!("{loss:.1}% of packets lost, {}", if gone < 0.3 { "all repaired" } else { "mostly repaired" }), false)
    } else if buf > 40.0 {
        (format!("Unsteady connection, holding {buf:.0} ms to keep it smooth"), false)
    } else if p.rtt.get() > 60.0 {
        ("Steady, but far away".into(), false)
    } else {
        ("Steady".into(), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_shrinks_in_clean_rooms_and_waits_after_trouble() {
        assert_eq!(next_frames(128, 0, false, true), (64, 0));
        assert_eq!(next_frames(32, 0, false, true), (32, 0));
        assert_eq!(next_frames(128, 0, false, false), (128, 0));
        let (mut f, mut wait) = next_frames(64, 0, true, true);
        assert_eq!(f, 64);
        for _ in 0..WAIT_ROOMS {
            (f, wait) = next_frames(f, wait, false, true);
            assert_eq!(f, 64);
        }
        assert_eq!(next_frames(f, wait, false, true), (32, 0));
    }
}
