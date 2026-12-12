//! Pose des fichiers d'un achat Bandcamp dans le dossier de l'album : extraction de
//! l'archive, choix des noms, et retour à l'état d'avant l'appel en cas d'échec.

use super::parse::TrackInfo;
use application::offline_path::sanitize;
use domain::errors::SourceError;
use std::ffi::OsString;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

/// Extensions audio reconnues dans une archive (table des formats, plus aif et aac).
const AUDIO: [&str; 8] = ["flac", "mp3", "m4a", "ogg", "wav", "aiff", "aif", "aac"];
const COVERS: [&str; 2] = ["cover.jpg", "cover.png"];

pub(super) fn io(e: std::io::Error) -> SourceError {
    SourceError::Io(e.to_string())
}

fn invalid() -> SourceError {
    SourceError::Server("archive invalide".into())
}

/// Garde de nettoyage : tout ce qui est noté ici (fichiers créés par l'appel, dossiers
/// créés par l'appel) est supprimé à la destruction, sauf après `commit`. Une panique
/// laisse donc aussi le dossier comme avant.
pub(super) struct Rollback {
    files: Vec<PathBuf>,
    /// Dossiers créés par l'appel, du plus profond au plus haut.
    dirs: Vec<PathBuf>,
    armed: bool,
}

impl Rollback {
    /// Crée `dir` (et ses parents manquants) en notant ceux qui n'existaient pas.
    pub(super) fn prepare(dir: &Path) -> Result<Self, SourceError> {
        let mut dirs = Vec::new();
        let mut cur = Some(dir);
        while let Some(d) = cur.filter(|d| !d.as_os_str().is_empty()) {
            if d.symlink_metadata().is_ok() {
                break;
            }
            dirs.push(d.to_path_buf());
            cur = d.parent();
        }
        let rollback = Self {
            files: Vec::new(),
            dirs,
            armed: true,
        };
        std::fs::create_dir_all(dir).map_err(io)?;
        Ok(rollback)
    }

    /// Note un fichier avant de le créer (ou d'y renommer un autre).
    pub(super) fn track(&mut self, path: &Path) {
        self.files.push(path.to_path_buf());
    }

    /// Succès : garde les fichiers et les dossiers.
    pub(super) fn commit(mut self) {
        self.armed = false;
    }
}

impl Drop for Rollback {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        for f in self.files.iter().rev() {
            let _ = std::fs::remove_file(f);
        }
        // `remove_dir` échoue sur un dossier non vide : rien d'étranger n'est effacé.
        for d in &self.dirs {
            let _ = std::fs::remove_dir(d);
        }
    }
}

fn exists(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

/// `p` suivi de `.part`.
pub(super) fn part_of(p: &Path) -> PathBuf {
    let mut s: OsString = p.as_os_str().to_owned();
    s.push(".part");
    s.into()
}

/// `dir/<stem>.<ext>`, ou `dir/<stem> (2).<ext>`… : premier nom libre, `.part` compris.
pub(super) fn free_name(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let file = |s: &str| dir.join(format!("{s}.{ext}"));
    std::iter::once(file(stem))
        .chain((2u32..).map(|n| file(&format!("{stem} ({n})"))))
        .find(|p| !exists(p) && !exists(&part_of(p)))
        .expect("suite infinie")
}

/// Écrit `src` dans `final_path.part`, puis renomme ; les deux noms sont notés.
fn land(
    src: &mut dyn std::io::Read,
    final_path: &Path,
    rollback: &mut Rollback,
) -> Result<(), SourceError> {
    let part = part_of(final_path);
    rollback.track(&part);
    let mut out = BufWriter::new(File::create(&part).map_err(io)?);
    std::io::copy(src, &mut out).map_err(|_| invalid())?;
    out.flush().map_err(io)?;
    drop(out);
    rollback.track(final_path);
    std::fs::rename(&part, final_path).map_err(io)
}

/// Renomme un fichier temporaire déjà noté vers son nom final.
pub(super) fn rename_into(
    tmp: &Path,
    final_path: &Path,
    rollback: &mut Rollback,
) -> Result<(), SourceError> {
    rollback.track(final_path);
    std::fs::rename(tmp, final_path).map_err(io)
}

/// Nom d'entrée sûr : un nom de fichier simple, sans séparateur, ni `..`, ni préfixe
/// absolu ou de lecteur. Les points à l'intérieur d'un titre (`Wait....flac`) restent
/// permis : sans séparateur, seul un nom égal à `..` remonterait d'un dossier.
pub(super) fn entry_is_safe(name: &str) -> bool {
    let drive = name.as_bytes().get(1) == Some(&b':');
    !(name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) || drive)
}

fn ext_of(name: &str) -> Option<String> {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())
}

fn audio_ext(name: &str) -> Option<String> {
    ext_of(name).filter(|e| AUDIO.contains(&e.as_str()))
}

/// Numéro d'un nom Bandcamp `Artiste - Album - NN Titre.ext`, et le titre qui suit.
pub(super) fn entry_number(name: &str) -> Option<(u32, &str)> {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    stem.rmatch_indices(" - ").find_map(|(at, _)| {
        let rest = &stem[at + 3..];
        let len = rest.bytes().take_while(u8::is_ascii_digit).count();
        let title = rest[len..].strip_prefix(' ')?;
        if len == 0 || len > 3 {
            return None;
        }
        Some((rest[..len].parse().ok()?, title))
    })
}

/// Numéro de titre de chaque entrée audio (même ordre que `audio`) : celui du nom de
/// l'entrée ; sinon l'ordre alphabétique, quand le nombre d'entrées égale le nombre de
/// titres ; sinon une numérotation séquentielle.
pub(super) fn assign(audio: &[String], tracks: &[TrackInfo]) -> Vec<u32> {
    let known = |n: u32| tracks.is_empty() || tracks.iter().any(|t| t.number == n);
    let by_name: Option<Vec<u32>> = audio
        .iter()
        .map(|a| entry_number(a).map(|(n, _)| n).filter(|n| known(*n)))
        .collect();
    if let Some(nums) = by_name {
        let mut sorted = nums.clone();
        sorted.sort_unstable();
        sorted.dedup();
        if sorted.len() == nums.len() {
            return nums;
        }
    }
    let mut order: Vec<usize> = (0..audio.len()).collect();
    order.sort_by(|a, b| audio[*a].cmp(&audio[*b]));
    let numbers: Vec<u32> = if audio.len() == tracks.len() {
        let mut n: Vec<u32> = tracks.iter().map(|t| t.number).collect();
        n.sort_unstable();
        n
    } else {
        (1..=audio.len() as u32).collect()
    };
    let mut out = vec![0; audio.len()];
    for (rank, i) in order.into_iter().enumerate() {
        out[i] = numbers[rank];
    }
    out
}

/// Titre à donner au fichier du titre `number`.
fn title_for(number: u32, entry: &str, tracks: &[TrackInfo]) -> String {
    if let Some(t) = tracks.iter().find(|t| t.number == number) {
        return t.title.clone();
    }
    match entry_number(entry) {
        Some((_, title)) => title.to_string(),
        None => entry.rsplit_once('.').map_or(entry, |(s, _)| s).to_string(),
    }
}

/// Extrait l'archive `zip` dans `dir` : titres audio (sauf ceux de `skip`) sous
/// `NN - Titre.ext`, pochette sous son nom si elle manque. `tick` est appelé après chaque
/// fichier ; `false` arrête tout. Renvoie (numéro, chemin final) des titres posés.
pub(super) fn extract(
    zip: &Path,
    dir: &Path,
    tracks: &[TrackInfo],
    skip: &dyn Fn(u32) -> bool,
    rollback: &mut Rollback,
    tick: &mut dyn FnMut() -> bool,
) -> Result<Vec<(u32, PathBuf)>, SourceError> {
    let mut archive = zip::ZipArchive::new(File::open(zip).map_err(io)?).map_err(|_| invalid())?;
    let mut names = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let name = archive
            .name_for_index(i)
            .and_then(Result::ok)
            .ok_or_else(invalid)?
            .into_owned();
        if !entry_is_safe(&name) {
            return Err(invalid());
        }
        names.push(name);
    }
    let audio: Vec<(usize, String)> = names
        .iter()
        .enumerate()
        .filter_map(|(i, n)| audio_ext(n).map(|_| (i, n.clone())))
        .collect();
    let audio_names: Vec<String> = audio.iter().map(|(_, n)| n.clone()).collect();
    let numbers = assign(&audio_names, tracks);
    let mut plan: Vec<(u32, usize, &str)> = audio
        .iter()
        .zip(&numbers)
        .map(|((i, n), num)| (*num, *i, n.as_str()))
        .collect();
    plan.sort();
    let mut landed = Vec::new();
    for (number, index, name) in plan {
        if skip(number) {
            continue;
        }
        let ext = audio_ext(name).unwrap_or_default();
        let stem = format!(
            "{number:02} - {}",
            sanitize(&title_for(number, name, tracks))
        );
        let target = free_name(dir, &stem, &ext);
        let mut entry = archive.by_index(index).map_err(|_| invalid())?;
        land(&mut entry, &target, rollback)?;
        drop(entry);
        landed.push((number, target));
        if !tick() {
            return Err(SourceError::Cancelled);
        }
    }
    for cover in COVERS {
        let Some(index) = names.iter().position(|n| n.eq_ignore_ascii_case(cover)) else {
            continue;
        };
        let target = dir.join(cover);
        if exists(&target) || exists(&part_of(&target)) {
            continue;
        }
        let mut entry = archive.by_index(index).map_err(|_| invalid())?;
        land(&mut entry, &target, rollback)?;
        drop(entry);
        if !tick() {
            return Err(SourceError::Cancelled);
        }
    }
    Ok(landed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(number: u32, title: &str) -> TrackInfo {
        TrackInfo {
            title: title.into(),
            number,
            duration: None,
        }
    }

    #[test]
    fn rollback_undoes_on_panic_and_keeps_on_commit() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("a").join("b");
        let caught = std::panic::catch_unwind(|| {
            let mut rb = Rollback::prepare(&dir).unwrap();
            let f = dir.join("x.flac");
            rb.track(&f);
            std::fs::write(&f, b"x").unwrap();
            panic!("en plein téléchargement");
        });
        assert!(caught.is_err());
        assert!(!root.path().join("a").exists());
        let mut rb = Rollback::prepare(&dir).unwrap();
        rb.track(&dir.join("y.flac"));
        std::fs::write(dir.join("y.flac"), b"y").unwrap();
        rb.commit();
        assert!(dir.join("y.flac").exists());
    }

    #[test]
    fn entry_names_are_checked() {
        for bad in [
            "",
            "..",
            "../x.flac",
            "a/b.flac",
            "/x.flac",
            "C:x.flac",
            "a\\b.flac",
        ] {
            assert!(!entry_is_safe(bad), "{bad}");
        }
        for ok in ["x.flac", "A - B - 01 Wait....flac", "cover.jpg"] {
            assert!(entry_is_safe(ok), "{ok}");
        }
    }

    #[test]
    fn number_is_read_after_the_last_dash() {
        assert_eq!(
            entry_number("A - B - C - 07 Song - Live.flac"),
            Some((7, "Song - Live"))
        );
        assert_eq!(entry_number("A - B - 12 Song.mp3"), Some((12, "Song")));
        assert_eq!(entry_number("Song.mp3"), None);
    }

    #[test]
    fn assign_falls_back_to_order_then_sequence() {
        let tracks = [info(1, "a"), info(2, "b")];
        let named = [
            "X - Y - 02 b.flac".to_string(),
            "X - Y - 01 a.flac".to_string(),
        ];
        assert_eq!(assign(&named, &tracks), vec![2, 1]);
        let plain = ["z.flac".to_string(), "y.flac".to_string()];
        assert_eq!(assign(&plain, &tracks), vec![2, 1]);
        let three = ["c.flac".into(), "a.flac".into(), "b.flac".into()];
        assert_eq!(assign(&three, &tracks), vec![3, 1, 2]);
    }
}
