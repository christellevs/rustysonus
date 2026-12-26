//! The functions Swift and Kotlin call.

use crate::phone::*;
use std::{path::PathBuf, sync::Mutex, time::Duration};

static PHONE: Mutex<Option<Phone>> = Mutex::new(None);

fn open(folder: &str) {
    let mut p = PHONE.lock().unwrap();
    // Android may rebuild its screen while the room goes on.
    if p.is_none() {
        *p = Some(Phone::new(PathBuf::from(folder)));
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(Duration::from_millis(200));
                if let Some(p) = PHONE.lock().unwrap().as_mut() {
                    p.tick();
                }
            }
        });
    }
}

fn ask(json: &str) {
    if let (Ok(a), Some(p)) = (serde_json::from_str(json), PHONE.lock().unwrap().as_mut()) {
        p.ask(a);
    }
}

fn view() -> String {
    PHONE.lock().unwrap().as_ref().and_then(|p| serde_json::to_string(&p.view()).ok()).unwrap_or_else(|| "{}".into())
}

#[cfg(not(target_os = "android"))]
mod c {
    use std::ffi::{CStr, CString, c_char};

    /// # Safety
    /// `text` must be a valid C string.
    unsafe fn read<'a>(text: *const c_char) -> &'a str {
        unsafe { CStr::from_ptr(text) }.to_str().unwrap_or_default()
    }

    /// # Safety
    /// `folder` must be a valid C string.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rustysonus_open(folder: *const c_char) {
        super::open(unsafe { read(folder) });
    }

    /// # Safety
    /// `json` must be a valid C string.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rustysonus_ask(json: *const c_char) {
        super::ask(unsafe { read(json) });
    }

    /// Give the result back to `rustysonus_free`.
    #[unsafe(no_mangle)]
    pub extern "C" fn rustysonus_view() -> *mut c_char {
        CString::new(super::view()).unwrap_or_default().into_raw()
    }

    /// # Safety
    /// `text` must come from `rustysonus_view`, and only once.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rustysonus_free(text: *mut c_char) {
        drop(unsafe { CString::from_raw(text) });
    }
}

#[cfg(target_os = "android")]
mod java {
    use jni::{
        JNIEnv,
        objects::{JClass, JObject, JString},
        sys::jstring,
    };

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_marielise_rustysonus_Core_open(mut env: JNIEnv, _: JClass, context: JObject, folder: JString) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let (Ok(vm), Ok(context)) = (env.get_java_vm(), env.new_global_ref(&context)) else { return };
            // The sound library asks the phone about its devices through this, for as long as the app lives.
            unsafe { ndk_context::initialize_android_context(vm.get_java_vm_pointer().cast(), context.as_obj().as_raw().cast()) };
            std::mem::forget(context);
        });
        if let Ok(f) = env.get_string(&folder) {
            super::open(&String::from(f));
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_marielise_rustysonus_Core_ask(mut env: JNIEnv, _: JClass, json: JString) {
        if let Ok(j) = env.get_string(&json) {
            super::ask(&String::from(j));
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_marielise_rustysonus_Core_view(env: JNIEnv, _: JClass) -> jstring {
        env.new_string(super::view()).map_or(std::ptr::null_mut(), |s| s.into_raw())
    }
}
