//! Watches the hop from this computer to its own router, to tell "my WiFi" from "their WiFi".

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
};

#[derive(Default)]
pub struct LocalLink {
    times: Arc<Mutex<VecDeque<Option<f32>>>>,
    child: Option<Child>,
}

pub fn gateway() -> Option<String> {
    let (cmd, args): (&str, &[&str]) = if cfg!(target_os = "macos") { ("/sbin/route", &["-n", "get", "default"]) } else { ("ip", &["route", "show", "default"]) };
    let out = String::from_utf8(Command::new(cmd).args(args).output().ok()?.stdout).ok()?;
    let key = if cfg!(target_os = "macos") { "gateway:" } else { "via" };
    let mut words = out.split_whitespace();
    words.find(|w| *w == key)?;
    words.next().filter(|g| g.parse::<std::net::Ipv4Addr>().is_ok()).map(str::to_string)
}

impl LocalLink {
    pub fn start() -> Self {
        let mut me = Self::default();
        if cfg!(windows) {
            return me;
        }
        let Some(gw) = gateway() else { return me };
        let Ok(mut child) = Command::new("ping").args(["-n", "-i", "0.5", &gw]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return me };
        let (times, out) = (me.times.clone(), child.stdout.take().unwrap());
        me.child = Some(child);
        thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let t = line.split("time=").nth(1).and_then(|s| s.split_whitespace().next()).and_then(|s| s.parse().ok());
                if t.is_some() || line.contains("timeout") {
                    let mut q = times.lock().unwrap();
                    q.push_back(t);
                    if q.len() > 40 {
                        q.pop_front();
                    }
                }
            }
        });
        me
    }

    /// Worst recent delay to the router in ms, and share of pings lost. `None` until known.
    pub fn trouble(&self) -> Option<(f32, f32)> {
        let q = self.times.lock().unwrap();
        // A router that never answers says nothing about the WiFi.
        if q.len() < 10 || q.iter().flatten().count() * 2 < q.len() {
            return None;
        }
        let mut v: Vec<f32> = q.iter().flatten().copied().collect();
        v.sort_by(f32::total_cmp);
        // Ignore the single worst reading: routers sometimes answer pings late.
        let worst = v[v.len().saturating_sub(2)];
        Some((worst, 1.0 - v.len() as f32 / q.len() as f32))
    }
}

impl Drop for LocalLink {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
