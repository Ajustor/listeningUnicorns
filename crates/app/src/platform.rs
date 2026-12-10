//! What differs per platform for the music folder: storage permission
//! (Android) and the places the folder browser starts from.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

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

/// Audio focus changes reported by Android, oldest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// Focus is back after a transient loss.
    Gain,
    /// Another app took over for good: pause.
    Loss,
    /// A call or a short sound: pause, resume on `Gain`.
    LossTransient,
    /// A notification: lower the volume, restore on `Gain`.
    Duck,
    /// Headphones unplugged: pause.
    Noisy,
}

static FOCUS: Mutex<Vec<Focus>> = Mutex::new(Vec::new());

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn push_focus(change: i32) {
    // android.media.AudioManager.AUDIOFOCUS_* values.
    let f = match change {
        1 => Focus::Gain,
        -1 => Focus::Loss,
        -2 => Focus::LossTransient,
        -3 => Focus::Duck,
        100 => Focus::Noisy,
        _ => return,
    };
    FOCUS.lock().unwrap_or_else(|e| e.into_inner()).push(f);
    if let Some(w) = WAKER.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        w();
    }
}

pub fn take_focus_events() -> Vec<Focus> {
    std::mem::take(&mut *FOCUS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Asks Android to pause the other players while this one plays.
pub fn request_audio_focus() {
    #[cfg(target_os = "android")]
    android::call("requestAudioFocus");
}

pub fn abandon_audio_focus() {
    #[cfg(target_os = "android")]
    android::call("abandonAudioFocus");
}

/// Shows (or updates) the "now playing" notification. On Android its
/// foreground service keeps the app running while it plays in the
/// background; elsewhere there is nothing to do.
pub fn show_playback(title: &str) {
    #[cfg(target_os = "android")]
    android::call_str("showPlayback", title);
    #[cfg(not(target_os = "android"))]
    let _ = title;
}

pub fn hide_playback() {
    #[cfg(target_os = "android")]
    android::call("hidePlayback");
}

/// Android: where a downloaded update's APK goes (the app's cache).
#[cfg(target_os = "android")]
pub fn update_apk_path() -> Option<String> {
    android::call_string("updateApkPath")
}

/// Android: hands the APK at `path` to the system's package installer.
#[cfg(target_os = "android")]
pub fn install_apk(path: &str) -> bool {
    android::call_str("installApk", path)
}

/// Android's media volume (0..=1), as last reported; `u32::MAX` until then.
static SYSTEM_VOLUME: AtomicU32 = AtomicU32::new(u32::MAX);

/// The system media volume, where the app's volume is the system's
/// (Android); `None` where the app has its own.
pub fn system_volume() -> Option<f32> {
    match SYSTEM_VOLUME.load(Ordering::Acquire) {
        u32::MAX => None,
        bits => Some(f32::from_bits(bits)),
    }
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn report_volume(level: f32) {
    let level = if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 };
    let old = SYSTEM_VOLUME.swap(level.to_bits(), Ordering::AcqRel);
    if old != level.to_bits()
        && let Some(w) = WAKER.lock().unwrap_or_else(|e| e.into_inner()).clone()
    {
        w();
    }
}

/// Sets the system media volume. Returns false where the app has its own
/// volume (desktop), which the caller then sets instead.
pub fn set_system_volume(level: f32) -> bool {
    #[cfg(target_os = "android")]
    {
        let level = level.clamp(0.0, 1.0);
        SYSTEM_VOLUME.store(level.to_bits(), Ordering::Release);
        android::call_float("setSystemVolume", level)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = level;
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
    pub extern "system" fn Java_com_ajustor_listeningunicorns_MusicActivity_nativeAttach(
        env: JNIEnv,
        this: JObject,
    ) {
        if let Ok(g) = env.new_global_ref(&this) {
            *ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()) = Some(g);
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_ajustor_listeningunicorns_MusicActivity_nativeStorage(
        _env: JNIEnv,
        _this: JObject,
        granted: jboolean,
    ) {
        super::set_access(granted != 0);
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_ajustor_listeningunicorns_MusicActivity_nativeAudioFocus(
        _env: JNIEnv,
        _this: JObject,
        change: jni::sys::jint,
    ) {
        super::push_focus(change);
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_ajustor_listeningunicorns_MusicActivity_nativeVolume(
        _env: JNIEnv,
        _this: JObject,
        level: jni::sys::jfloat,
    ) {
        super::report_volume(level);
    }

    /// Calls a `()V` method of the running MusicActivity.
    pub fn call(method: &str) -> bool {
        call_with(method, "()V", &[])
    }

    /// Calls a `(F)V` method of the running MusicActivity.
    pub fn call_float(method: &str, value: f32) -> bool {
        call_with(method, "(F)V", &[jni::objects::JValue::Float(value)])
    }

    /// Calls a `(Ljava/lang/String;)V` method of the running MusicActivity.
    pub fn call_str(method: &str, value: &str) -> bool {
        with_activity(|env, activity| {
            let Ok(text) = env.new_string(value) else {
                let _ = env.exception_clear();
                return false;
            };
            let ok = env
                .call_method(activity, method, "(Ljava/lang/String;)V", &[jni::objects::JValue::Object(&text)])
                .is_ok();
            if !ok {
                let _ = env.exception_clear();
            }
            let _ = env.delete_local_ref(text);
            ok
        })
        .unwrap_or(false)
    }

    /// Calls a `()Ljava/lang/String;` method of the running MusicActivity.
    pub fn call_string(method: &str) -> Option<String> {
        with_activity(|env, activity| {
            let value = env
                .call_method(activity, method, "()Ljava/lang/String;", &[])
                .and_then(|v| v.l());
            let result = match value {
                Ok(obj) if !obj.is_null() => env.get_string(&obj.into()).ok().map(String::from),
                _ => None,
            };
            if result.is_none() {
                let _ = env.exception_clear();
            }
            result
        })
        .flatten()
    }

    fn call_with(method: &str, sig: &str, args: &[jni::objects::JValue]) -> bool {
        with_activity(|env, activity| {
            let ok = env.call_method(activity, method, sig, args).is_ok();
            if !ok {
                let _ = env.exception_clear();
            }
            ok
        })
        .unwrap_or(false)
    }

    /// Runs `f` on a thread attached to the JVM, with the running activity.
    fn with_activity<R>(f: impl FnOnce(&mut JNIEnv, &JObject) -> R) -> Option<R> {
        let activity = ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
        let ctx = ndk_context::android_context();
        // SAFETY: JNI_OnLoad stored the process's JavaVM*, valid for its lifetime.
        let vm = (unsafe { JavaVM::from_raw(ctx.vm().cast()) }).ok()?;
        let mut env = vm.attach_current_thread().ok()?;
        Some(f(&mut env, activity.as_obj()))
    }
}
