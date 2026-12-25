//! The window: joining a room, and being in one.

use crate::links;
use crate::ui::*;
use eframe::egui::*;
use rustysonus::{audio::*, autopilot::*, invite::Invite, local_link::LocalLink, mixer::Mixer, record::Recorder, router::*, server, session::*, state::*};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// Where rooms meet unless told otherwise. It introduces people and passes on sound it cannot understand.
const MEET: &str = "46.225.26.245";

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
struct Settings {
    name: String,
    room: String,
    server: String,
    host: bool,
    input: String,
    output: String,
    frames: u32,
    kbps: u32,
    stereo: bool,
    channel: u32,
    smoothness: f32,
    gain: f32,
    low_cut: bool,
    gate: bool,
    gate_db: f32,
    compress: f32,
    bpm: f32,
    beats: u32,
    /// Keeps the invite to my own room the same every time.
    secret: Option<[u8; 10]>,
    recent: Vec<Recent>,
    /// My own meeting server. Empty means the usual one.
    meet: String,
    /// Keep my rooms on this computer, for playing on one network without internet.
    stay_local: bool,
    by_hand: ByHand,
}

#[derive(Serialize, Deserialize, Clone)]
struct Recent {
    name: String,
    link: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            name: my_name(),
            room: String::new(),
            server: String::new(),
            host: false,
            input: String::new(),
            output: String::new(),
            frames: 128,
            kbps: 96,
            stereo: false,
            channel: 0,
            smoothness: 0.7,
            gain: 1.0,
            low_cut: true,
            gate: false,
            gate_db: -50.0,
            compress: 0.0,
            bpm: 100.0,
            beats: 4,
            secret: None,
            recent: vec![],
            meet: String::new(),
            stay_local: false,
            by_hand: ByHand::default(),
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default()
}

fn settings_path() -> PathBuf {
    let base = if cfg!(target_os = "macos") {
        home().join("Library/Application Support")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(home)
    } else {
        home().join(".config")
    };
    base.join("rustysonus/settings.json")
}

impl Settings {
    fn load() -> Self {
        std::fs::read(settings_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self) {
        let p = settings_path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(&p, serde_json::to_vec_pretty(self).unwrap());
        // Invites in here let anyone into those rooms.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
        }
    }
}

fn my_name() -> String {
    let full = cfg!(target_os = "macos").then(|| std::process::Command::new("id").arg("-F").output().ok()).flatten();
    let full = full.and_then(|o| String::from_utf8(o.stdout).ok()).and_then(|s| s.split_whitespace().next().map(str::to_string));
    full.or_else(|| std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).ok()).unwrap_or_default()
}

/// A meeting server running inside this app.
struct Host {
    stop: Arc<AtomicBool>,
    port: u16,
    opening: Opening,
}

impl Host {
    fn start() -> Result<Self, String> {
        // The usual port keeps old invites working. Any other still works with a new one.
        let bind = |p| server::Server::bind(([0, 0, 0, 0], p).into());
        let s = bind(server::DEFAULT_PORT).or_else(|_| bind(0)).map_err(|e| format!("Could not start a room: {e}"))?;
        let port = s.local_addr().map_err(|e| e.to_string())?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        std::thread::spawn(move || s.run(st));
        Ok(Self { stop, port, opening: Opening::start(debug_router(), local_ip().unwrap_or(std::net::Ipv4Addr::LOCALHOST), port) })
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// Screenshots must not change the settings of a real router.
fn debug_router() -> Option<Where> {
    let nowhere = std::net::SocketAddr::from(([127, 0, 0, 1], 9));
    (cfg!(debug_assertions) && std::env::var_os("SBR_NO_ROUTER").is_some()).then(|| Where { pmp: None, upnp: nowhere, trust: vec![] })
}

/// Runs the autopilot apart from the window, which may be hidden and then draws nothing.
struct Pilot {
    by_hand: Arc<Mutex<ByHand>>,
    plan: Arc<Mutex<Plan>>,
    speakers: Arc<AtomicBool>,
    frames: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
}

impl Pilot {
    fn start(shared: Arc<Shared>, c: Arc<Controls>, set: &Settings) -> Self {
        let me = Self { by_hand: Arc::new(Mutex::new(set.by_hand)), plan: Arc::default(), speakers: Arc::default(), frames: Arc::new(set.frames.into()), stop: Arc::default() };
        let mut auto = Autopilot::new(set.gain, set.frames);
        let (by_hand, plan, speakers, frames, stop) = (me.by_hand.clone(), me.plan.clone(), me.speakers.clone(), me.frames.clone(), me.stop.clone());
        std::thread::spawn(move || {
            let mut last = Instant::now();
            while !stop.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(20));
                let dt = last.elapsed().as_secs_f32().min(0.2);
                last = Instant::now();
                let hand = *by_hand.lock().unwrap();
                if hand.level {
                    auto.set_gain(c.gain.get());
                }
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

/// Everything that exists only while in a room. Audio is dropped first, so callbacks stop before the rest.
struct Live {
    pilot: Pilot,
    glitches_before: u32,
    since: Instant,
    audio: Result<Audio, String>,
    recorder: Option<Recorder>,
    recorded: Option<PathBuf>,
    error: Option<String>,
    handle: Handle,
    mic: Arc<Mutex<Mic>>,
    mixer: Arc<Mutex<Mixer>>,
    link: LocalLink,
    title: String,
    /// What to send to friends. Its addresses are filled in once known when hosting.
    invite: Option<Invite>,
    hosting: Option<Host>,
    copied: Option<Instant>,
    /// Since when the microphone has been open without making a sound.
    quiet_since: Option<Instant>,
    heard_me: bool,
    draft: String,
    chat_open: bool,
    chat_seen: usize,
    retry: Instant,
    talking: bool,
}

impl Live {
    /// The invite as it stands, or `None` while still finding out how friends can reach us.
    fn link(&self) -> Option<String> {
        let mut i = self.invite.clone()?;
        if let Some(h) = &self.hosting {
            let reach = h.opening.reach();
            if reach == Reach::Trying {
                return None;
            }
            i.addrs.extend(local_ip().map(|ip| std::net::SocketAddrV4::new(ip, h.port)));
            if let Reach::Open(a) = reach {
                i.addrs.push(a);
            }
        }
        (!i.servers().is_empty()).then(|| i.link())
    }

    fn copy_invite(&mut self, ctx: &Context) {
        if let Some(l) = self.link() {
            ctx.copy_text(format!("Come play music with me in RustySonus. Open the app and paste this:\n{l}"));
            self.copied = Some(Instant::now());
        }
    }

    fn just_copied(&self) -> bool {
        self.copied.is_some_and(|t| t.elapsed() < Duration::from_secs(3))
    }

    fn listen_for_me(&mut self, muted: bool, level: f32) {
        let open = self.audio.as_ref().is_ok_and(|a| matches!(&*a.input.lock().unwrap(), Input::Ready(..)));
        self.heard_me |= level > 0.0005;
        if !open || muted {
            self.quiet_since = None;
        } else {
            self.quiet_since.get_or_insert_with(Instant::now);
        }
    }
}

pub struct App {
    set: Settings,
    password: String,
    pasted: String,
    offered: Option<Invite>,
    controls: Arc<Controls>,
    live: Option<Live>,
    error: Option<String>,
    settings_open: bool,
    devices: (Vec<String>, Vec<String>),
    #[cfg(debug_assertions)]
    shot: Option<(PathBuf, Instant)>,
}

pub fn run() -> Result<(), String> {
    links::listen();
    let opts = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("our own icon"))
            .with_title("RustySonus")
            .with_inner_size(if cfg!(debug_assertions) && std::env::var_os("SBR_SMALL").is_some() { [640.0, 480.0] } else { [900.0, 680.0] })
            .with_min_inner_size([640.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "rustysonus",
        opts,
        Box::new(|cc| {
            apply(&cc.egui_ctx);
            Ok(Box::new(App::new()))
        }),
    )
    .map_err(|e| e.to_string())
}

impl App {
    fn new() -> Self {
        #[allow(unused_mut)]
        let mut a = Self {
            set: Settings::load(),
            password: String::new(),
            pasted: String::new(),
            offered: None,
            controls: Arc::default(),
            live: None,
            error: None,
            settings_open: false,
            devices: device_names(),
            #[cfg(debug_assertions)]
            shot: None,
        };
        // Lets a debug build be screenshotted in a real room without clicking.
        #[cfg(debug_assertions)]
        if let Ok(p) = std::env::var("SBR_SHOT") {
            a.settings_open = std::env::var_os("SBR_SETTINGS").is_some();
            if let Ok(name) = std::env::var("SBR_START") {
                a.set = Settings { name, input: std::env::var("SBR_INPUT").unwrap_or_default(), ..Settings::load() };
                a.start_room();
                if let Some(l) = &a.live {
                    l.handle.shared.master.set(0.0);
                }
            }
            let wait = std::env::var("SBR_WAIT").ok().and_then(|s| s.parse().ok()).unwrap_or(2);
            a.shot = Some((p.into(), Instant::now() + Duration::from_secs(wait)));
        }
        a.push_controls();
        a
    }

    fn push_controls(&self) {
        let (c, s) = (&self.controls, &self.set);
        let hand = s.by_hand;
        if hand.level || self.live.is_none() {
            c.gain.set(s.gain);
        }
        c.low_cut.store(s.low_cut, Relaxed);
        if hand.noise {
            c.gate.store(s.gate, Relaxed);
            c.gate_db.set(s.gate_db);
            c.gate_left.set(0.0);
        }
        c.compress.set(s.compress);
        c.bpm.set(s.bpm);
        c.beats.store(s.beats, Relaxed);
        c.channel.store(s.channel, Relaxed);
        if let Some(l) = &self.live {
            let h = &l.handle.shared;
            *l.pilot.by_hand.lock().unwrap() = hand;
            if hand.delay {
                h.peers.read().unwrap().iter().for_each(|p| p.smoothness.set(s.smoothness));
            }
            h.stereo.store(s.stereo, Relaxed);
            if hand.quality {
                h.kbps.store(s.kbps, Relaxed);
            }
        }
    }

    fn start_room(&mut self) {
        let secret = *self.set.secret.get_or_insert_with(Invite::new_secret);
        let who = self.set.name.trim();
        let title = if who.is_empty() { "My room".to_string() } else { format!("{who}\u{2019}s room") };
        let mut invite = Invite { name: title.clone(), secret, addrs: vec![], server: String::new() };
        if !self.set.stay_local {
            let own = self.set.meet.trim();
            invite.server = if own.is_empty() { MEET } else { own }.into();
        }
        let hosting = if self.set.stay_local {
            match Host::start() {
                Ok(h) => Some(h),
                Err(e) => return self.error = Some(e),
            }
        } else {
            None
        };
        let server = hosting.as_ref().map_or(invite.server.clone(), |h| format!("127.0.0.1:{}", h.port));
        invite.name = title.clone();
        self.enter(title, INVITED.into(), invite.password(), server, Some(invite), hosting);
    }

    fn accept(&mut self, i: Invite) {
        let title = if i.name.is_empty() { "Room".to_string() } else { i.name.clone() };
        self.enter(title.clone(), INVITED.into(), i.password(), i.servers(), Some(i.clone()), None);
        if self.live.is_some() {
            self.set.recent.retain(|r| Invite::find(&r.link).is_some_and(|o| o.secret != i.secret));
            self.set.recent.insert(0, Recent { name: title, link: i.link() });
            self.set.recent.truncate(3);
            self.set.save();
            self.pasted.clear();
            self.offered = None;
        }
    }

    fn join_by_hand(&mut self) {
        let hosting = if self.set.host {
            match Host::start() {
                Ok(h) => Some(h),
                Err(e) => return self.error = Some(e),
            }
        } else {
            None
        };
        let server = hosting.as_ref().map_or(self.set.server.clone(), |h| format!("127.0.0.1:{}", h.port));
        self.enter(self.set.room.clone(), self.set.room.clone(), self.password.clone(), server, None, hosting);
    }

    fn enter(&mut self, title: String, room: String, password: String, server: String, invite: Option<Invite>, hosting: Option<Host>) {
        self.error = None;
        self.set.save();
        match start(Config { name: self.set.name.trim().into(), room, password, server, ..Default::default() }) {
            Ok((handle, mic, mixer)) => {
                self.controls.muted.store(false, Relaxed);
                self.live = Some(Live {
                    pilot: Pilot::start(handle.shared.clone(), self.controls.clone(), &self.set),
                    glitches_before: self.controls.glitches.load(Relaxed),
                    since: Instant::now(),
                    audio: Err("Starting sound…".into()),
                    recorder: None,
                    recorded: None,
                    error: None,
                    handle,
                    mic: Arc::new(Mutex::new(mic)),
                    mixer: Arc::new(Mutex::new(mixer)),
                    link: LocalLink::start(),
                    title,
                    invite,
                    hosting,
                    copied: None,
                    quiet_since: None,
                    heard_me: false,
                    draft: String::new(),
                    chat_open: false,
                    chat_seen: 0,
                    retry: Instant::now(),
                    talking: false,
                });
                self.push_controls();
                self.open_audio();
            }
            Err(e) => self.error = Some(format!("Could not reach the room: {e}")),
        }
    }

    fn open_audio(&mut self) {
        let Some(l) = &mut self.live else { return };
        // Close the old streams first: some devices cannot be opened twice.
        l.audio = Err("Starting sound…".into());
        l.audio = open(&self.set.input, &self.set.output, self.set.frames, self.controls.clone(), l.handle.shared.clone(), l.mic.clone(), l.mixer.clone());
        l.pilot.speakers.store(l.audio.as_ref().is_ok_and(|a| a.output.speakers), Relaxed);
        l.pilot.frames.store(self.set.frames, Relaxed);
        l.retry = Instant::now() + Duration::from_secs(2);
    }

    /// Follows what the autopilot asks of parts that only this side can change.
    fn follow_pilot(&mut self) {
        let Some(l) = &self.live else { return };
        let plan = l.pilot.plan.lock().unwrap().clone();
        let hand = self.set.by_hand;
        if !hand.level {
            self.set.gain = self.controls.gain.get();
        }
        // Friends who arrive later get the same choice.
        if hand.delay {
            l.handle.shared.peers.read().unwrap().iter().for_each(|p| p.smoothness.set(self.set.smoothness));
        }
        if !hand.buffer && plan.frames > self.set.frames && l.pilot.frames.load(Relaxed) == self.set.frames {
            self.set.frames = plan.frames;
            self.open_audio();
        }
    }

    fn leave(&mut self) {
        self.stop_recording();
        if let Some(l) = &self.live
            && !self.set.by_hand.buffer
            && self.set.frames > 128
            && l.since.elapsed() > Duration::from_secs(120)
            && self.controls.glitches.load(Relaxed) == l.glitches_before
        {
            // Changing it interrupts the sound, so a shorter buffer waits for the next room.
            self.set.frames /= 2;
        }
        self.live = None;
        self.set.save();
    }

    fn stop_recording(&mut self) {
        let Some(l) = &mut self.live else { return };
        if let Some(mut r) = l.recorder.take() {
            l.mixer.lock().unwrap().add_record(None);
            r.finish();
            if r.failed() {
                l.error = Some("Part of the recording could not be written. Check free disk space.".into());
            }
            l.recorded = Some(r.folder.clone());
        }
    }

    fn start_recording(&mut self) {
        let Some(l) = &mut self.live else { return };
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let room: String = l.title.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).collect();
        let folder = home().join("Music/RustySonus").join(format!("{} {secs}", room.trim()));
        match Recorder::start(folder, l.handle.shared.clone()) {
            Ok((r, tx)) => {
                l.mixer.lock().unwrap().add_record(Some(tx));
                l.recorder = Some(r);
                l.recorded = None;
            }
            Err(e) => l.error = Some(format!("Could not start recording: {e}")),
        }
    }

    fn join_screen(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.set_max_width(400.0);
            ui.add_space((ui.available_height() - 480.0).max(16.0) / 2.0);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.heading("Play together");
                ui.label(soft("Plug in wired headphones first, to avoid echo and delay."));
                ui.add_space(8.0);
                field(ui, "Your name", &mut self.set.name, "What friends will see", false);
                ui.add_space(10.0);
                match self.offered.clone() {
                    Some(i) => self.offer(ui, i),
                    None => self.start_or_paste(ui),
                }
                if let Some(e) = &self.error {
                    ui.colored_label(HOT, e);
                }
            });
        });
    }

    fn offer(&mut self, ui: &mut Ui, i: Invite) {
        let name = if i.name.is_empty() { "a room" } else { &i.name };
        card(ui, TINT, |ui| {
            ui.label(soft("You are invited to"));
            ui.add(Label::new(RichText::new(name).size(20.0).strong()).wrap());
            ui.label(soft("They will hear your microphone as soon as you join."));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let go = main_button(ui, "Join", 120.0).clicked() || (!self.settings_open && ui.input(|i| i.key_pressed(Key::Enter)));
                if ui.button("Not now").clicked() {
                    self.offered = None;
                    self.pasted.clear();
                } else if go {
                    self.accept(i.clone());
                }
            });
        });
    }

    fn start_or_paste(&mut self, ui: &mut Ui) {
        if ui.vertical_centered_justified(|ui| main_button(ui, "Start a room", 0.0)).inner.clicked() {
            self.start_room();
        }
        ui.label(soft("You get an invite to send to friends."));
        ui.add_space(10.0);
        field(ui, "Got an invite?", &mut self.pasted, "Paste it here", false);
        if !self.pasted.trim().is_empty() {
            match Invite::find(&self.pasted) {
                Some(i) => self.offered = Some(i),
                None => _ = ui.colored_label(HOT, "That is not a complete invite. Copy the whole message and paste it again."),
            }
        }
        let recent: Vec<Invite> = self.set.recent.iter().filter_map(|r| Invite::find(&r.link)).collect();
        if !recent.is_empty() {
            ui.add_space(6.0);
            ui.label("Go back to");
            ui.horizontal_wrapped(|ui| {
                for i in recent {
                    if ui.button(if i.name.is_empty() { "Room" } else { &i.name }).clicked() {
                        self.accept(i);
                    }
                }
            });
        }
        ui.add_space(10.0);
        if ui.button("Sound settings").clicked() {
            self.devices = device_names();
            self.settings_open = true;
        }
        CollapsingHeader::new("More ways to meet").show(ui, |ui| {
            ui.checkbox(&mut self.set.stay_local, "Keep my rooms on this computer").on_hover_text("For playing on one network without internet");
            if !self.set.stay_local {
                field(ui, "Meeting server for my rooms", &mut self.set.meet, "Leave empty for the usual one", false);
            }
            ui.add_space(12.0);
            ui.label(soft("Or join by hand. Everyone needs the same room, password and server."));
            field(ui, "Room", &mut self.set.room, "", false);
            field(ui, "Password", &mut self.password, "Optional, but anyone can guess a room name", true);
            ui.checkbox(&mut self.set.host, "Host on this computer");
            if !self.set.host {
                field(ui, "Server", &mut self.set.server, "Name or address", false);
            }
            let ready = !self.set.room.trim().is_empty() && (self.set.host || !self.set.server.trim().is_empty());
            if ui.add_enabled(ready, Button::new("Join by hand")).clicked() {
                self.join_by_hand();
            }
        });
    }

    fn room_screen(&mut self, ui: &mut Ui) {
        self.shortcuts(ui.ctx());
        let mut leave = false;
        let mut record = false;
        let mut open_settings = false;
        let mut switch = false;
        let mut push = false;
        let live = self.live.as_mut().unwrap();
        live.listen_for_me(self.controls.muted.load(Relaxed), self.controls.level.get());
        let shared = live.handle.shared.clone();
        let peers = shared.peers.read().unwrap().clone();
        let unread = shared.chat.lock().unwrap().len().saturating_sub(live.chat_seen);

        Panel::top("top").frame(Frame::new().fill(Color32::WHITE).inner_margin(Margin::symmetric(24, 14))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(Label::new(RichText::new(&live.title).size(22.0).strong()).truncate());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    leave = ui.button("Leave").clicked();
                    open_settings = ui.button("Sound").clicked();
                    let label = if unread > 0 && !live.chat_open { format!("Chat ({unread})") } else { "Chat".into() };
                    if toggle(ui, live.chat_open, &label, false).clicked() {
                        live.chat_open = !live.chat_open;
                    }
                    let rec = live.recorder.as_ref().map(|r| r.since.elapsed().as_secs());
                    let label = rec.map_or("Record".into(), |s| format!("Stop recording {}:{:02}", s / 60, s % 60));
                    record = toggle(ui, rec.is_some(), &label, true).clicked();
                    if !peers.is_empty() && live.invite.is_some() {
                        let ready = live.link().is_some();
                        let text = if live.just_copied() { "Invite copied" } else { "Invite" };
                        if ui.add_enabled(ready, Button::new(text)).on_hover_text("Copy an invite to this room").clicked() {
                            live.copy_invite(ui.ctx());
                        }
                    }
                });
            });
        });

        Panel::bottom("bottom").frame(Frame::new().fill(TINT).inner_margin(Margin::symmetric(24, 14))).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let auto = self.set.by_hand == ByHand::default() && peers.iter().all(|p| !p.volume_by_hand.load(Relaxed));
                if toggle(ui, auto, "Automatic", false)
                    .on_hover_text("Keeps adjusting sound and delay to everyone in the room. Moving a control yourself turns it off for that control.")
                    .clicked()
                {
                    self.set.by_hand = if auto { ByHand::ALL } else { ByHand::default() };
                    peers.iter().for_each(|p| p.volume_by_hand.store(auto, Relaxed));
                    push = true;
                }
                ui.add_space(8.0);
                ui.label("Less delay");
                if !self.set.by_hand.delay && !peers.is_empty() {
                    self.set.smoothness = peers.iter().map(|p| p.smoothness.get()).sum::<f32>() / peers.len() as f32;
                }
                let s = ui
                    .add(Slider::new(&mut self.set.smoothness, 0.0..=1.0).show_value(false))
                    .on_hover_text("How much delay to accept to avoid dropouts when a connection is unsteady");
                ui.label("Fewer dropouts");
                if s.changed() {
                    self.set.by_hand.delay = true;
                    push = true;
                }
                ui.add_space(16.0);
                let met = self.controls.metronome.load(Relaxed);
                if toggle(ui, met, "Metronome", false).on_hover_text("Everyone hears it, in time with your playing").clicked() {
                    self.controls.metronome.store(!met, Relaxed);
                }
                if ui.add(DragValue::new(&mut self.set.bpm).range(30.0..=300.0).max_decimals(0).suffix(" bpm")).changed() {
                    self.controls.bpm.set(self.set.bpm);
                }
                if ui.add(DragValue::new(&mut self.set.beats).range(1..=12).suffix(" beats")).changed() {
                    self.controls.beats.store(self.set.beats, Relaxed);
                }
            });
        });

        if live.chat_open {
            Panel::right("chat").exact_size(260.0).resizable(false).frame(Frame::new().fill(Color32::WHITE).inner_margin(Margin::symmetric(16, 8))).show(ui, |ui| {
                Panel::bottom("compose").frame(Frame::new()).show_separator_line(false).show(ui, |ui| {
                    let r = ui.add(TextEdit::singleline(&mut live.draft).hint_text("Message everyone").desired_width(f32::INFINITY).margin(vec2(10.0, 8.0)));
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !live.draft.trim().is_empty() {
                        live.handle.chat(live.draft.trim());
                        live.draft.clear();
                        r.request_focus();
                    }
                });
                ScrollArea::vertical().stick_to_bottom(true).auto_shrink(false).show(ui, |ui| {
                    let chat = shared.chat.lock().unwrap();
                    live.chat_seen = chat.len();
                    for m in chat.iter() {
                        ui.label(soft(if m.mine { "You" } else { &m.from }));
                        ui.add(Label::new(&m.text).wrap());
                        ui.add_space(6.0);
                    }
                });
            });
        }

        CentralPanel::default().frame(Frame::new().fill(Color32::WHITE).inner_margin(Margin::symmetric(24, 4))).show(ui, |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if let Some(i) = &self.offered {
                    card(ui, TINT, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("You are invited to {}.", if i.name.is_empty() { "another room" } else { &i.name }));
                            switch = ui.button("Leave this room and join").clicked();
                        })
                    });
                }
                if peers.is_empty() {
                    alone(ui, live, &mut self.set.secret);
                    ui.add_space(14.0);
                }
                let notes = notices(live, &shared);
                if !notes.is_empty() {
                    card(ui, PEACH, |ui| {
                        for n in notes {
                            let mic = n == MIC_QUIET;
                            ui.add(Label::new(n).wrap());
                            if mic
                                && let Some((opener, page)) = MIC_PERMISSION
                                && ui.button("Allow the microphone").on_hover_text("Opens your computer\u{2019}s microphone settings").clicked()
                            {
                                let _ = std::process::Command::new(opener).arg(page).spawn();
                            }
                        }
                    });
                }
                let done = adjusted(&live.pilot, &peers, self.set.by_hand, self.set.gain, self.set.frames);
                if !done.is_empty() && !peers.is_empty() {
                    ui.label(soft(format!("Adjusted for you: {}.", done.join(", "))));
                    ui.add_space(4.0);
                }
                if let Some(p) = &live.recorded {
                    let p = p.clone();
                    card(ui, TINT, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("Recording saved in {}", p.display()));
                            if ui.button("Show").clicked() {
                                let opener = if cfg!(target_os = "macos") {
                                    "open"
                                } else if cfg!(windows) {
                                    "explorer"
                                } else {
                                    "xdg-open"
                                };
                                let _ = std::process::Command::new(opener).arg(&p).spawn();
                            }
                        })
                    });
                }
                card(ui, TINT, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("You").size(17.0).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let muted = self.controls.muted.load(Relaxed);
                            if toggle(ui, muted, if muted { "Muted" } else { "Mute" }, true).on_hover_text("M. Hold T to talk while muted.").clicked() {
                                self.controls.muted.store(!muted, Relaxed);
                            }
                            let mon = self.controls.monitor.get() > 0.0;
                            if toggle(ui, mon, "Hear myself", false).clicked() {
                                self.controls.monitor.set(if mon { 0.0 } else { 1.0 });
                            }
                            if ui.add(Slider::new(&mut self.set.gain, 0.0..=4.0).show_value(false)).on_hover_text("Microphone level").changed() {
                                self.set.by_hand.level = true;
                                push = true;
                            }
                            ui.label(soft("Level"));
                        });
                    });
                    meter(ui, self.controls.level.get(), ui.available_width());
                });
                ui.add_space(4.0);
                for p in &peers {
                    strip(ui, p, &shared, live.hosting.is_some());
                }
            });
        });

        if push {
            self.push_controls();
        }
        if switch {
            self.leave();
            if let Some(i) = self.offered.take() {
                self.accept(i);
            }
        } else if leave {
            self.leave();
        } else if record {
            if self.live.as_ref().unwrap().recorder.is_some() { self.stop_recording() } else { self.start_recording() }
        } else if open_settings {
            self.devices = device_names();
            self.settings_open = true;
        }
    }

    fn shortcuts(&mut self, ctx: &Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let live = self.live.as_mut().unwrap();
        let (m, t) = ctx.input(|i| (i.key_pressed(Key::M), i.key_down(Key::T)));
        let muted = &self.controls.muted;
        if m {
            muted.fetch_xor(true, Relaxed);
        }
        if t && !live.talking && muted.load(Relaxed) {
            live.talking = true;
            muted.store(false, Relaxed);
        } else if !t && live.talking {
            live.talking = false;
            muted.store(true, Relaxed);
        }
    }

    fn settings_window(&mut self, ctx: &Context) {
        let mut reopen = false;
        let mut close = false;
        let r = Modal::new(Id::unique("sound")).frame(Frame::window(&ctx.global_style()).inner_margin(24)).show(ctx, |ui| {
            ui.set_width(430.0);
            ui.label(RichText::new("Sound").size(22.0).strong());
            let s = &mut self.set;
            if let Some(l) = &self.live {
                let c = &self.controls;
                if !s.by_hand.noise {
                    (s.gate, s.gate_db) = (c.gate.load(Relaxed), c.gate_db.get());
                }
                if !s.by_hand.quality {
                    s.kbps = l.handle.shared.kbps.load(Relaxed);
                }
            }
            let mut choose = |ui: &mut Ui, label: &str, value: &mut String, all: &[String]| {
                ui.label(label);
                let shown = if value.is_empty() { "Automatic".to_string() } else { value.clone() };
                ComboBox::from_id_salt(label).width(400.0).selected_text(shown).show_ui(ui, |ui| {
                    reopen |= ui.selectable_value(value, String::new(), "Automatic").changed();
                    for n in all {
                        reopen |= ui.selectable_value(value, n.clone(), n).changed();
                    }
                });
            };
            let inputs: Vec<String> = self.devices.0.iter().cloned().chain([NO_INPUT.to_string()]).collect();
            choose(ui, "Microphone or instrument", &mut s.input, &inputs);
            choose(ui, "Headphones", &mut s.output, &self.devices.1);
            ui.add_space(6.0);
            Grid::new("options").num_columns(2).spacing([24.0, 10.0]).show(ui, |ui| {
                ui.label("Sound card buffer");
                ComboBox::from_id_salt("frames").selected_text(format!("{} samples, {:.1} ms", s.frames, s.frames as f32 / 48.0)).show_ui(ui, |ui| {
                    for f in [32, 64, 128, 256, 512] {
                        if ui.selectable_value(&mut s.frames, f, format!("{f} samples")).changed() {
                            s.by_hand.buffer = true;
                            reopen = true;
                        }
                    }
                });
                ui.end_row();
                ui.label("Input channel");
                ui.horizontal(|ui| {
                    let mut n = s.channel + 1;
                    if ui.add(DragValue::new(&mut n).range(1..=64)).changed() {
                        s.channel = n - 1;
                    }
                    ui.checkbox(&mut s.stereo, "Stereo, with the next one");
                });
                ui.end_row();
                ui.label("Quality");
                ComboBox::from_id_salt("kbps").selected_text(format!("{} kbps", s.kbps)).show_ui(ui, |ui| {
                    for k in [64, 96, 128, 192, 256] {
                        s.by_hand.quality |= ui.selectable_value(&mut s.kbps, k, format!("{k} kbps")).changed();
                    }
                });
                ui.end_row();
                ui.label("Rumble filter");
                ui.checkbox(&mut s.low_cut, "Cut below 70 Hz");
                ui.end_row();
                ui.label("Noise gate");
                ui.horizontal(|ui| {
                    s.by_hand.noise |= ui.checkbox(&mut s.gate, "").changed();
                    s.by_hand.noise |= ui.add_enabled(s.gate, Slider::new(&mut s.gate_db, -70.0..=-20.0).suffix(" dB").max_decimals(0)).changed();
                });
                ui.end_row();
                ui.label("Compressor");
                ui.add(Slider::new(&mut s.compress, 0.0..=1.0).show_value(false));
                ui.end_row();
            });
            ui.add_space(8.0);
            close = ui.button("Done").clicked();
        });
        self.push_controls();
        if reopen && self.live.is_some() {
            self.open_audio();
        }
        if close || r.should_close() {
            self.settings_open = false;
            self.set.save();
        }
    }
}

/// Where the computer keeps its microphone permission.
const MIC_PERMISSION: Option<(&str, &str)> = if cfg!(target_os = "macos") {
    Some(("open", "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"))
} else if cfg!(windows) {
    Some(("explorer", "ms-settings:privacy-microphone"))
} else {
    None
};

/// A refused microphone delivers silence, not an error.
const MIC_QUIET: &str =
    "No sound from your microphone yet. Say something. If the bar below stays empty, pick another one under Sound, or check that RustySonus may use the microphone.";

/// What the autopilot is doing now, in a few words each.
fn adjusted(pilot: &Pilot, peers: &[Arc<Peer>], hand: ByHand, gain: f32, frames: u32) -> Vec<String> {
    let plan = pilot.plan.lock().unwrap();
    let mut v = vec![];
    if !hand.delay {
        let names = |want: fn(f32) -> bool| {
            let n: Vec<String> = peers.iter().filter(|p| plan.friends.get(&p.id).is_some_and(|t| want(t.smoothness))).map(|p| p.name.lock().unwrap().clone()).collect();
            (!n.is_empty()).then(|| n.join(" and "))
        };
        v.extend(names(|s| s < 0.68).map(|n| format!("shortest delay with {n}")));
        v.extend(names(|s| s > 0.85).map(|n| format!("clean sound first with {n}")));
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
        v.push("more time for your busy computer".into());
    }
    v
}

fn notices(l: &Live, shared: &Shared) -> Vec<String> {
    let mut v = vec![];
    match &l.audio {
        Err(e) => v.push(e.clone()),
        Ok(a) => {
            let input = a.input.lock().unwrap();
            let mic = match &*input {
                Input::Opening => {
                    v.push("Waiting for the microphone. If your computer asks for permission, allow it.".into());
                    None
                }
                Input::Off(why) => {
                    v.push(why.clone());
                    None
                }
                Input::Ready(d, _) => Some(d),
            };
            for d in mic.into_iter().chain([&a.output]).filter(|d| d.bluetooth) {
                v.push(format!("{} is Bluetooth, which usually adds well over 100 ms. Fine for talking. To play in time, use wired headphones.", d.name));
            }
        }
    }
    if !l.heard_me && l.quiet_since.is_some_and(|t| t.elapsed() > Duration::from_secs(8)) {
        v.push(MIC_QUIET.into());
    }
    if let Ok(a) = &l.audio
        && a.output.name.contains("Speaker")
    {
        v.push("Sound is coming out of your speakers, so friends may hear themselves. Plug in headphones.".into());
    }
    if !shared.server_ok.load(Relaxed) {
        v.push(
            if shared.peers.read().unwrap().is_empty() {
                if l.hosting.is_none() { "Cannot reach the meeting server, still trying. Check your internet connection." } else { "Starting the room\u{2026}" }
            } else {
                "Lost the meeting server. You stay connected, but nobody new can join."
            }
            .into(),
        );
    }
    if let Some((worst, lost)) = l.link.trouble()
        && (worst > 25.0 || lost > 0.03)
    {
        let lost = if lost > 0.0 { format!(" and loses {:.0}% of packets", lost * 100.0) } else { String::new() };
        v.push(format!("Your own connection is unsteady: reaching your router takes up to {worst:.0} ms{lost}. If you are on WiFi, use a cable or move closer to the router."));
    }
    let (now, want) = (shared.kbps_now.load(Relaxed), shared.kbps.load(Relaxed));
    if now < want {
        v.push(format!("Sending at {now} kbps for now, because someone is losing many of your packets."));
    }
    v.extend(l.error.clone());
    v
}

/// Shown until the first friend arrives.
fn alone(ui: &mut Ui, live: &mut Live, secret: &mut Option<[u8; 10]>) {
    ui.add_space(14.0);
    ui.vertical_centered(|ui| {
        if live.invite.is_none() {
            ui.label(RichText::new("Nobody else is here yet").size(19.0));
            ui.label(soft("Others need the same server, room name and password."));
            if let (Some(h), Some(ip)) = (&live.hosting, local_ip()) {
                ui.label(soft(format!("You are hosting. On your network the server is {ip}:{}", h.port)));
            }
            return;
        }
        let mine = *secret == live.invite.as_ref().map(|i| i.secret);
        ui.label(RichText::new(if mine { "Send your friends an invite" } else { "Nobody else is here yet" }).size(19.0));
        let (ready, note) = match live.hosting.as_ref().map(|h| h.opening.reach()) {
            None if !live.handle.shared.server_ok.load(Relaxed) => (false, "Connecting to the meeting server\u{2026}".to_string()),
            None => (true, "Friends can join from any network.".into()),
            Some(Reach::Trying) => (false, "Asking your router to let friends in\u{2026}".into()),
            Some(Reach::Open(_)) => (true, "Your router let us open a door, so this should work for friends anywhere. Keep this open: the room lives on your computer.".into()),
            Some(Reach::Closed(why)) => (true, format!("This works for people on your own network. Friends elsewhere may not get in: {why}.")),
        };
        ui.add_space(4.0);
        ui.add_enabled_ui(ready, |ui| {
            if main_button(ui, if live.just_copied() { "Invite copied" } else { "Copy invite" }, 200.0).clicked() {
                live.copy_invite(ui.ctx());
            }
        });
        ui.add_space(4.0);
        ui.label(soft(note));
        if mine {
            ui.label(soft("The same invite works next time too."));
            if ui.add(Button::new(soft("Cancel old invites"))).on_hover_text("Takes effect the next time you start a room").clicked() {
                *secret = None;
                live.error = Some("Done. Leave and start a new room to get a fresh invite.".into());
            }
        }
    });
}

/// One plain sentence on how a connection is doing, and whether it is trouble.
fn health(p: &Peer) -> (String, bool) {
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

fn strip(ui: &mut Ui, p: &Peer, shared: &Shared, hosting: bool) {
    Frame::new().stroke(Stroke::new(1.0, LINE)).corner_radius(12).inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let on = p.connected.load(Relaxed);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if on {
                    let d = shared.delay_from(p);
                    let r = ui.label(RichText::new(format!("{d:.0} ms")).size(21.0).strong().color(if d > 60.0 { HOT } else { INK }));
                    r.on_hover_text(format!(
                        "Estimated, their microphone to your ears\n\nTheir sound card {:.0} ms\nCodec 5 ms\nNetwork {:.0} ms\nBuffer {:.0} ms\nYour sound card {:.0} ms",
                        p.their_input_ms.get(),
                        p.rtt.get() / 2.0,
                        p.buffer.get(),
                        shared.output_ms.get()
                    ));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Label::new(RichText::new(p.name.lock().unwrap().as_str()).size(17.0).strong()).truncate());
                });
            });
        });
        if !on {
            return;
        }
        let (text, bad) = health(p);
        ui.label(if bad {
            RichText::new(text).size(13.5).color(HOT)
        } else {
            soft(if p.relayed.load(Relaxed) && !hosting { format!("{text}. Going through the server") } else { text })
        });
        meter(ui, p.level.get(), ui.available_width());
        let row = ui.available_width();
        ui.horizontal_wrapped(|ui| {
            for (label, flag, alert) in [("Mute", &p.muted, true), ("Solo", &p.solo, false)] {
                let v = flag.load(Relaxed);
                if toggle(ui, v, label, alert).clicked() {
                    flag.store(!v, Relaxed);
                }
            }
            ui.add_space(8.0);
            // The row must fit the smallest window, or it widens the whole card.
            ui.spacing_mut().slider_width = ((row - 320.0) / 2.0).clamp(60.0, 150.0);
            for (label, value, range) in [("Volume", &p.volume, 0.0..=2.0), ("Left / right", &p.pan, -1.0..=1.0)] {
                ui.label(soft(label));
                let mut v = value.get();
                let r = ui.add(Slider::new(&mut v, range).show_value(false).trailing_fill(label == "Volume"));
                if r.changed() {
                    value.set(v);
                    if label == "Volume" {
                        p.volume_by_hand.store(true, Relaxed);
                    }
                }
                if r.double_clicked() {
                    value.set(if label == "Volume" { 1.0 } else { 0.0 });
                }
            }
        });
    });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(i) = links::take().and_then(|s| Invite::find(&s)) {
            self.offered = Some(i);
        }
        if self.live.is_some() {
            let l = self.live.as_ref().unwrap();
            let broken = self.controls.broken.load(Relaxed) || l.audio.is_err();
            if broken && Instant::now() > l.retry {
                self.open_audio();
            }
            self.follow_pilot();
            self.room_screen(ui);
            ctx.request_repaint_after(Duration::from_millis(50));
        } else {
            ctx.request_repaint_after(Duration::from_millis(500));
            CentralPanel::default().show(ui, |ui| ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.join_screen(ui)));
        }
        if self.settings_open {
            self.settings_window(&ctx);
        }
        #[cfg(debug_assertions)]
        self.take_shot(&ctx);
    }

    fn on_exit(&mut self) {
        self.leave();
    }
}

#[cfg(debug_assertions)]
impl App {
    fn take_shot(&mut self, ctx: &Context) {
        ctx.request_repaint_after(Duration::from_millis(50));
        if self.shot.as_ref().is_some_and(|s| Instant::now() > s.1) {
            let path = self.shot.take().unwrap().0;
            if let Some(l) = self.live.as_ref().and_then(Live::link) {
                println!("{l}");
            }
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(ScreenshotCallback::new(move |img| {
                let [w, h] = img.resolution();
                let mut b = format!("P6 {w} {h} 255\n").into_bytes();
                b.extend(img.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]));
                std::fs::write(path, b).unwrap();
                std::process::exit(0);
            })));
        }
    }
}
