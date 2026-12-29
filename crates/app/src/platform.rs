//! What differs per platform for the music folder: storage permission
//! (Android) and the places the folder browser starts from.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use rune::Waker;

use crate::session::NowPlaying;

const UNKNOWN: u8 = 0;
const DENIED: u8 = 1;
const GRANTED: u8 = 2;

static ACCESS: AtomicU8 = AtomicU8::new(if cfg!(target_os = "android") {
    UNKNOWN
} else {
    GRANTED
});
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

/// Wakes the UI loop (a background thread has news for it).
pub fn wake() {
    if let Some(w) = WAKER.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        w();
    }
}

/// Is the app on screen? Always on a computer; Android reports it.
static FOREGROUND: AtomicBool = AtomicBool::new(true);

/// Whether the user can answer a question now (a pairing request).
pub fn is_foreground() -> bool {
    FOREGROUND.load(Ordering::Acquire)
}

/// Android reports whether the activity is on screen.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn set_foreground(on: bool) {
    FOREGROUND.store(on, Ordering::Release);
}

/// Whether the cast wants multicast (mDNS) to reach the app.
static MULTICAST: AtomicBool = AtomicBool::new(false);

/// Lets multicast packets (mDNS discovery) reach the app: Android filters
/// them unless a `WifiManager.MulticastLock` is held. Nothing elsewhere.
pub fn set_multicast(on: bool) {
    MULTICAST.store(on, Ordering::Release);
    #[cfg(target_os = "android")]
    android::call_bool("setMulticast", on);
}

/// A cast from this device starts (`true`) or ends: Android's playback
/// service keeps its locks while it lasts, and the volume keys move the
/// remote's volume (media session). Nothing elsewhere.
pub fn set_casting(on: bool) {
    #[cfg(target_os = "android")]
    android::call_service("casting", "(Z)V", &[jni::objects::JValue::Bool(on as u8)]);
    #[cfg(not(target_os = "android"))]
    let _ = on;
}

/// The volume of the device cast to (0..=1), as it reports it: the
/// system's remote volume shows it (Android). Nothing elsewhere.
pub fn remote_volume(level: f32) {
    #[cfg(target_os = "android")]
    android::call_service(
        "remoteVolume",
        "(F)V",
        &[jni::objects::JValue::Float(level)],
    );
    #[cfg(not(target_os = "android"))]
    let _ = level;
}

/// The volume asked for the device cast to (volume keys), not yet applied.
#[cfg(target_os = "android")]
static ASKED_VOLUME: Mutex<Option<f32>> = Mutex::new(None);
/// A thread applies the asked volumes.
#[cfg(target_os = "android")]
static APPLYING_VOLUME: AtomicBool = AtomicBool::new(false);

/// The volume keys moved the remote's volume: the player sets it while it
/// casts, on a thread of its own (the remote is reached over the network),
/// the last level asked winning.
#[cfg(target_os = "android")]
fn ask_remote_volume(level: f32) {
    if !level.is_finite() {
        return;
    }
    *ASKED_VOLUME.lock().unwrap_or_else(|e| e.into_inner()) = Some(level.clamp(0.0, 1.0));
    if APPLYING_VOLUME.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        loop {
            let asked = ASKED_VOLUME
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            let Some(v) = asked else {
                APPLYING_VOLUME.store(false, Ordering::Release);
                // Asked meanwhile, and no other thread took it: go on.
                let more = ASKED_VOLUME
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_some();
                if more && !APPLYING_VOLUME.swap(true, Ordering::AcqRel) {
                    continue;
                }
                return;
            };
            // Never panic across JNI: without services there is nothing to set.
            if let Some(s) = crate::state::try_services()
                && s.audio.is_remote()
            {
                let _ = s
                    .player
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .set_volume(v);
                wake();
            }
        }
    });
}

/// The name this device shows to the others: the device's name on Android,
/// the machine's name elsewhere; a stand-in when the system gives none.
pub fn device_name() -> String {
    real_device_name().unwrap_or_else(fallback_device_name)
}

/// The name the system gives this device, if it gives one now (Android:
/// none until the activity is attached).
pub fn real_device_name() -> Option<String> {
    #[cfg(target_os = "android")]
    let name = android::call_string("deviceName");
    #[cfg(not(target_os = "android"))]
    let name = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok());
    name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty())
}

/// The stand-in for [`real_device_name`]: the phone's model, or the app's name.
fn fallback_device_name() -> String {
    #[cfg(target_os = "android")]
    {
        std::process::Command::new("/system/bin/getprop")
            .arg("ro.product.model")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Android".into())
    }
    #[cfg(not(target_os = "android"))]
    {
        "listeningUnicorns".into()
    }
}

#[cfg(target_os = "android")]
const ANDROID_OFFLINE_FALLBACK: &str =
    "/storage/emulated/0/Android/data/com.ajustor.listeningunicorns/files/Music";

static OFFLINE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The managed folder downloaded tracks land in: never the user's music
/// folder. Resolved on first use (may do JNI and disk work: call it from a
/// background thread) and cached once it is the real path. Android: the
/// app's own external music directory; until the activity is attached the
/// fallback is returned but not cached, so a later call can resolve it.
pub fn offline_root() -> PathBuf {
    if let Some(p) = OFFLINE.get() {
        return p.clone();
    }
    #[cfg(target_os = "android")]
    {
        match android::call_string("offlineDir") {
            Some(p) => OFFLINE.get_or_init(|| PathBuf::from(p)).clone(),
            None => PathBuf::from(ANDROID_OFFLINE_FALLBACK),
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        OFFLINE
            .get_or_init(|| {
                dirs::data_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("listening-unicorns")
                    .join("Hors ligne")
            })
            .clone()
    }
}

/// The managed folder if it was already resolved; never does any work.
pub fn offline_root_if_resolved() -> Option<&'static std::path::Path> {
    OFFLINE.get().map(PathBuf::as_path)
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

/// What a media button, the lock screen or the notification asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    SeekTo(std::time::Duration),
    Stop,
}

impl MediaCommand {
    /// Codes of the Kotlin side; `arg` is the position in ms for `SeekTo`.
    pub fn from_code(code: i32, arg: i64) -> Option<MediaCommand> {
        Some(match code {
            0 => MediaCommand::Play,
            1 => MediaCommand::Pause,
            2 => MediaCommand::Toggle,
            3 => MediaCommand::Next,
            4 => MediaCommand::Previous,
            5 => MediaCommand::SeekTo(std::time::Duration::from_millis(arg.max(0) as u64)),
            6 => MediaCommand::Stop,
            _ => return None,
        })
    }
}

static MEDIA: Mutex<Vec<MediaCommand>> = Mutex::new(Vec::new());

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn push_media_command(code: i32, arg: i64) {
    let Some(cmd) = MediaCommand::from_code(code, arg) else {
        return;
    };
    MEDIA.lock().unwrap_or_else(|e| e.into_inner()).push(cmd);
    if let Some(w) = WAKER.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        w();
    }
}

static BANDCAMP_COOKIE: Mutex<Option<String>> = Mutex::new(None);

/// The login page hands over the `identity` cookie (never logged).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn push_bandcamp_cookie(value: String) {
    *BANDCAMP_COOKIE.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
    if let Some(w) = WAKER.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        w();
    }
}

/// The cookie the login page sent since the last call, once.
pub fn take_bandcamp_cookie() -> Option<String> {
    BANDCAMP_COOKIE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

/// Opens the in-app Bandcamp login (Android); `false` where there is none.
pub fn bandcamp_login() -> bool {
    #[cfg(target_os = "android")]
    {
        android::call("bandcampLogin")
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

pub fn take_media_commands() -> Vec<MediaCommand> {
    std::mem::take(&mut *MEDIA.lock().unwrap_or_else(|e| e.into_inner()))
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
pub fn show_playback(now: &NowPlaying) {
    #[cfg(target_os = "android")]
    android::call_show(now);
    #[cfg(not(target_os = "android"))]
    let _ = now;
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
    let level = if level.is_finite() {
        level.clamp(0.0, 1.0)
    } else {
        0.0
    };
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

/// A download batch begins: keeps the app alive in the background
/// (Android foreground service); nothing elsewhere.
pub fn downloads_started() {
    #[cfg(target_os = "android")]
    android::call("startDownloads");
}

/// `done` of `total` tracks are finished; `title` is the one in progress.
pub fn downloads_progress(done: u32, total: u32, title: &str) {
    #[cfg(target_os = "android")]
    android::call_downloads(done, total, title);
    #[cfg(not(target_os = "android"))]
    let _ = (done, total, title);
}

/// The download queue is empty: the foreground service stops.
pub fn downloads_stopped() {
    #[cfg(target_os = "android")]
    android::call("stopDownloads");
}

/// The memory cards among [`roots`], from the paths Android gives (one per
/// line, usually /storage/XXXX-XXXX), sorted.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn card_roots(paths: &str) -> Vec<(String, PathBuf)> {
    let mut cards: Vec<_> = paths
        .lines()
        .map(str::trim)
        .filter_map(|line| {
            let path = PathBuf::from(line);
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some((format!("Carte SD ({name})"), path))
        })
        .collect();
    cards.sort();
    cards
}

/// Starting points of the folder browser: (label, path). Does JNI on
/// Android: call it once per opening, not on every frame.
pub fn roots() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if cfg!(target_os = "android") {
        out.push((
            "Téléphone".to_string(),
            PathBuf::from("/storage/emulated/0"),
        ));
        // An app may enter /storage but not list it: Android names the cards.
        #[cfg(target_os = "android")]
        if let Some(paths) = android::call_string("removableVolumes") {
            out.extend(card_roots(&paths));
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

    use jni::objects::{GlobalRef, JObject, JValue};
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

    /// `onResume` / `onPause`. Back on screen, the multicast lock is taken
    /// again if the cast wants it (an earlier call may have come before the
    /// activity was attached).
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_ajustor_listeningunicorns_MusicActivity_nativeForeground(
        mut env: JNIEnv,
        this: JObject,
        on: jboolean,
    ) {
        super::set_foreground(on != 0);
        if on != 0 && super::MULTICAST.load(std::sync::atomic::Ordering::Acquire) {
            let ok = env
                .call_method(&this, "setMulticast", "(Z)V", &[JValue::Bool(1)])
                .is_ok();
            if !ok {
                let _ = env.exception_clear();
            }
        }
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
    pub extern "system" fn Java_com_ajustor_listeningunicorns_PlaybackService_nativeMediaCommand(
        _env: JNIEnv,
        _class: jni::objects::JClass,
        code: jni::sys::jint,
        arg: jni::sys::jlong,
    ) {
        super::push_media_command(code, arg);
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_ajustor_listeningunicorns_MusicActivity_nativeVolume(
        _env: JNIEnv,
        _this: JObject,
        level: jni::sys::jfloat,
    ) {
        super::report_volume(level);
    }

    /// The playback service is going away (app removed from the recents):
    /// the cast stops, within a second.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_ajustor_listeningunicorns_PlaybackService_nativeCastStop(
        _env: JNIEnv,
        _class: jni::objects::JClass,
    ) {
        crate::cast::stop_on_exit(std::time::Duration::from_secs(1));
    }

    /// The volume keys (media session's remote volume) while casting.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_ajustor_listeningunicorns_PlaybackService_nativeRemoteVolume(
        _env: JNIEnv,
        _class: jni::objects::JClass,
        level: jni::sys::jfloat,
    ) {
        super::ask_remote_volume(level);
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_ajustor_listeningunicorns_MusicActivity_nativeCancelAll(
        _env: JNIEnv,
        _class: jni::objects::JClass,
    ) {
        // Never panic across JNI: without services there is nothing to cancel.
        if let Some(services) = crate::state::try_services() {
            services.downloads.cancel_all();
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_ajustor_listeningunicorns_BandcampLoginActivity_nativeBandcampCookie(
        mut env: JNIEnv,
        _class: jni::objects::JClass,
        value: jni::objects::JString,
    ) {
        match env.get_string(&value) {
            Ok(v) => super::push_bandcamp_cookie(v.into()),
            Err(_) => {
                let _ = env.exception_clear();
            }
        }
    }

    /// Calls `updateDownloads(IILjava/lang/String;)V` of the running MusicActivity.
    pub fn call_downloads(done: u32, total: u32, title: &str) -> bool {
        with_activity(|env, activity| {
            let ok = env
                .new_string(title)
                .and_then(|title| {
                    env.call_method(
                        activity,
                        "updateDownloads",
                        "(IILjava/lang/String;)V",
                        &[
                            JValue::Int(done.min(i32::MAX as u32) as i32),
                            JValue::Int(total.min(i32::MAX as u32) as i32),
                            JValue::Object(&title),
                        ],
                    )
                })
                .is_ok();
            if !ok {
                let _ = env.exception_clear();
            }
            ok
        })
        .unwrap_or(false)
    }

    /// Calls `showPlayback(String, String, String, long, long, boolean, byte[])`
    /// of the running MusicActivity.
    pub fn call_show(now: &super::NowPlaying) -> bool {
        with_activity(|env, activity| {
            let ok = (|| -> jni::errors::Result<()> {
                let title = env.new_string(&now.title)?;
                let artist = env.new_string(&now.artist)?;
                let album = env.new_string(&now.album)?;
                let cover: JObject = match &now.cover {
                    Some(bytes) => env.byte_array_from_slice(bytes)?.into(),
                    None => JObject::null(),
                };
                let ms = |v: u64| JValue::Long(v.min(i64::MAX as u64) as i64);
                env.call_method(
                    activity,
                    "showPlayback",
                    "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;JJZ[B)V",
                    &[
                        JValue::Object(&title),
                        JValue::Object(&artist),
                        JValue::Object(&album),
                        ms(now.duration_ms),
                        ms(now.position_ms),
                        JValue::Bool(now.playing as jboolean),
                        JValue::Object(&cover),
                    ],
                )?;
                for o in [title.into(), artist.into(), album.into(), cover] {
                    let _ = env.delete_local_ref(o);
                }
                Ok(())
            })()
            .is_ok();
            if !ok {
                let _ = env.exception_clear();
            }
            ok
        })
        .unwrap_or(false)
    }

    /// Calls a `()V` method of the running MusicActivity.
    pub fn call(method: &str) -> bool {
        call_with(method, "()V", &[])
    }

    /// Calls a `(F)V` method of the running MusicActivity.
    pub fn call_float(method: &str, value: f32) -> bool {
        call_with(method, "(F)V", &[jni::objects::JValue::Float(value)])
    }

    /// Calls a `(Z)V` method of the running MusicActivity.
    pub fn call_bool(method: &str, value: bool) -> bool {
        call_with(method, "(Z)V", &[JValue::Bool(value as jboolean)])
    }

    /// Calls a `(Ljava/lang/String;)V` method of the running MusicActivity.
    pub fn call_str(method: &str, value: &str) -> bool {
        with_activity(|env, activity| {
            let Ok(text) = env.new_string(value) else {
                let _ = env.exception_clear();
                return false;
            };
            let ok = env
                .call_method(
                    activity,
                    method,
                    "(Ljava/lang/String;)V",
                    &[jni::objects::JValue::Object(&text)],
                )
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

    /// Calls a static method of PlaybackService (`@JvmStatic` of its
    /// companion). The class is found through the activity's class loader:
    /// a native thread's own loader does not see the app's classes.
    pub fn call_service(method: &str, sig: &str, args: &[JValue]) -> bool {
        with_activity(|env, activity| {
            let ok = (|| -> jni::errors::Result<()> {
                let loader = env
                    .call_method(activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?
                    .l()?;
                let name = env.new_string("com.ajustor.listeningunicorns.PlaybackService")?;
                let class = env
                    .call_method(
                        &loader,
                        "loadClass",
                        "(Ljava/lang/String;)Ljava/lang/Class;",
                        &[JValue::Object(&name)],
                    )?
                    .l()?;
                let class = jni::objects::JClass::from(class);
                let called = env
                    .call_static_method(&class, method, sig, args)
                    .map(|_| ());
                for o in [loader, name.into(), class.into()] {
                    let _ = env.delete_local_ref(o);
                }
                called
            })()
            .is_ok();
            if !ok {
                let _ = env.exception_clear();
            }
            ok
        })
        .unwrap_or(false)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn media_command_codes_map_to_commands() {
        assert_eq!(
            MediaCommand::from_code(5, -40),
            Some(MediaCommand::SeekTo(Duration::ZERO))
        );
        assert_eq!(MediaCommand::from_code(3, 0), Some(MediaCommand::Next));
        assert_eq!(MediaCommand::from_code(9, 0), None);
    }

    #[test]
    fn card_roots_are_labelled_sorted_and_skip_blank_lines() {
        let card = |n: &str| {
            (
                format!("Carte SD ({n})"),
                PathBuf::from(format!("/storage/{n}")),
            )
        };
        assert_eq!(
            card_roots("/storage/F8EB-5B8A\n\n  \n/storage/1234-ABCD\n"),
            [card("1234-ABCD"), card("F8EB-5B8A")]
        );
        assert!(card_roots("").is_empty());
    }

    #[test]
    fn bandcamp_cookie_queue_is_taken_once() {
        push_bandcamp_cookie("abc".into());
        assert_eq!(take_bandcamp_cookie().as_deref(), Some("abc"));
        assert_eq!(take_bandcamp_cookie(), None);
    }

    #[test]
    fn media_commands_are_taken_in_order() {
        push_media_command(1, 0);
        push_media_command(42, 0);
        push_media_command(3, 0);
        assert_eq!(
            take_media_commands(),
            [MediaCommand::Pause, MediaCommand::Next]
        );
        assert!(take_media_commands().is_empty());
    }
}
