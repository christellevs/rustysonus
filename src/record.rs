//! Writes the mix, ourselves and every other person to separate, aligned WAV files.

use crate::{codec::RATE, mixer::*, state::Shared};
use rtrb::{Producer, RingBuffer};
use std::{
    collections::HashMap,
    fs::File,
    io::BufWriter,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub struct Recorder {
    pub folder: PathBuf,
    pub since: Instant,
    stop: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

struct Track {
    file: hound::WavWriter<BufWriter<File>>,
    at: u64,
}

fn file_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect();
    t.trim().to_string()
}

fn open_track(folder: &Path, name: &str) -> hound::Result<Track> {
    let spec = hound::WavSpec { channels: 2, sample_rate: RATE as u32, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
    let base = file_name(name);
    let path = (1..).map(|i| folder.join(if i == 1 { format!("{base}.wav") } else { format!("{base} {i}.wav") })).find(|p| !p.exists()).unwrap();
    Ok(Track { file: hound::WavWriter::create(path, spec)?, at: 0 })
}

impl Recorder {
    /// `folder` must not exist yet. The producer goes to the mixer.
    pub fn start(folder: PathBuf, shared: Arc<Shared>) -> std::io::Result<(Self, Producer<Chunk>)> {
        std::fs::create_dir_all(&folder)?;
        let (tx, mut rx) = RingBuffer::<Chunk>::new(1024);
        let (stop, failed) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (st, fl, dir) = (stop.clone(), failed.clone(), folder.clone());
        let thread = thread::spawn(move || {
            let mut tracks: HashMap<u64, Track> = HashMap::new();
            loop {
                let ending = st.load(Relaxed);
                while let Ok(c) = rx.pop() {
                    if !tracks.contains_key(&c.track) {
                        let name = match c.track {
                            TRACK_MIX => "Everyone mixed".to_string(),
                            TRACK_ME => "Me".to_string(),
                            id => shared.peers.read().unwrap().iter().find(|p| p.id == id).map_or("Guest".into(), |p| p.name.lock().unwrap().clone()),
                        };
                        match open_track(&dir, &name) {
                            Ok(t) => _ = tracks.insert(c.track, t),
                            Err(_) => {
                                fl.store(true, Relaxed);
                                continue;
                            }
                        }
                    }
                    let t = tracks.get_mut(&c.track).unwrap();
                    // Someone who joined late starts with silence, so that all files line up.
                    let gap = c.start.saturating_sub(t.at) * 2;
                    let samples = std::iter::repeat_n(0f32, gap as usize).chain(c.data[..c.frames as usize * 2].iter().copied());
                    for s in samples {
                        if t.file.write_sample((s.clamp(-1.0, 1.0) * 8_388_607.0) as i32).is_err() {
                            fl.store(true, Relaxed);
                        }
                    }
                    t.at = c.start + c.frames as u64;
                }
                if ending {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            for (_, t) in tracks {
                if t.file.finalize().is_err() {
                    fl.store(true, Relaxed);
                }
            }
        });
        Ok((Self { folder, since: Instant::now(), stop, failed, thread: Some(thread) }, tx))
    }

    pub fn failed(&self) -> bool {
        self.failed.load(Relaxed)
    }

    pub fn finish(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.finish();
    }
}
