//! Chooses the settings people would otherwise have to find for themselves, and keeps adjusting them.
//!
//! Works only from what is measured, many times a second. Anything set by hand is left alone.

use crate::dsp::{db, from_db};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

/// Loudest peaks aim here, which leaves room for a sudden shout.
const MIC_TARGET: f32 = -12.0;
pub const MAX_GAIN: f32 = 4.0;
/// Below the first delay, playing in time is easy; above the second, it is hopeless.
const TIGHT_MS: f32 = 30.0;
const FAR_MS: f32 = 60.0;
pub const MAX_FRAMES: u32 = 512;

/// What a person has taken into their own hands.
#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Debug)]
#[serde(default)]
pub struct ByHand {
    pub delay: bool,
    pub level: bool,
    pub noise: bool,
    pub quality: bool,
    pub buffer: bool,
}

impl ByHand {
    pub const ALL: Self = Self { delay: true, level: true, noise: true, quality: true, buffer: true };
}

/// One person in the room, as measured now.
pub struct Friend {
    pub id: u64,
    /// Peak level, 0 to 1, before their volume is applied.
    pub level: f32,
    pub volume: f32,
    /// Their microphone to our ears, in ms.
    pub delay_ms: f32,
    /// Share of their sound that had to be concealed, 0 to 1.
    pub concealed: f32,
    /// Share of our packets they lose, 0 to 1.
    pub their_loss: f32,
    /// Their sound carries the metronome, so its level says little about them.
    pub clicks: bool,
}

pub struct Seen<'a> {
    /// Peak level before the gate and gain, 0 to 1.
    pub mic: f32,
    pub muted: bool,
    pub speakers: bool,
    /// Sound card dropouts since the program started.
    pub glitches: u32,
    pub frames: u32,
    pub friends: &'a [Friend],
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tuned {
    pub smoothness: f32,
    pub volume: f32,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Plan {
    pub gain: f32,
    /// Level under which the microphone closes, and how much is left through.
    pub gate: Option<(f32, f32)>,
    pub kbps: u32,
    pub frames: u32,
    pub friends: HashMap<u64, Tuned>,
    pub echo: bool,
    pub noise: bool,
}

/// Follows how loud something is while it sounds, and how loud the room is while it does not.
struct Ear {
    floor: f32,
    /// Quietest level in each of the last slices, so that a room that becomes noisier is noticed.
    slices: VecDeque<f32>,
    slice_age: f32,
    loud: Option<f32>,
    heard_s: f32,
}

impl Ear {
    const SLICE_S: f32 = 3.0;
    const SLICES: usize = 10;

    fn new() -> Self {
        Self { floor: -90.0, slices: [f32::MAX].into(), slice_age: 0.0, loud: None, heard_s: 0.0 }
    }

    /// Returns whether someone is making sound now.
    fn hear(&mut self, level: f32, dt: f32) -> bool {
        self.slice_age += dt;
        if self.slice_age > Self::SLICE_S {
            self.slice_age = 0.0;
            self.slices.push_front(f32::MAX);
            self.slices.truncate(Self::SLICES);
        }
        self.slices[0] = self.slices[0].min(level);
        self.floor = self.slices.iter().copied().fold(f32::MAX, f32::min);
        let active = level > self.floor + 12.0 && level > -60.0;
        if active {
            self.heard_s += dt;
            let was = self.loud.unwrap_or(level);
            self.loud = Some(was + (level - was) * (dt / if level > was { 0.1 } else { 8.0 }).min(1.0));
        }
        active
    }
}

/// Moves a volume towards a target without following the playing: small differences are left alone.
struct Leveler {
    ear: Ear,
    moving: bool,
}

impl Leveler {
    fn new() -> Self {
        Self { ear: Ear::new(), moving: false }
    }

    fn step(&mut self, level: f32, gain: f32, target: f32, range: (f32, f32), dt: f32) -> f32 {
        let active = self.ear.hear(level, dt);
        let Some(loud) = self.ear.loud else { return gain };
        let now = db(gain);
        let off = (target - loud).clamp(range.0, range.1) - now;
        self.moving = off.abs() > if self.moving { 0.5 } else { 4.0 };
        // Never lift the noise of a room into something people hear. Someone who plays without a pause
        // also has a high floor, so this only stops a rise and never lowers.
        let noisy = off > 0.0 && self.ear.floor + now > -42.0;
        if !active || !self.moving || noisy {
            return gain;
        }
        let too_loud = loud + now > -3.0;
        let speed = if self.ear.heard_s < 8.0 || too_loud { 8.0 } else { 1.0 };
        from_db(now + off.clamp(-speed * dt, speed * dt))
    }
}

struct Tuning {
    volume: Leveler,
    smoothness: f32,
    /// Extra caution earned by recent dropouts.
    nudge: f32,
}

pub struct Autopilot {
    mic: Leveler,
    friends: HashMap<u64, Tuning>,
    /// How much of what the speakers play comes back through the microphone, in dB.
    echo: VecDeque<f32>,
    far: VecDeque<f32>,
    glitched: VecDeque<f32>,
    last_glitches: Option<u32>,
    clock: f32,
    frames_since: f32,
    frames: u32,
    calm_s: f32,
    plan: Plan,
}

impl Autopilot {
    pub fn new(gain: f32, frames: u32) -> Self {
        Self {
            mic: Leveler::new(),
            friends: HashMap::new(),
            echo: VecDeque::new(),
            far: VecDeque::new(),
            glitched: VecDeque::new(),
            last_glitches: None,
            clock: 0.0,
            frames_since: 0.0,
            frames,
            calm_s: 0.0,
            plan: Plan { gain: gain.clamp(0.05, MAX_GAIN), kbps: 96, frames, ..Default::default() },
        }
    }

    /// Takes over from a value set by hand.
    pub fn set_gain(&mut self, gain: f32) {
        self.plan.gain = gain.clamp(0.05, MAX_GAIN);
    }

    pub fn step(&mut self, s: &Seen, dt: f32) -> &Plan {
        self.clock += dt;
        let mic = db(s.mic);
        if !s.muted {
            // What comes back from the speakers says nothing about this person or their room.
            if self.gate(s, mic) {
                self.plan.gain = self.mic.step(mic, self.plan.gain, MIC_TARGET, (-20.0, db(MAX_GAIN)), dt);
            }
        }
        self.people(s, dt);
        self.quality(s, dt);
        self.card(s);
        &self.plan
    }

    /// Returns whether the microphone hears the person rather than the speakers.
    fn gate(&mut self, s: &Seen, mic: f32) -> bool {
        const WINDOW: usize = 500;
        let now = s.friends.iter().map(|f| f.level * f.volume).fold(0f32, f32::max);
        // The speakers sound a little later than this measurement, and the room rings on.
        self.far.push_front(db(now));
        self.far.truncate(15);
        let far = self.far.iter().copied().fold(f32::MIN, f32::max);
        if !s.speakers {
            self.echo.clear();
        } else if far > -40.0 {
            self.echo.push_front(mic - far);
            self.echo.truncate(WINDOW);
        }
        let floor = self.mic.ear.floor;
        // While friends play and this person is silent, the microphone hears only the speakers. That is the low end.
        let back = (self.echo.len() >= 100).then(|| {
            let mut v: Vec<f32> = self.echo.iter().copied().collect();
            let at = v.len() / 4;
            *v.select_nth_unstable_by(at, f32::total_cmp).1
        });
        let echo = back.map(|b| b.min(0.0) + far + 8.0).filter(|t| far > -40.0 && *t > floor + 8.0);
        self.plan.echo = back.is_some_and(|b| b > -45.0);
        self.plan.noise = (-62.0..-35.0).contains(&floor);
        // Noise is only turned down, not cut, so that quiet notes survive a wrong guess.
        let noise = self.plan.noise.then_some(((floor + 8.0).min(-40.0), 0.25));
        self.plan.gate = echo.map(|t| (t.min(-6.0), 0.0)).or(noise);
        !s.speakers || far <= -40.0 || echo.is_some_and(|t| mic > t)
    }

    fn people(&mut self, s: &Seen, dt: f32) {
        self.friends.retain(|id, _| s.friends.iter().any(|f| f.id == *id));
        self.plan.friends.clear();
        for f in s.friends {
            let far = ((f.delay_ms - TIGHT_MS) / (FAR_MS - TIGHT_MS)).clamp(0.0, 1.0);
            let t = self.friends.entry(f.id).or_insert_with(|| Tuning { volume: Leveler::new(), smoothness: 0.5, nudge: 0.0 });
            if f.concealed > 0.015 {
                t.nudge = (t.nudge + 0.05 * dt).min(0.3);
            } else if f.concealed < 0.005 {
                t.nudge = (t.nudge - 0.01 * dt).max(0.0);
            }
            // Little delay comes first. With far friends timing is lost anyway, so clean sound counts for more.
            let want = (0.35 + 0.3 * far + t.nudge).min(1.0);
            t.smoothness += (want - t.smoothness).clamp(-0.1 * dt, 0.1 * dt);
            let volume = if f.clicks { f.volume } else { t.volume.step(db(f.level), f.volume.max(0.05), MIC_TARGET, (-6.0, 6.0), dt) };
            self.plan.friends.insert(f.id, Tuned { smoothness: t.smoothness, volume });
        }
    }

    fn quality(&mut self, s: &Seen, dt: f32) {
        let worst = s.friends.iter().map(|f| f.their_loss).fold(0f32, f32::max);
        self.calm_s = if worst > 0.02 { 0.0 } else { self.calm_s + dt };
        // Everyone gets their own copy, so each friend costs upload.
        let most = match s.friends.len() {
            0..=3 => 128,
            4..=6 => 96,
            _ => 64,
        };
        if self.plan.kbps > most || worst > 0.05 {
            self.plan.kbps = most.min(96);
        } else if self.calm_s > 20.0 && !s.friends.is_empty() {
            self.plan.kbps = most;
        }
    }

    fn card(&mut self, s: &Seen) {
        if s.frames != self.frames {
            self.frames = s.frames;
            self.plan.frames = s.frames;
            self.frames_since = self.clock;
            self.glitched.clear();
        }
        let new = s.glitches.wrapping_sub(self.last_glitches.replace(s.glitches).unwrap_or(s.glitches));
        // Opening a device always stutters.
        if self.clock - self.frames_since < 3.0 {
            return;
        }
        (0..new.min(8)).for_each(|_| self.glitched.push_back(self.clock));
        while self.glitched.front().is_some_and(|t| self.clock - t > 10.0) {
            self.glitched.pop_front();
        }
        if self.glitched.len() >= 4 && self.plan.frames < MAX_FRAMES {
            self.plan.frames = (s.frames * 2).min(MAX_FRAMES);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 0.02;

    fn friend(delay_ms: f32) -> Friend {
        Friend { id: 1, level: 0.0, volume: 1.0, delay_ms, concealed: 0.0, their_loss: 0.0, clicks: false }
    }

    fn seen(mic_db: f32, friends: &[Friend]) -> Seen<'_> {
        Seen { mic: from_db(mic_db), muted: false, speakers: false, glitches: 0, frames: 128, friends }
    }

    /// Phrases of two seconds with one second of quiet between them.
    fn phrases(a: &mut Autopilot, secs: f32, loud: f32, quiet: f32) -> Vec<f32> {
        (0..(secs / DT) as usize).map(|i| a.step(&seen(if i as f32 * DT % 3.0 < 2.0 { loud + (i % 7) as f32 - 6.0 } else { quiet }, &[]), DT).gain).collect()
    }

    #[test]
    fn a_quiet_microphone_is_raised_and_a_loud_one_lowered() {
        let mut a = Autopilot::new(1.0, 128);
        let g = db(*phrases(&mut a, 15.0, -22.0, -80.0).last().unwrap());
        assert!((6.0..=12.1).contains(&g), "{g}");
        let mut a = Autopilot::new(4.0, 128);
        let g = db(*phrases(&mut a, 15.0, -2.0, -80.0).last().unwrap());
        assert!((-12.0..-6.0).contains(&g), "{g}");
    }

    #[test]
    fn playing_softly_for_a_moment_does_not_change_the_level() {
        let mut a = Autopilot::new(1.0, 128);
        phrases(&mut a, 40.0, -14.0, -80.0);
        let g = phrases(&mut a, 6.0, -24.0, -80.0);
        let moved = db(*g.last().unwrap()) - db(g[0]);
        assert!(moved.abs() < 3.0, "{moved}");
    }

    #[test]
    fn playing_without_a_pause_does_not_change_the_volume() {
        let mut a = Autopilot::new(1.0, 128);
        let mut volume = 1.0;
        for i in 0..6000 {
            // Plucked notes, four a second, each fading by 20 dB.
            let f = [Friend { level: from_db(-12.0 - 20.0 * (i as f32 * DT * 4.0).fract()), volume, ..friend(12.0) }];
            volume = a.step(&seen(-80.0, &f), DT).friends[&1].volume;
        }
        assert!((0.7..1.4).contains(&volume), "{volume}");
    }

    #[test]
    fn carrying_the_metronome_does_not_lower_a_friend() {
        let mut a = Autopilot::new(1.0, 128);
        let mut volume = 1.5;
        for i in 0..1500 {
            let f = [Friend { level: from_db(if i % 25 < 3 { -3.0 } else { -70.0 }), volume, clicks: true, ..friend(12.0) }];
            volume = a.step(&seen(-80.0, &f), DT).friends[&1].volume;
        }
        assert_eq!(volume, 1.5);
    }

    #[test]
    fn noise_alone_is_never_raised_but_turned_down() {
        let mut a = Autopilot::new(1.0, 128);
        for i in 0..3000 {
            a.step(&seen(-50.0 + (i % 3) as f32, &[]), DT);
        }
        assert_eq!(a.plan.gain, 1.0);
        let (at, left) = a.plan.gate.unwrap();
        assert!(at > -48.0 && at <= -40.0 && left > 0.0, "{at}");
    }

    #[test]
    fn a_quiet_room_needs_no_gate() {
        let mut a = Autopilot::new(1.0, 128);
        phrases(&mut a, 30.0, -14.0, -75.0);
        assert_eq!(a.plan.gate, None);
    }

    #[test]
    fn speakers_do_not_come_back_but_a_voice_gets_through() {
        let mut a = Autopilot::new(1.0, 128);
        let speak = |a: &mut Autopilot, mic: f32, speakers: bool| {
            let f = [Friend { level: from_db(-12.0), ..friend(20.0) }];
            a.step(&Seen { speakers, ..seen(mic, &f) }, DT);
            a.plan.gate
        };
        (0..50).for_each(|_| _ = a.step(&seen(-75.0, &[]), DT));
        (0..500).for_each(|_| _ = speak(&mut a, -36.0, true));
        let (at, left) = speak(&mut a, -36.0, true).unwrap();
        assert!(at > -33.0 && at < -20.0 && left == 0.0, "{at}");
        assert_eq!(a.plan.gain, 1.0, "echo must not count as this person's level");
        // With headphones the same sound can only be the person playing.
        let mut a = Autopilot::new(1.0, 128);
        (0..50).for_each(|_| _ = a.step(&seen(-75.0, &[]), DT));
        (0..500).for_each(|_| _ = speak(&mut a, -36.0, false));
        assert_eq!(a.plan.gate, None);
    }

    #[test]
    fn near_friends_get_less_delay_than_far_ones() {
        let mut a = Autopilot::new(1.0, 128);
        let f = [friend(12.0), Friend { id: 2, ..friend(90.0) }];
        (0..1000).for_each(|_| _ = a.step(&seen(-80.0, &f), DT));
        let s = |id| a.plan.friends[&id].smoothness;
        assert!(s(1) < 0.4 && s(2) > 0.6, "{} {}", s(1), s(2));
    }

    #[test]
    fn dropouts_buy_caution_that_is_given_back() {
        let mut a = Autopilot::new(1.0, 128);
        let run = |a: &mut Autopilot, concealed: f32, secs: f32| {
            let f = [Friend { concealed, ..friend(12.0) }];
            (0..(secs / DT) as usize).for_each(|_| _ = a.step(&seen(-80.0, &f), DT));
            a.plan.friends[&1].smoothness
        };
        let before = run(&mut a, 0.0, 10.0);
        let during = run(&mut a, 0.04, 10.0);
        let after = run(&mut a, 0.0, 60.0);
        assert!(during > before + 0.2 && after < before + 0.05, "{before} {during} {after}");
    }

    #[test]
    fn a_quiet_friend_is_raised_only_so_far() {
        let mut a = Autopilot::new(1.0, 128);
        let mut volume = 1.0;
        for i in 0..1500 {
            let level = from_db(if i % 150 < 100 { -30.0 } else { -80.0 });
            let f = [Friend { level, volume, ..friend(12.0) }];
            volume = a.step(&seen(-80.0, &f), DT).friends[&1].volume;
        }
        assert!((1.8..2.01).contains(&volume), "{volume}");
    }

    #[test]
    fn a_stuttering_sound_card_gets_a_bigger_buffer() {
        let mut a = Autopilot::new(1.0, 128);
        let mut frames = 128;
        for i in 0..5000u32 {
            // Stutters until the buffer is long enough.
            let glitches = if frames < 512 { i / 50 } else { 0 };
            frames = a.step(&Seen { glitches, frames, ..seen(-80.0, &[]) }, DT).frames;
        }
        assert_eq!(frames, 512);
        let mut a = Autopilot::new(1.0, 128);
        (0..3000).for_each(|i| _ = a.step(&Seen { glitches: i / 1000, ..seen(-80.0, &[]) }, DT));
        assert_eq!(a.plan.frames, 128, "a rare dropout is not worth more delay");
    }

    #[test]
    fn quality_follows_the_number_of_friends_and_their_loss() {
        let mut a = Autopilot::new(1.0, 128);
        let mut run = |n: u64, their_loss: f32| {
            let f: Vec<Friend> = (0..n).map(|id| Friend { id, their_loss, ..friend(12.0) }).collect();
            (0..1100).for_each(|_| _ = a.step(&seen(-80.0, &f), DT));
            a.plan.kbps
        };
        assert_eq!([run(1, 0.0), run(1, 0.08), run(5, 0.0), run(8, 0.0), run(2, 0.0)], [128, 96, 96, 64, 128]);
    }
}
