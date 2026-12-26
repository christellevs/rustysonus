//! How a Mac's sound device is connected. The sound library does not say.

use objc2_foundation::NSString;
use std::{ffi::c_void, ptr};

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyData(object: u32, address: *const Address, qualifier_size: u32, qualifier: *const c_void, size: *mut u32, data: *mut c_void) -> i32;
}

const SYSTEM: u32 = 1;

fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

fn get(object: u32, selector: &[u8; 4], qualifier: Option<&NSString>) -> Option<u32> {
    let address = Address { selector: code(selector), scope: code(b"glob"), element: 0 };
    let (mut value, mut size) = (0u32, 4u32);
    // The qualifier is a pointer to the string reference. NSString and CFString are interchangeable.
    let text = qualifier.map_or(ptr::null(), |q| q as *const NSString);
    let (q_size, q) = if qualifier.is_some() { (size_of_val(&text) as u32, (&raw const text).cast()) } else { (0, ptr::null()) };
    // SAFETY: every pointer outlives the call, and both properties asked for are 32-bit numbers.
    let status = unsafe { AudioObjectGetPropertyData(object, &address, q_size, q, &mut size, (&raw mut value).cast()) };
    (status == 0).then_some(value)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Transport {
    BuiltIn,
    Bluetooth,
    Other,
}

pub fn transport(uid: &str) -> Transport {
    let uid = NSString::from_str(uid);
    let kind = get(SYSTEM, b"uidd", Some(&uid)).filter(|d| *d != 0).and_then(|d| get(d, b"tran", None));
    match kind.map(u32::to_be_bytes).as_ref() {
        Some(b"bltn") => Transport::BuiltIn,
        Some(b"blue" | b"blea") => Transport::Bluetooth,
        _ => Transport::Other,
    }
}
