//! What differs per platform for the music folder: storage permission
//! (Android) and the places the folder browser starts from.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use rune::Waker;

const UNKNOWN: u8 = 0;
const DENIED: u8 = 1;
const GRANTED: u8 = 2;

static ACCESS: AtomicU8 = AtomicU8::new(if cfg!(target_os = "android") { UNKNOWN } else { GRANTED });
static WAKER: Mutex<Option<Waker>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Not reported yet (the Android activity is starting).
    Unknown,
    Denied,
    Granted,
}

/// Can the app read the music files?
pub fn storage_access() -> Access {
    match ACCESS.load(Ordering::Acquire) {
        GRANTED => Access::Granted,
        DENIED => Access::Denied,
        _ => Access::Unknown,
    }
}

/// Wakes the UI when the permission changes.
pub fn set_waker(waker: Waker) {
    *WAKER.lock().unwrap_or_else(|e| e.into_inner()) = Some(waker);
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn set_access(granted: bool) {
    let new = if granted { GRANTED } else { DENIED };
    if ACCESS.swap(new, Ordering::AcqRel) != new
        && let Some(w) = WAKER.lock().unwrap_or_else(|e| e.into_inner()).clone()
    {
        w();
    }
}

/// Shows Android's permission dialog, or the app's system settings once
/// Android refuses to show it again. Returns false where there is nothing to ask.
pub fn request_storage() -> bool {
    #[cfg(target_os = "android")]
    {
        android::call("requestStorage")
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// Opens the app's page in Android's settings.
pub fn open_app_settings() -> bool {
    #[cfg(target_os = "android")]
    {
        android::call("openSettings")
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// Starting points of the folder browser: (label, path).
pub fn roots() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if cfg!(target_os = "android") {
        out.push(("Téléphone".to_string(), PathBuf::from("/storage/emulated/0")));
        // Memory cards are mounted as /storage/XXXX-XXXX.
        if let Ok(rd) = std::fs::read_dir("/storage") {
            let mut cards: Vec<_> = rd
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n != "emulated" && n != "self" && !n.starts_with('.'))
                .collect();
            cards.sort();
            for n in cards {
                out.push((format!("Carte SD ({n})"), PathBuf::from("/storage").join(n)));
            }
        }
    } else {
        if let Some(d) = dirs::audio_dir() {
            out.push(("Musique".to_string(), d));
        }
        if let Some(d) = dirs::home_dir() {
            out.push(("Dossier personnel".to_string(), d));
        }
        #[cfg(windows)]
        for letter in b'C'..=b'Z' {
            let p = PathBuf::from(format!("{}:\\", letter as char));
            if p.exists() {
                out.push((format!("Disque {}", letter as char), p));
            }
        }
        #[cfg(not(windows))]
        out.push(("Racine".to_string(), PathBuf::from("/")));
    }
    out
}

#[cfg(target_os = "android")]
mod android {
    use std::sync::Mutex;

    use jni::objects::{GlobalRef, JObject};
    use jni::sys::jboolean;
    use jni::{JNIEnv, JavaVM};

    static ACTIVITY: Mutex<Option<GlobalRef>> = Mutex::new(None);

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_ajustor_musicplayer_MusicActivity_nativeAttach(
        env: JNIEnv,
        this: JObject,
    ) {
        if let Ok(g) = env.new_global_ref(&this) {
            *ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()) = Some(g);
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_ajustor_musicplayer_MusicActivity_nativeStorage(
        _env: JNIEnv,
        _this: JObject,
        granted: jboolean,
    ) {
        super::set_access(granted != 0);
    }

    /// Calls a `()V` method of the running MusicActivity.
    pub fn call(method: &str) -> bool {
        let Some(activity) = ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
            return false;
        };
        let ctx = ndk_context::android_context();
        // SAFETY: JNI_OnLoad stored the process's JavaVM*, valid for its lifetime.
        let Ok(vm) = (unsafe { JavaVM::from_raw(ctx.vm().cast()) }) else {
            return false;
        };
        let Ok(mut env) = vm.attach_current_thread() else {
            return false;
        };
        let ok = env.call_method(activity.as_obj(), method, "()V", &[]).is_ok();
        if !ok {
            let _ = env.exception_clear();
        }
        ok
    }
}
