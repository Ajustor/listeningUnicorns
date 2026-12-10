//! Auto-update from GitHub Releases.
//!
//! At launch (and on demand from Settings) the latest release is fetched in the
//! background. When its version is newer than this build:
//! - on desktop the matching binary is downloaded and swapped in place of the
//!   running executable, then the app offers to restart;
//! - on Android the APK is downloaded too, then handed to the system's package
//!   installer (same signing key: an update, confirmed once at most);
//! - on iOS the release page is opened.
//!
//! The download's SHA-256 is checked against the digest GitHub publishes for
//! the asset, when it gives one.

use std::io::Read as _;

use serde::Deserialize;

/// Latest-release endpoint. Override at build time with
/// `LISTENING_UNICORNS_RELEASES_API=https://… cargo build`.
pub const RELEASES_API: &str = match option_env!("LISTENING_UNICORNS_RELEASES_API") {
    Some(url) => url,
    None => "https://api.github.com/repos/Ajustor/listeningUnicorns/releases/latest",
};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Name of the release asset for this platform.
pub fn asset_name() -> Option<&'static str> {
    if cfg!(target_os = "android") {
        Some("listening-unicorns-android-arm64.apk")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("listening-unicorns-linux-x86_64")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("listening-unicorns-windows-x86_64.exe")
    } else if cfg!(target_os = "macos") {
        Some("listening-unicorns-macos-aarch64")
    } else {
        None
    }
}

/// Whether this platform installs by replacing its own executable.
pub const SELF_REPLACE: bool = cfg!(not(any(target_os = "android", target_os = "ios")));

/// Whether the app downloads and installs updates itself.
pub const IN_APP: bool = cfg!(not(target_os = "ios"));

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub page_url: String,
    pub asset_url: Option<String>,
    /// The asset's SHA-256 (lowercase hex), when GitHub gives it.
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading(Release),
    /// Desktop: the new binary is in place, a restart finishes the update.
    /// Android: the APK went to the system installer (which may ask).
    Installed(Release),
    Failed(String),
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    /// `sha256:<hex>`, on assets uploaded since mid-2025.
    #[serde(default)]
    digest: Option<String>,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(120))
        .user_agent("listening-unicorns-updater")
        .build()
}

/// Fetches the latest release; `Ok(None)` when this build is up to date.
pub fn check() -> Result<Option<Release>, String> {
    let resp = agent()
        .get(RELEASES_API)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(404, _) => "aucune version publiée".to_string(),
            ureq::Error::Status(code, _) => format!("serveur de mises à jour : erreur {code}"),
            other => format!("pas de connexion ({})", short(&other.to_string())),
        })?;
    let rel: GhRelease = resp.into_json().map_err(|e| format!("réponse invalide : {e}"))?;
    Ok(parse_release(rel, CURRENT_VERSION))
}

fn parse_release(rel: GhRelease, current: &str) -> Option<Release> {
    if rel.draft || rel.prerelease {
        return None;
    }
    let version = rel.tag_name.trim_start_matches('v').to_string();
    if !is_newer(&version, current) {
        return None;
    }
    let asset = asset_name().and_then(|n| rel.assets.iter().find(|a| a.name == n));
    let asset_url = asset.map(|a| a.browser_download_url.clone());
    let sha256 = asset
        .and_then(|a| a.digest.as_deref())
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(str::to_ascii_lowercase);
    Some(Release { version, notes: rel.body.unwrap_or_default(), page_url: rel.html_url, asset_url, sha256 })
}

/// Downloads the new version and installs it: swapped in place of the running
/// binary on desktop, handed to the system installer on Android.
pub fn install(release: &Release) -> Result<(), String> {
    let bytes = download(release)?;
    apply(&bytes)
}

fn download(release: &Release) -> Result<Vec<u8>, String> {
    let url = release.asset_url.as_deref().ok_or("pas de binaire pour cette plateforme")?;
    let resp = agent().get(url).call().map_err(|e| format!("téléchargement impossible : {}", short(&e.to_string())))?;
    let mut bytes = Vec::new();
    resp.into_reader().take(512 * 1024 * 1024).read_to_end(&mut bytes)
        .map_err(|e| format!("téléchargement interrompu : {e}"))?;
    if bytes.len() < 1024 {
        return Err("fichier téléchargé invalide".into());
    }
    if let Some(expected) = &release.sha256
        && sha256_hex(&bytes) != *expected
    {
        return Err("fichier téléchargé corrompu".into());
    }
    Ok(bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(target_os = "android")]
fn apply(bytes: &[u8]) -> Result<(), String> {
    let path = crate::platform::update_apk_path().ok_or("dossier de mise à jour introuvable")?;
    std::fs::write(&path, bytes).map_err(|e| format!("écriture impossible : {e}"))?;
    reinstall()
}

/// Android: hands the downloaded APK to the system installer (again, after
/// the user allowed installs or dismissed the confirmation).
pub fn reinstall() -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        let path = crate::platform::update_apk_path().ok_or("dossier de mise à jour introuvable")?;
        if !std::path::Path::new(&path).is_file() {
            return Err("mise à jour introuvable : télécharge-la de nouveau".into());
        }
        if !crate::platform::install_apk(&path) {
            return Err("installateur indisponible".into());
        }
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn apply(bytes: &[u8]) -> Result<(), String> {
    replace_self(bytes)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn replace_self(bytes: &[u8]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("dossier de l'exécutable introuvable")?;
    let tmp = dir.join(".listening-unicorns-update.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| format!("écriture impossible ({e}) : droits sur {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    }
    let res = self_replace::self_replace(&tmp).map_err(|e| format!("remplacement impossible : {e}"));
    let _ = std::fs::remove_file(&tmp);
    res
}

#[cfg(target_os = "ios")]
fn replace_self(_: &[u8]) -> Result<(), String> {
    Err("installation gérée par le système".into())
}

/// Starts the freshly installed binary; the caller then quits.
pub fn relaunch() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::process::Command::new(exe).args(std::env::args_os().skip(1)).spawn().map(|_| ()).map_err(|e| e.to_string())
}

fn short(s: &str) -> String {
    s.chars().take(80).collect()
}

/// `a` > `b` for dotted numeric versions ("0.10.1" > "0.9"); a suffix such as
/// "-beta" is ignored.
pub fn is_newer(a: &str, b: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        v.split(['-', '+']).next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect()
    }
    let (mut x, mut y) = (parts(a), parts(b));
    let n = x.len().max(y.len());
    x.resize(n, 0);
    y.resize(n, 0);
    x > y
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str) -> GhRelease {
        GhRelease {
            tag_name: tag.into(),
            body: Some("notes".into()),
            html_url: "https://example.invalid/r".into(),
            draft: false,
            prerelease: false,
            assets: asset_name()
                .map(|n| {
                    vec![GhAsset {
                        name: n.into(),
                        browser_download_url: "https://example.invalid/a".into(),
                        digest: Some("sha256:ABCDEF01".into()),
                    }]
                })
                .unwrap_or_default(),
        }
    }

    #[test]
    fn version_ordering() {
        assert!(is_newer("0.3.0", "0.2.0"));
        assert!(is_newer("0.10.0", "0.9.5"));
        assert!(is_newer("1.0", "0.99.99"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.2", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("0.2.0-beta", "0.2.0"));
    }

    #[test]
    fn newer_release_is_offered_with_its_asset() {
        let r = parse_release(rel("v0.3.0"), "0.2.0").expect("newer");
        assert_eq!(r.version, "0.3.0");
        assert_eq!(r.asset_url.is_some(), asset_name().is_some());
        if asset_name().is_some() {
            assert_eq!(r.sha256.as_deref(), Some("abcdef01"));
        }
        assert!(parse_release(rel("v0.2.0"), "0.2.0").is_none());
        let mut pre = rel("v9.0.0");
        pre.prerelease = true;
        assert!(parse_release(pre, "0.2.0").is_none());
    }

    #[test]
    fn sha256_is_lowercase_hex() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
