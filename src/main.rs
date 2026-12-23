#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod links;
mod ui;

use rustysonus::{audio, invite::Invite, partner, router, server, session::*};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

const HELP: &str = "rustysonus [INVITE]             open the app
rustysonus server [port]        run a meeting server (UDP, default 47900)
rustysonus audio [--no-mic]     test the sound devices for three seconds
rustysonus router               check whether your router lets friends in by itself
rustysonus partner INVITE [--bad-wifi] [--name NAME] [--for SECONDS]
rustysonus partner SERVER ROOM [PASSWORD] [--bad-wifi] [--name NAME] [--for SECONDS]
                                  join as a test partner that plays a melody";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        None => app::run(),
        Some(s) if Invite::find(s).is_some() => {
            links::put(s.into());
            app::run()
        }
        Some("router") => router::check().map(|(how, ip)| println!("Yes, with {how}. Your internet address is {ip}.")).map_err(|e| format!("No: {e}.")),
        Some("server") => server::serve(args.get(1)),
        Some("audio") => test_audio(if args.iter().any(|a| a == "--no-mic") { audio::NO_INPUT } else { "" }),
        Some("partner") => partner::run(&args[1..]).map_err(|e| e.unwrap_or_else(|| HELP.into())),
        _ => {
            println!("{HELP}");
            Ok(())
        }
    };
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn test_audio(input: &str) -> Result<(), String> {
    let (i, o) = audio::device_names();
    println!("inputs:  {i:?}\noutputs: {o:?}");
    let (h, mic, mix) = start(Config { server: "127.0.0.1".into(), ..Default::default() }).map_err(|e| e.to_string())?;
    let c = Arc::new(audio::Controls::default());
    let a = audio::open(input, "", 128, c.clone(), h.shared.clone(), Arc::new(Mutex::new(mic)), Arc::new(Mutex::new(mix)))?;
    let mut peak = 0f32;
    for _ in 0..30 {
        thread::sleep(Duration::from_millis(100));
        peak = peak.max(c.level.get());
    }
    println!(
        "input:   {}",
        match &*a.input.lock().unwrap() {
            audio::Input::Opening => "waiting for microphone permission",
            audio::Input::Ready(d, _) => &d.name,
            audio::Input::Off(why) => why,
        }
    );
    println!("output:  {}", a.output.name);
    println!("delay:   {:.1} ms in, {:.1} ms out", h.shared.input_ms.get(), h.shared.output_ms.get());
    println!("loudest: {:.4}{}", peak, if peak == 0.0 { "  (silence: check microphone permission)" } else { "" });
    Ok(())
}
