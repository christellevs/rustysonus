//! Receives invite links clicked elsewhere on the computer.

use std::sync::Mutex;

static CLICKED: Mutex<Option<String>> = Mutex::new(None);

pub fn put(url: String) {
    *CLICKED.lock().unwrap() = Some(url);
}

pub fn take() -> Option<String> {
    CLICKED.lock().unwrap().take()
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn listen() {}

/// Windows starts the program again with the link as its argument. This tells it which program.
#[cfg(windows)]
pub fn listen() {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    const KEY: &str = r"HKCU\Software\Classes\rustysonus";
    let Ok(exe) = std::env::current_exe() else { return };
    let open = format!("\"{}\" \"%1\"", exe.display());
    let command = format!(r"{KEY}\shell\open\command");
    let sets: [&[&str]; 3] =
        [&["add", KEY, "/ve", "/d", "URL:RustySonus", "/f"], &["add", KEY, "/v", "URL Protocol", "/d", "", "/f"], &["add", &command, "/ve", "/d", &open, "/f"]];
    for s in sets {
        let _ = std::process::Command::new("reg").args(s).creation_flags(NO_WINDOW).status();
    }
}

/// macOS hands over links as Apple events, not as arguments. Call before the window opens.
#[cfg(target_os = "macos")]
pub fn listen() {
    use objc2::{
        AnyThread, define_class, msg_send,
        rc::Retained,
        runtime::{AnyObject, NSObject},
        sel,
    };
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter, ns_string};

    const GET_URL: u32 = u32::from_be_bytes(*b"GURL");
    const DIRECT: u32 = u32::from_be_bytes(*b"----");

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "RustySonusLinks"]
        struct Links;

        impl Links {
            // AppKit installs its own handler earlier than this and would swallow the link that started us.
            #[unsafe(method(ready:))]
            fn ready(&self, _: &NSNotification) {
                let m = NSAppleEventManager::sharedAppleEventManager();
                let _: () = unsafe { msg_send![&*m, setEventHandler: self, andSelector: sel!(open:reply:), forEventClass: GET_URL, andEventID: GET_URL] };
            }

            #[unsafe(method(open:reply:))]
            fn open(&self, event: &NSAppleEventDescriptor, _: &NSAppleEventDescriptor) {
                let d: Option<Retained<NSAppleEventDescriptor>> = unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT] };
                if let Some(s) = d.and_then(|d| d.stringValue()) {
                    put(s.to_string());
                }
            }
        }
    );

    let me: Retained<Links> = unsafe { msg_send![Links::alloc(), init] };
    let any: &AnyObject = &me;
    unsafe {
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(any, sel!(ready:), Some(ns_string!("NSApplicationWillFinishLaunchingNotification")), None);
    }
    // Neither the centre nor the event manager keeps it alive.
    std::mem::forget(me);
}
