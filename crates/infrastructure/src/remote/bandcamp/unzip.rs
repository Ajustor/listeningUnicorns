//! Pose des fichiers d'un achat Bandcamp dans le dossier de l'album : extraction de
//! l'archive, choix des noms, et retour à l'état d'avant l'appel en cas d'échec.

use super::parse::TrackInfo;
use application::offline_path::sanitize;
use domain::errors::SourceError;
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

/// Extensions audio reconnues dans une archive (table des formats, plus aif et aac).
pub(super) const AUDIO: [&str; 8] = ["flac", "mp3", "m4a", "ogg", "wav", "aiff", "aif", "aac"];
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

/// Erreur d'écriture : la nature seule, jamais le chemin.
fn write_err(e: std::io::Error) -> SourceError {
    SourceError::Io(e.kind().to_string())
}

/// Crée `part` sans jamais écraser un fichier existant ; noté dans `rollback` une fois
/// créé. `Ok(None)` si le nom vient d'être pris.
fn create_new(part: &Path, rollback: &mut Rollback) -> Result<Option<File>, SourceError> {
    match OpenOptions::new().write(true).create_new(true).open(part) {
        Ok(f) => {
            rollback.track(part);
            Ok(Some(f))
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(None),
        Err(e) => Err(write_err(e)),
    }
}

/// Premier nom libre `dir/<stem>[ (n)].<ext>` et son `.part`, créé (vide) et noté.
pub(super) fn create_free(
    dir: &Path,
    stem: &str,
    ext: &str,
    rollback: &mut Rollback,
) -> Result<(PathBuf, PathBuf, File), SourceError> {
    loop {
        let target = free_name(dir, stem, ext);
        let part = part_of(&target);
        if let Some(f) = create_new(&part, rollback)? {
            return Ok((target, part, f));
        }
    }
}

/// Recopie une entrée d'archive : une lecture ratée est une archive invalide, une
/// écriture ratée une erreur d'écriture.
fn copy_entry(src: &mut dyn Read, out: &mut dyn Write) -> Result<(), SourceError> {
    let mut buf = vec![0; 64 * 1024];
    loop {
        let n = match src.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err(invalid()),
        };
        out.write_all(&buf[..n]).map_err(write_err)?;
    }
}

/// Écrit `src` dans le `.part` déjà créé, puis le renomme vers `target` (noté).
fn land(
    src: &mut dyn Read,
    file: File,
    part: &Path,
    target: &Path,
    rollback: &mut Rollback,
) -> Result<(), SourceError> {
    let mut out = BufWriter::new(file);
    copy_entry(src, &mut out)?;
    out.flush().map_err(write_err)?;
    drop(out);
    rename_into(part, target, rollback)
}

/// Renomme un fichier temporaire déjà noté vers son nom final.
pub(super) fn rename_into(
    tmp: &Path,
    final_path: &Path,
    rollback: &mut Rollback,
) -> Result<(), SourceError> {
    rollback.track(final_path);
    std::fs::rename(tmp, final_path).map_err(write_err)
}

/// Nom d'entrée sûr : un nom de fichier simple, sans séparateur (donc sans préfixe
/// absolu) ni `..`. Les points à l'intérieur d'un titre (`Wait....flac`) restent
/// permis : sans séparateur, seul un nom égal à `..` remonterait d'un dossier. Les noms
/// d'entrée ne deviennent jamais des chemins (titres passés par `sanitize`).
pub(super) fn entry_is_safe(name: &str) -> bool {
    !(name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']))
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

/// Numéro de titre de chaque entrée audio (même ordre que `audio`).
/// 1. Une entrée dont le numéro (nom Bandcamp) est dans la liste des titres, et qu'aucune
///    autre entrée ne porte, prend ce numéro.
/// 2. Les autres (ordre alphabétique) prennent les titres restants quand leur nombre est
///    le même ; sinon leur propre numéro s'il est libre, ou le premier numéro libre après
///    le dernier titre. Jamais un numéro déjà pris.
pub(super) fn assign(audio: &[String], tracks: &[TrackInfo]) -> Vec<u32> {
    let parsed: Vec<Option<u32>> = audio
        .iter()
        .map(|a| entry_number(a).map(|(n, _)| n))
        .collect();
    let known = |n: u32| tracks.is_empty() || tracks.iter().any(|t| t.number == n);
    let unique = |n: u32| parsed.iter().filter(|p| **p == Some(n)).count() == 1;
    let mut out: Vec<Option<u32>> = parsed
        .iter()
        .map(|p| p.filter(|n| known(*n) && unique(*n)))
        .collect();
    let mut used: HashSet<u32> = out.iter().flatten().copied().collect();
    let mut left: Vec<usize> = (0..audio.len()).filter(|i| out[*i].is_none()).collect();
    left.sort_by(|a, b| audio[*a].cmp(&audio[*b]));
    let mut free: Vec<u32> = tracks
        .iter()
        .map(|t| t.number)
        .filter(|n| !used.contains(n))
        .collect();
    free.sort_unstable();
    free.dedup();
    if !left.is_empty() && left.len() == free.len() {
        for (i, n) in left.into_iter().zip(free) {
            out[i] = Some(n);
        }
    } else {
        let mut next = tracks.iter().map(|t| t.number).max().unwrap_or(0);
        for i in left {
            let n = match parsed[i].filter(|n| !used.contains(n)) {
                Some(n) => n,
                None => {
                    next += 1;
                    while used.contains(&next) {
                        next += 1;
                    }
                    next
                }
            };
            used.insert(n);
            out[i] = Some(n);
        }
    }
    out.into_iter().map(|n| n.unwrap_or_default()).collect()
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
        let (target, part, file) = create_free(dir, &stem, &ext, rollback)?;
        let mut entry = archive.by_index(index).map_err(|_| invalid())?;
        land(&mut entry, file, &part, &target, rollback)?;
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
        if exists(&target) {
            continue;
        }
        let part = part_of(&target);
        let Some(file) = create_new(&part, rollback)? else {
            continue;
        };
        let mut entry = archive.by_index(index).map_err(|_| invalid())?;
        land(&mut entry, file, &part, &target, rollback)?;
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
            ".",
            "..",
            "../x.flac",
            "a/b.flac",
            "/x.flac",
            "\\x.flac",
            "a\\b.flac",
        ] {
            assert!(!entry_is_safe(bad), "{bad}");
        }
        // `:` n'est pas un chemin ici : le nom ne sert jamais tel quel
        for ok in ["x.flac", "A - B - 01 Wait....flac", "cover.jpg", "C:x.flac"] {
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
        // trop d'entrées sans numéro : après le dernier titre, jamais un numéro pris
        let three = ["c.flac".into(), "a.flac".into(), "b.flac".into()];
        assert_eq!(assign(&three, &tracks), vec![5, 3, 4]);
        // un doublon ne fait pas tomber les autres
        let dup = [
            "X - Y - 01 a.flac".to_string(),
            "X - Y - 02 b.flac".to_string(),
            "X - Y - 02 b (alt).flac".to_string(),
        ];
        assert_eq!(assign(&dup, &tracks), vec![1, 3, 2]);
    }

    #[test]
    fn bonus_entry_keeps_its_number_and_title() {
        let tracks: Vec<_> = (1..=10).map(|n| info(n, &format!("Track {n}"))).collect();
        let root = tempfile::tempdir().unwrap();
        let zip_path = root.path().join("a.zip");
        let mut w = zip::ZipWriter::new(File::create(&zip_path).unwrap());
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for n in (1..=11).rev() {
            let title = if n == 11 {
                "Bonus: Live".into()
            } else {
                format!("T{n}")
            };
            w.start_file(format!("Art - Alb - {n:02} {title}.flac"), opts)
                .unwrap();
            w.write_all(format!("#{n}").as_bytes()).unwrap();
        }
        w.finish().unwrap();
        let dir = root.path().join("out");
        let mut rb = Rollback::prepare(&dir).unwrap();
        let landed = extract(&zip_path, &dir, &tracks, &|_| false, &mut rb, &mut || true).unwrap();
        rb.commit();
        assert_eq!(landed.len(), 11);
        for (n, path) in &landed {
            assert_eq!(std::fs::read(path).unwrap(), format!("#{n}").as_bytes());
        }
        assert_eq!(landed[2], (3, dir.join("03 - Track 3.flac")));
        assert_eq!(landed[10], (11, dir.join("11 - Bonus_ Live.flac")));
    }
}
