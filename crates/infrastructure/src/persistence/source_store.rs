use domain::entities::source::{Source, SourceId};
use domain::errors::DomainError;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const SOURCES_FILE: &str = "sources.json";
const SECRETS_DIR: &str = "secrets";

fn io_err(e: std::io::Error) -> DomainError {
    DomainError::Io(e.to_string())
}

/// Stockage des sources (`sources.json`, sans secret) et des mots de passe (`secrets/<uuid>`).
/// `dir` est le dossier de configuration de l'app. Les écritures passent par un `.tmp` puis un renommage.
/// Sans dossier (`in_memory`), sources et mots de passe restent en mémoire.
pub struct SourceStore {
    dir: Option<PathBuf>,
    sources: Vec<Source>,
    /// Mots de passe d'un magasin en mémoire seulement.
    memory_secrets: HashMap<SourceId, String>,
}

// Implémentation manuelle : les mots de passe en mémoire ne doivent jamais être affichés.
impl std::fmt::Debug for SourceStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceStore")
            .field("dir", &self.dir)
            .field("sources", &self.sources)
            .finish_non_exhaustive()
    }
}

impl SourceStore {
    /// Charge les sources depuis `dir/sources.json`. Un fichier absent ou invalide donne une liste vide.
    pub fn load(dir: PathBuf) -> Self {
        let sources = fs::read_to_string(dir.join(SOURCES_FILE))
            .ok()
            .and_then(|text| serde_json::from_str::<Vec<Source>>(&text).ok())
            .unwrap_or_default();
        Self {
            dir: Some(dir),
            sources,
            memory_secrets: HashMap::new(),
        }
    }

    /// Magasin sans fichier : rien n'est écrit sur le disque.
    pub fn in_memory() -> Self {
        Self {
            dir: None,
            sources: Vec::new(),
            memory_secrets: HashMap::new(),
        }
    }

    /// Les sources sont-elles enregistrées sur le disque ?
    pub fn is_persistent(&self) -> bool {
        self.dir.is_some()
    }

    pub fn sources(&self) -> &[Source] {
        &self.sources
    }

    /// Ajoute une source et son mot de passe. Refuse un identifiant déjà connu.
    pub fn add(&mut self, s: Source, secret: &str) -> Result<(), DomainError> {
        if self.sources.iter().any(|known| known.id == s.id) {
            return Err(DomainError::Storage(format!(
                "source déjà enregistrée : {}",
                s.id
            )));
        }
        self.write_secret(&s.id, secret)?;
        self.sources.push(s);
        if let Err(e) = self.save_sources() {
            let id = self.sources.pop().map(|s| s.id);
            if let Some(id) = id {
                let _ = self.delete_secret(&id);
            }
            return Err(e);
        }
        Ok(())
    }

    /// Met à jour une source. `secret: None` conserve le mot de passe existant.
    /// Un identifiant inconnu donne une erreur.
    pub fn update(&mut self, s: Source, secret: Option<&str>) -> Result<(), DomainError> {
        let idx = self.position(&s.id)?;
        if let Some(secret) = secret {
            self.write_secret(&s.id, secret)?;
        }
        let old = std::mem::replace(&mut self.sources[idx], s);
        if let Err(e) = self.save_sources() {
            self.sources[idx] = old;
            return Err(e);
        }
        Ok(())
    }

    /// Supprime une source et son mot de passe. Un identifiant inconnu ne fait rien (Ok).
    pub fn remove(&mut self, id: &SourceId) -> Result<(), DomainError> {
        let Some(idx) = self.sources.iter().position(|s| &s.id == id) else {
            return Ok(());
        };
        let old = self.sources.remove(idx);
        if let Err(e) = self.save_sources() {
            self.sources.insert(idx, old);
            return Err(e);
        }
        self.delete_secret(id)
    }

    /// Mot de passe de la source `id`, s'il existe. Ne jamais l'afficher ni le journaliser.
    pub fn secret(&self, id: &SourceId) -> Option<String> {
        match &self.dir {
            Some(dir) => fs::read_to_string(secret_path(dir, id)).ok(),
            None => self.memory_secrets.get(id).cloned(),
        }
    }

    fn position(&self, id: &SourceId) -> Result<usize, DomainError> {
        self.sources
            .iter()
            .position(|s| &s.id == id)
            .ok_or_else(|| DomainError::NotFound(format!("source {id}")))
    }

    /// Écrit le secret dans `secrets/<uuid>.tmp` (0600), puis le renomme.
    fn write_secret(&mut self, id: &SourceId, secret: &str) -> Result<(), DomainError> {
        let Some(base) = &self.dir else {
            self.memory_secrets.insert(id.clone(), secret.to_string());
            return Ok(());
        };
        let dir = base.join(SECRETS_DIR);
        fs::create_dir_all(&dir).map_err(io_err)?;
        restrict_dir(&dir)?;

        let path = secret_path(base, id);
        let mut tmp = path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let _ = fs::remove_file(&tmp);

        let mut file = create_private(&tmp).map_err(io_err)?;
        let written = file
            .write_all(secret.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(e) = written {
            let _ = fs::remove_file(&tmp);
            return Err(io_err(e));
        }
        fs::rename(&tmp, &path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            io_err(e)
        })
    }

    fn delete_secret(&mut self, id: &SourceId) -> Result<(), DomainError> {
        let Some(dir) = &self.dir else {
            self.memory_secrets.remove(id);
            return Ok(());
        };
        match fs::remove_file(secret_path(dir, id)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err(e)),
        }
    }

    /// Écrit `sources.json` (sans secret) dans `<file>.tmp` puis le renomme.
    fn save_sources(&self) -> Result<(), DomainError> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        fs::create_dir_all(dir).map_err(io_err)?;
        let json = serde_json::to_string_pretty(&self.sources)
            .map_err(|e| DomainError::Io(e.to_string()))?;
        let file = dir.join(SOURCES_FILE);
        let tmp = dir.join(format!("{SOURCES_FILE}.tmp"));
        fs::write(&tmp, json).map_err(io_err)?;
        fs::rename(&tmp, &file).map_err(io_err)
    }
}

/// Chemin du secret, indexé par l'UUID complet (et non la forme courte d'affichage).
fn secret_path(dir: &Path, id: &SourceId) -> PathBuf {
    dir.join(SECRETS_DIR).join(id.0.hyphenated().to_string())
}

/// Crée un fichier neuf (refuse s'il existe) en 0600 sous Unix.
fn create_private(path: &Path) -> std::io::Result<fs::File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// Dossier des secrets en 0700 sous Unix.
fn restrict_dir(dir: &Path) -> Result<(), DomainError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(io_err)?;
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::source::SourceKind;

    const PASSWORD: &str = "s3cret-pw-XYZ";

    fn source(name: &str) -> Source {
        Source {
            id: SourceId::new(),
            kind: SourceKind::Subsonic,
            name: name.to_string(),
            base_url: "https://music.example.test".to_string(),
            user: "alice".to_string(),
            format: None,
        }
    }

    #[test]
    fn add_then_reload_keeps_sources() {
        let dir = tempfile::tempdir().unwrap();
        let s = source("Maison");
        let mut store = SourceStore::load(dir.path().to_path_buf());
        store.add(s.clone(), PASSWORD).unwrap();

        let reloaded = SourceStore::load(dir.path().to_path_buf());
        assert_eq!(reloaded.sources(), std::slice::from_ref(&s));
        assert_eq!(reloaded.secret(&s.id).as_deref(), Some(PASSWORD));
    }

    #[test]
    fn secret_never_written_to_sources_json() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = SourceStore::load(dir.path().to_path_buf());
        store.add(source("Maison"), PASSWORD).unwrap();

        let json = std::fs::read_to_string(dir.path().join("sources.json")).unwrap();
        assert!(!json.contains(PASSWORD));
    }

    #[cfg(unix)]
    #[test]
    fn secret_file_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let s = source("Maison");
        let mut store = SourceStore::load(dir.path().to_path_buf());
        store.add(s.clone(), PASSWORD).unwrap();

        let path = dir
            .path()
            .join("secrets")
            .join(s.id.0.hyphenated().to_string());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let dir_mode = std::fs::metadata(dir.path().join("secrets"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(dir_mode & 0o777, 0o700);
    }

    #[test]
    fn remove_deletes_secret() {
        let dir = tempfile::tempdir().unwrap();
        let s = source("Maison");
        let mut store = SourceStore::load(dir.path().to_path_buf());
        store.add(s.clone(), PASSWORD).unwrap();
        store.remove(&s.id).unwrap();

        assert!(store.sources().is_empty());
        assert_eq!(store.secret(&s.id), None);
        let reloaded = SourceStore::load(dir.path().to_path_buf());
        assert!(reloaded.sources().is_empty());
    }

    #[test]
    fn remove_unknown_id_is_ok() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = SourceStore::load(dir.path().to_path_buf());
        assert!(store.remove(&SourceId::new()).is_ok());
    }

    #[test]
    fn update_without_secret_keeps_password() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = source("Maison");
        let mut store = SourceStore::load(dir.path().to_path_buf());
        store.add(s.clone(), PASSWORD).unwrap();

        s.name = "Bureau".to_string();
        store.update(s.clone(), None).unwrap();

        let reloaded = SourceStore::load(dir.path().to_path_buf());
        assert_eq!(reloaded.sources()[0].name, "Bureau");
        assert_eq!(reloaded.secret(&s.id).as_deref(), Some(PASSWORD));
    }

    #[test]
    fn update_with_secret_replaces_password() {
        let dir = tempfile::tempdir().unwrap();
        let s = source("Maison");
        let mut store = SourceStore::load(dir.path().to_path_buf());
        store.add(s.clone(), PASSWORD).unwrap();

        store.update(s.clone(), Some("nouveau-mdp")).unwrap();
        assert_eq!(store.secret(&s.id).as_deref(), Some("nouveau-mdp"));
    }

    #[test]
    fn update_unknown_id_is_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = SourceStore::load(dir.path().to_path_buf());
        assert!(store.update(source("Fantôme"), Some(PASSWORD)).is_err());
        assert!(store.sources().is_empty());
    }

    #[test]
    fn in_memory_store_keeps_sources_and_secrets_without_disk() {
        let s = source("Maison");
        let mut store = SourceStore::in_memory();
        store.add(s.clone(), PASSWORD).unwrap();
        assert_eq!(store.secret(&s.id).as_deref(), Some(PASSWORD));
        store.update(s.clone(), Some("autre")).unwrap();
        assert_eq!(store.secret(&s.id).as_deref(), Some("autre"));
        assert!(!store.is_persistent());
        store.remove(&s.id).unwrap();
        assert!(store.sources().is_empty());
        assert_eq!(store.secret(&s.id), None);
        // Rien n'est écrit dans le dossier courant.
        assert!(!Path::new(SOURCES_FILE).exists());
    }

    #[test]
    fn corrupt_sources_json_loads_empty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("sources.json"), "{ pas du json").unwrap();
        let store = SourceStore::load(dir.path().to_path_buf());
        assert!(store.sources().is_empty());
    }
}
