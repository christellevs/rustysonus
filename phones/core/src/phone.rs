use rustysonus::{audio, audio::Controls, autopilot::ByHand, check::*, invite::Invite, mixer::Mixer, pilot::*, session::*, state::*};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};

#[derive(Deserialize, Debug)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Ask {
    Name {
        text: String,
    },
    Start {
        mic: bool,
    },
    /// Reads an invite out of any text and offers it, without joining yet.
    Look {
        text: String,
    },
    Dismiss,
    Join {
        mic: bool,
    },
    Back {
        index: usize,
        mic: bool,
    },
    Leave,
    /// Records the person for a moment and plays it back, before joining anyone.
    Check {
        mic: bool,
    },
    CheckOver,
    Mute {
        on: bool,
    },
    /// The person allowed or refused the microphone while in a room.
    Mic {
        on: bool,
    },
    Friend {
        id: String,
        volume: Option<f32>,
        muted: Option<bool>,
    },
    Say {
        text: String,
    },
    /// The metronome everyone in the room shares.
    Beat {
        on: Option<bool>,
        bpm: Option<f32>,
        beats: Option<u32>,
    },
    Automatic,
    /// Where sound goes now, which only the phone itself can tell.
    Route {
        speakers: bool,
        bluetooth: bool,
        changed: bool,
    },
}

#[derive(Serialize, Default)]
pub struct View {
    pub name: String,
    pub error: Option<String>,
    /// Name of the room in an invite that waits for an answer.
    pub offered: Option<String>,
    pub recent: Vec<String>,
    pub check: Option<CheckView>,
    pub room: Option<RoomView>,
}

#[derive(Serialize)]
pub struct CheckView {
    pub say: String,
    pub level: f32,
    pub done: bool,
    /// Finished without hearing anything from the microphone.
    pub silent: bool,
    pub speakers: bool,
}

#[derive(Serialize, Default)]
pub struct RoomView {
    pub title: String,
    pub invite: String,
    pub connected: bool,
    pub muted: bool,
    pub listening: bool,
    pub level: f32,
    pub automatic: bool,
    pub adjusted: Vec<String>,
    pub notes: Vec<String>,
    pub beat: BeatView,
    pub friends: Vec<FriendView>,
    pub chat: Vec<ChatView>,
}

#[derive(Serialize, Default)]
pub struct BeatView {
    pub on: bool,
    /// Someone in the room has a microphone to carry the click.
    pub ready: bool,
    pub bpm: u32,
    pub beats: u32,
}

#[derive(Serialize)]
pub struct FriendView {
    /// Text, because not every JSON reader keeps 64 bits.
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub delay_ms: f32,
    pub health: String,
    pub trouble: bool,
    pub level: f32,
    pub volume: f32,
    pub muted: bool,
}

#[derive(Serialize)]
pub struct ChatView {
    pub from: String,
    pub text: String,
    pub mine: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    name: String,
    /// Keeps the invite to my own room the same every time.
    secret: Option<[u8; 10]>,
    recent: Vec<String>,
    gain: f32,
    frames: u32,
    /// Rooms to go before a shorter buffer is tried again.
    frames_wait: u32,
}

impl Default for Saved {
    fn default() -> Self {
        Self { name: String::new(), secret: None, recent: vec![], gain: 1.0, frames: FIRST_FRAMES, frames_wait: 0 }
    }
}

/// Sound is dropped first, so its callbacks stop before the rest.
struct Live {
    audio: Result<audio::Audio, String>,
    pilot: Pilot,
    handle: Handle,
    mic: Arc<Mutex<Mic>>,
    mixer: Arc<Mutex<Mixer>>,
    invite: Invite,
    allowed: bool,
    retry: Instant,
    since: Instant,
    glitches_before: u32,
    /// The buffer grew during this stay.
    raised: bool,
}

pub struct Phone {
    file: PathBuf,
    saved: Saved,
    controls: Arc<Controls>,
    offered: Option<Invite>,
    check: Option<SoundCheck>,
    live: Option<Live>,
    error: Option<String>,
    speakers: bool,
    bluetooth: bool,
    server: String,
}

impl Phone {
    pub fn new(folder: PathBuf) -> Self {
        let file = folder.join("settings.json");
        let saved = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { file, saved, controls: Arc::default(), offered: None, check: None, live: None, error: None, speakers: true, bluetooth: false, server: MEET.into() }
    }

    fn save(&self) {
        if let Some(d) = self.file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(&self.file, serde_json::to_vec(&self.saved).expect("plain data"));
    }

    pub fn ask(&mut self, a: Ask) {
        match a {
            Ask::Name { text } => {
                self.saved.name = text.trim().chars().take(40).collect();
                self.save();
            }
            Ask::Start { mic } => self.start_room(mic),
            Ask::Look { text } => {
                self.offered = Invite::find(&text);
                self.error = self.offered.is_none().then(|| "That is not a complete invite. Copy the whole message and paste it again.".into());
            }
            Ask::Dismiss => (self.offered, self.error) = (None, None),
            Ask::Join { mic } => {
                if let Some(i) = self.offered.take() {
                    self.accept(i, mic);
                }
            }
            Ask::Back { index, mic } => {
                if let Some(i) = self.saved.recent.get(index).and_then(|l| Invite::find(l)) {
                    self.accept(i, mic);
                }
            }
            Ask::Leave => self.leave(),
            Ask::Check { mic } if self.live.is_none() => {
                // Phones do not open the same device twice.
                self.check = None;
                self.error = None;
                match SoundCheck::start(if mic { "" } else { audio::NO_INPUT }, "", self.saved.frames, 0) {
                    Ok(c) => self.check = Some(c),
                    Err(e) => self.error = Some(e),
                }
            }
            Ask::Check { .. } => {}
            Ask::CheckOver => self.check = None,
            Ask::Mute { on } => self.controls.muted.store(on, Relaxed),
            Ask::Mic { on } => {
                if let Some(l) = &mut self.live
                    && l.allowed != on
                {
                    l.allowed = on;
                    self.open_audio();
                }
            }
            Ask::Friend { id, volume, muted } => {
                let Some(p) = self.friend(&id) else { return };
                if let Some(v) = volume.filter(|v| v.is_finite()) {
                    p.volume.set(v.clamp(0.0, 2.0));
                    p.volume_by_hand.store(true, Relaxed);
                }
                if let Some(m) = muted {
                    p.muted.store(m, Relaxed);
                }
            }
            Ask::Say { text } => {
                if let Some(l) = &self.live
                    && !text.trim().is_empty()
                {
                    l.handle.chat(text.trim());
                }
            }
            Ask::Beat { on, bpm, beats } => {
                let Some(l) = &self.live else { return };
                let shared = &l.handle.shared;
                if bpm.is_some() || beats.is_some() {
                    let now = *shared.beat.lock().unwrap();
                    shared.tune_beat(bpm.filter(|b| b.is_finite()).unwrap_or(now.bpm), beats.unwrap_or(now.beats));
                }
                if let Some(on) = on {
                    shared.start_beat(on);
                }
            }
            Ask::Automatic => {
                if let Some(l) = &self.live {
                    l.handle.shared.peers.read().unwrap().iter().for_each(|p| p.volume_by_hand.store(false, Relaxed));
                }
            }
            Ask::Route { speakers, bluetooth, changed } => {
                (self.speakers, self.bluetooth) = (speakers, bluetooth);
                if let Some(l) = &self.live {
                    l.pilot.speakers.store(speakers, Relaxed);
                }
                if changed {
                    self.check = None;
                    self.open_audio();
                }
            }
        }
    }

    fn friend(&self, id: &str) -> Option<Arc<Peer>> {
        let id: u64 = id.parse().ok()?;
        self.live.as_ref()?.handle.shared.peers.read().unwrap().iter().find(|p| p.id == id).cloned()
    }

    fn start_room(&mut self, mic: bool) {
        let secret = *self.saved.secret.get_or_insert_with(Invite::new_secret);
        let who = &self.saved.name;
        let name = if who.is_empty() { "My room".to_string() } else { format!("{who}\u{2019}s room") };
        self.enter(Invite { name, secret, addrs: vec![], server: self.server.clone() }, mic);
    }

    fn accept(&mut self, i: Invite, mic: bool) {
        if self.enter(i.clone(), mic) {
            self.saved.recent.retain(|l| Invite::find(l).is_some_and(|o| o.secret != i.secret));
            self.saved.recent.insert(0, i.link());
            self.saved.recent.truncate(3);
            self.save();
        }
    }

    fn enter(&mut self, invite: Invite, allowed: bool) -> bool {
        self.leave();
        self.error = None;
        let config = Config { name: self.saved.name.clone(), room: INVITED.into(), password: invite.password(), server: invite.servers(), ..Default::default() };
        let (handle, mic, mixer) = match start(config) {
            Ok(r) => r,
            Err(e) => {
                self.error = Some(format!("Could not reach the room: {e}"));
                return false;
            }
        };
        self.controls.muted.store(false, Relaxed);
        self.controls.gain.set(self.saved.gain);
        let pilot = Pilot::start(handle.shared.clone(), self.controls.clone(), ByHand::default(), self.saved.gain, self.saved.frames);
        pilot.speakers.store(self.speakers, Relaxed);
        self.live = Some(Live {
            audio: Err("Starting sound\u{2026}".into()),
            pilot,
            handle,
            mic: Arc::new(Mutex::new(mic)),
            mixer: Arc::new(Mutex::new(mixer)),
            invite,
            allowed,
            retry: Instant::now(),
            since: Instant::now(),
            glitches_before: self.controls.glitches.load(Relaxed),
            raised: false,
        });
        self.save();
        self.open_audio();
        true
    }

    fn open_audio(&mut self) {
        let Some(l) = &mut self.live else { return };
        // Phones do not open the same device twice.
        l.audio = Err("Starting sound\u{2026}".into());
        let input = if l.allowed { "" } else { audio::NO_INPUT };
        l.audio = audio::open(input, "", self.saved.frames, self.controls.clone(), l.handle.shared.clone(), l.mic.clone(), l.mixer.clone());
        l.pilot.frames.store(self.saved.frames, Relaxed);
        l.retry = Instant::now() + Duration::from_secs(2);
    }

    /// Keeps the room healthy. Runs a few times a second, also while the screen is off.
    pub fn tick(&mut self) {
        if let Some(c) = &mut self.check {
            c.advance();
        }
        let Some(l) = &self.live else { return };
        let wanted = l.pilot.plan.lock().unwrap().frames;
        // Android picks its own buffer size.
        if cfg!(not(target_os = "android")) && wanted > self.saved.frames && l.pilot.frames.load(Relaxed) == self.saved.frames {
            self.saved.frames = wanted;
            self.live.as_mut().unwrap().raised = true;
            self.open_audio();
        } else if (self.controls.broken.load(Relaxed) || l.audio.is_err()) && Instant::now() > l.retry {
            self.open_audio();
        }
    }

    fn leave(&mut self) {
        self.check = None;
        let Some(l) = self.live.take() else { return };
        self.saved.gain = self.controls.gain.get();
        let clean = l.since.elapsed() > Duration::from_secs(120) && self.controls.glitches.load(Relaxed) - l.glitches_before < 3;
        (self.saved.frames, self.saved.frames_wait) = next_frames(self.saved.frames, self.saved.frames_wait, l.raised, clean);
        self.save();
    }

    pub fn view(&self) -> View {
        let name_of = |i: &Invite| if i.name.is_empty() { "Room".to_string() } else { i.name.clone() };
        View {
            name: self.saved.name.clone(),
            error: self.error.clone(),
            offered: self.offered.as_ref().map(name_of),
            recent: self.saved.recent.iter().filter_map(|l| Invite::find(l)).map(|i| name_of(&i)).collect(),
            check: self.check.as_ref().map(|c| CheckView {
                say: match c.step == Step::Done && self.bluetooth {
                    true => format!("{} Bluetooth plays everything late, so use wired headphones to play in time together.", c.say()),
                    false => c.say().into(),
                },
                level: c.level(),
                done: c.step == Step::Done,
                silent: c.step == Step::Done && !c.heard,
                speakers: self.speakers && !self.bluetooth,
            }),
            room: self.live.as_ref().map(|l| self.room(l, name_of(&l.invite))),
        }
    }

    fn room(&self, l: &Live, title: String) -> RoomView {
        let (shared, c) = (&l.handle.shared, &self.controls);
        let peers = shared.peers.read().unwrap().clone();
        let beat = *shared.beat.lock().unwrap();
        let on = shared.beat_on();
        RoomView {
            title,
            invite: l.invite.link(),
            connected: shared.server_ok.load(Relaxed),
            muted: c.muted.load(Relaxed),
            listening: !l.allowed,
            level: c.level.get(),
            automatic: peers.iter().all(|p| !p.volume_by_hand.load(Relaxed)),
            adjusted: if peers.is_empty() { vec![] } else { adjusted(&l.pilot, &peers, ByHand::default(), c.gain.get(), self.saved.frames) },
            notes: self.notes(l, !peers.is_empty()),
            beat: BeatView { on, ready: on || shared.next_keeper().is_some(), bpm: beat.bpm.round() as u32, beats: beat.beats },
            friends: peers
                .iter()
                .map(|p| {
                    let (health, trouble) = health(p);
                    FriendView {
                        id: p.id.to_string(),
                        name: p.name.lock().unwrap().clone(),
                        connected: p.connected.load(Relaxed),
                        delay_ms: shared.delay_from(p),
                        health,
                        trouble,
                        level: p.level.get(),
                        volume: p.volume.get(),
                        muted: p.muted.load(Relaxed),
                    }
                })
                .collect(),
            chat: shared.chat.lock().unwrap().iter().map(|m| ChatView { from: m.from.clone(), text: m.text.clone(), mine: m.mine }).collect(),
        }
    }

    fn notes(&self, l: &Live, company: bool) -> Vec<String> {
        let mut v = vec![];
        match &l.audio {
            Err(e) => v.push(e.clone()),
            Ok(a) => {
                if let audio::Input::Off(why) = &*a.input.lock().unwrap()
                    && l.allowed
                {
                    v.push(why.clone());
                }
            }
        }
        if self.bluetooth {
            v.push("Bluetooth usually adds well over 100 ms. Fine for talking. To play in time, use wired headphones.".into());
        } else if self.speakers && l.allowed {
            v.push("Plug in headphones, or friends may hear themselves.".into());
        }
        if !l.handle.shared.server_ok.load(Relaxed) && l.since.elapsed() > Duration::from_secs(3) {
            v.push(
                if company {
                    "Lost the meeting server. You stay connected, but nobody new can join."
                } else {
                    "Cannot reach the meeting server, still trying. Check your internet connection."
                }
                .into(),
            );
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustysonus::server::Server;
    use std::sync::atomic::AtomicBool;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rustysonus-phone-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn until(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !ok() {
            assert!(Instant::now() < end, "never happened: {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn ask(p: &mut Phone, json: &str) {
        p.ask(serde_json::from_str(json).unwrap());
    }

    #[test]
    fn two_phones_meet_chat_and_part() {
        let s = Server::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let at = s.local_addr().unwrap().to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        std::thread::spawn(move || s.run(st));

        let (mut a, mut b) = (Phone::new(folder("a")), Phone::new(folder("b")));
        a.server = at;
        ask(&mut a, r#"{"do":"name","text":" Sam "}"#);
        ask(&mut b, r#"{"do":"name","text":"Alex"}"#);
        ask(&mut a, r#"{"do":"start","mic":false}"#);
        let room = a.view().room.unwrap();
        assert_eq!(room.title, "Sam\u{2019}s room");

        ask(&mut b, &serde_json::json!({"do": "look", "text": format!("Come play!\n{}", room.invite)}).to_string());
        assert_eq!(b.view().offered.as_deref(), Some("Sam\u{2019}s room"));
        ask(&mut b, r#"{"do":"join","mic":false}"#);
        let sees = |p: &Phone, who: &str| p.view().room.is_some_and(|r| r.friends.iter().any(|f| f.connected && f.name == who));
        until("both see each other", || sees(&a, "Alex") && sees(&b, "Sam"));

        ask(&mut a, r#"{"do":"say","text":"hello"}"#);
        until("chat arrives", || b.view().room.unwrap().chat.iter().any(|m| m.text == "hello" && m.from == "Sam" && !m.mine));

        ask(&mut b, r#"{"do":"beat","bpm":132,"beats":3}"#);
        until("tempo reaches Sam", || a.view().room.is_some_and(|r| (r.beat.bpm, r.beat.beats) == (132, 3)));

        let id = b.view().room.unwrap().friends[0].id.clone();
        ask(&mut b, &serde_json::json!({"do": "friend", "id": id, "volume": 0.5}).to_string());
        std::thread::sleep(Duration::from_millis(200));
        let r = b.view().room.unwrap();
        assert_eq!((r.friends[0].volume, r.automatic), (0.5, false), "a volume set by hand stays");
        ask(&mut b, r#"{"do":"automatic"}"#);
        assert!(b.view().room.unwrap().automatic);

        ask(&mut b, r#"{"do":"leave"}"#);
        assert!(b.view().room.is_none());
        assert_eq!(b.view().recent, ["Sam\u{2019}s room"]);
        until("Sam sees Alex leave", || !sees(&a, "Alex"));
        stop.store(true, Relaxed);
    }

    #[test]
    fn remembers_name_and_invite() {
        let d = folder("again");
        let mut p = Phone::new(d.clone());
        p.server = "127.0.0.1:9".into();
        ask(&mut p, r#"{"do":"name","text":"Sam"}"#);
        ask(&mut p, r#"{"do":"start","mic":false}"#);
        let before = p.view().room.unwrap().invite;
        drop(p);
        let mut p = Phone::new(d);
        p.server = "127.0.0.1:9".into();
        assert_eq!(p.view().name, "Sam");
        ask(&mut p, r#"{"do":"start","mic":false}"#);
        assert_eq!(p.view().room.unwrap().invite, before);
    }

    #[test]
    fn refuses_half_an_invite() {
        let mut p = Phone::new(folder("half"));
        ask(&mut p, r#"{"do":"look","text":"rustysonus://join/AAAA"}"#);
        assert!(p.view().offered.is_none() && p.view().error.is_some());
        ask(&mut p, r#"{"do":"dismiss"}"#);
        assert!(p.view().error.is_none());
    }
}
