//! Lets a person hear their own microphone and headphones before joining anyone.
//!
//! Records first and plays back after the microphone is closed, so it cannot howl, even on speakers.

use crate::{audio::*, codec::RATE, dsp::Metronome, mixer::Mixer, session::Mic, state::Shared};
use rtrb::{Consumer, RingBuffer};
use std::{
    sync::{Arc, Mutex, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};

/// Beyond this many ms, the headphones cost more than the whole rest of the way.
pub const LATE: f32 = 40.0;
const TAKE_S: usize = 4;
/// Quieter than this all along means the microphone delivers nothing.
const SILENCE: f32 = 0.0005;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Opening,
    Recording,
    Playing,
    Done,
}

pub struct SoundCheck {
    audio: Option<Audio>,
    controls: Arc<Controls>,
    shared: Arc<Shared>,
    mixer: Arc<Mutex<Mixer>>,
    take: Consumer<f32>,
    pub step: Step,
    since: Instant,
    plays: Duration,
    pub heard: bool,
    pub output: String,
    pub speakers: bool,
    /// How late the headphones play, in ms, as they report it themselves.
    pub late_ms: f32,
}

/// What to play back, and whether the microphone picked anything up. A silent one gets clicks instead,
/// so that the headphones are still tested.
fn playback(mut take: Vec<f32>) -> (Vec<f32>, bool) {
    let peak = take.iter().fold(0f32, |m, v| m.max(v.abs()));
    if peak > SILENCE {
        // In a room the level is raised by itself, so a quiet microphone should not sound worse here.
        let gain = (0.5 / peak).clamp(1.0, crate::autopilot::MAX_GAIN);
        take.iter_mut().for_each(|v| *v *= gain);
        return (take, true);
    }
    let mut m = Metronome::default();
    ((0..RATE * 2).flat_map(|_| [m.next(120.0, 4); 2]).collect(), false)
}

impl SoundCheck {
    pub fn start(input: &str, output: &str, frames: u32, channel: u32) -> Result<Self, String> {
        let controls = Arc::new(Controls::default());
        controls.channel.store(channel, Relaxed);
        let shared = Arc::new(Shared::new(0));
        let (mic, take) = Mic::tape(RATE * TAKE_S * 2);
        let mixer = Arc::new(Mutex::new(Mixer::alone(shared.clone())));
        let audio = open(input, output, frames, controls.clone(), shared.clone(), Arc::new(Mutex::new(mic)), mixer.clone())?;
        let (name, speakers) = (audio.output.name.clone(), audio.output.speakers);
        Ok(Self {
            audio: Some(audio),
            controls,
            shared,
            mixer,
            take,
            step: Step::Opening,
            since: Instant::now(),
            plays: Duration::ZERO,
            heard: false,
            output: name,
            speakers,
            late_ms: 0.0,
        })
    }

    fn go(&mut self, to: Step) {
        self.step = to;
        self.since = Instant::now();
    }

    /// Moves on when it is time. Call a few times a second.
    pub fn advance(&mut self) {
        let Some(audio) = &self.audio else { return };
        let waited = self.since.elapsed();
        match self.step {
            Step::Opening => {
                let (ready, off) = match &*audio.input.lock().unwrap() {
                    // The person may take as long as they like to answer the permission question.
                    Input::Opening => (false, false),
                    Input::Ready(..) => (true, false),
                    Input::Off(_) => (false, true),
                };
                if off || (ready && waited > Duration::from_secs(60)) {
                    self.play();
                } else if ready {
                    self.go(Step::Recording);
                }
            }
            Step::Recording => {
                if self.take.slots() >= RATE * TAKE_S * 2 || waited > Duration::from_secs(TAKE_S as u64 + 3) {
                    self.play();
                }
            }
            Step::Playing => {
                self.late_ms = self.shared.output_ms.get();
                if waited > self.plays {
                    self.audio = None;
                    self.go(Step::Done);
                }
            }
            Step::Done => {}
        }
    }

    fn play(&mut self) {
        if let Some(a) = &self.audio {
            // Closes the microphone, or it would record its own playback.
            *a.input.lock().unwrap() = Input::Off(String::new());
        }
        let mut take = vec![];
        while let Ok(v) = self.take.pop() {
            take.push(v);
        }
        let (sound, heard) = playback(take);
        let (mut tx, rx) = RingBuffer::new(sound.len().max(1));
        self.plays = Duration::from_secs_f64(sound.len() as f64 / 2.0 / RATE as f64) + Duration::from_millis(400);
        sound.into_iter().for_each(|v| _ = tx.push(v));
        self.mixer.lock().unwrap().play = Some(rx);
        self.heard = heard;
        self.go(Step::Playing);
    }

    pub fn level(&self) -> f32 {
        match self.step {
            Step::Recording => self.controls.level.get(),
            Step::Playing => self.shared.out_level.get(),
            _ => 0.0,
        }
    }

    /// Said when the headphones alone make it impossible to play in time.
    pub fn too_late(&self) -> Option<String> {
        (self.step == Step::Done && self.late_ms > LATE)
            .then(|| format!("But {} plays everything {:.0} ms late, too much to play in time together. Use wired headphones.", self.output, self.late_ms))
    }

    /// What to tell the person now.
    pub fn say(&self) -> &'static str {
        match (self.step, self.heard) {
            (Step::Opening, _) => "Opening your microphone. If you are asked for permission, allow it.",
            (Step::Recording, _) => "Say something or play a little\u{2026}",
            (Step::Playing, true) => "Now listen: this is how you sound.",
            (Step::Playing, false) => "Your microphone was silent. Can you hear these clicks?",
            (Step::Done, true) => "Heard yourself clearly? You are ready to play.",
            (Step::Done, false) => "Nothing came from your microphone. Check that it is plugged in and that RustySonus may use it.",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tape_stops_when_full_and_mixer_plays_it_back() {
        let (mut mic, mut take) = Mic::tape(1000);
        (0..10).for_each(|_| mic.push(&[0.25; 256]));
        assert_eq!(take.slots(), 768, "whole blocks only, and nothing after it is full");
        let (sound, heard) = playback(std::iter::from_fn(|| take.pop().ok()).collect());
        assert!(heard && sound.len() == 768 && sound.iter().all(|v| (*v - 0.5).abs() < 1e-6), "a quiet take is raised");

        let mut mixer = Mixer::alone(Arc::new(Shared::new(0)));
        let (mut tx, rx) = RingBuffer::new(768);
        sound.into_iter().for_each(|v| tx.push(v).unwrap());
        mixer.play = Some(rx);
        let mut out = [0f32; 1024];
        mixer.render(&mut out, &[], 0.0, 0.0);
        assert!(out[..768].iter().all(|v| (*v - 0.5).abs() < 1e-6) && out[768..].iter().all(|v| *v == 0.0));
    }

    #[test]
    fn a_silent_microphone_gets_clicks() {
        for take in [vec![], vec![0.0001; 5000]] {
            let (sound, heard) = playback(take);
            assert!(!heard && sound.iter().fold(0f32, |m, v| m.max(v.abs())) > 0.2);
        }
    }
}
