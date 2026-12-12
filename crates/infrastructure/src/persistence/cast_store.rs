//! Identité de l'appareil et accords (jetons) du cast entre appareils.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Identité stable de cet appareil, créée au premier lancement.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub id: String,
    pub name: String,
}

impl DeviceIdentity {
    /// Lit `device.json` dans `dir`, ou le crée (UUID v4, `default_name`).
    pub fn load_or_create(dir: &Path, default_name: &str) -> DeviceIdentity {
        let file = dir.join("device.json");
        if let Some(found) = fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str::<DeviceIdentity>(&t).ok())
            .filter(|i| !i.id.is_empty())
        {
            return found;
        }
        let identity = DeviceIdentity {
            id: uuid::Uuid::new_v4().to_string(),
            name: default_name.to_string(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&identity) {
            let _ = write_atomic(&file, &json);
        }
        identity
    }

    /// Comme [`load_or_create`](Self::load_or_create), mais un nom `real`
    /// (donné par le système) remplace le nom enregistré s'il a changé ;
    /// un nom de repli ne sert qu'à la création. L'`id` ne change jamais.
    pub fn load_named(dir: &Path, name: &str, real: bool) -> DeviceIdentity {
        let mut identity = Self::load_or_create(dir, name);
        if real && !name.is_empty() && identity.name != name {
            identity.name = name.to_string();
            if let Ok(json) = serde_json::to_string_pretty(&identity) {
                let _ = write_atomic(&dir.join("device.json"), &json);
            }
        }
        identity
    }
}

/// Un appareil de confiance et son jeton.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrustedDevice {
    pub id: String,
    pub name: String,
    pub token: String,
}

/// Accords persistants (`cast-trusted.json` et `cast-paired.json`).
#[derive(Debug)]
pub struct TrustStore {
    file: PathBuf,
    entries: BTreeMap<String, TrustedDevice>,
}

impl TrustStore {
    /// Charge le fichier ; absent ou invalide donne un magasin vide.
    pub fn load(path: PathBuf) -> TrustStore {
        let entries = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<TrustedDevice>>(&t).ok())
            .map(|l| l.into_iter().map(|d| (d.id.clone(), d)).collect())
            .unwrap_or_default();
        TrustStore {
            file: path,
            entries,
        }
    }

    pub fn get(&self, id: &str) -> Option<&TrustedDevice> {
        self.entries.get(id)
    }

    pub fn insert(&mut self, id: String, name: String, token: String) {
        self.entries
            .insert(id.clone(), TrustedDevice { id, name, token });
    }

    pub fn remove(&mut self, id: &str) {
        self.entries.remove(id);
    }

    pub fn list(&self) -> Vec<TrustedDevice> {
        self.entries.values().cloned().collect()
    }

    /// Écriture atomique : fichier temporaire puis renommage.
    pub fn save(&self) -> io::Result<()> {
        let json = serde_json::to_string_pretty(&self.list()).map_err(io::Error::other)?;
        write_atomic(&self.file, &json)
    }
}

fn write_atomic(file: &Path, content: &str) -> io::Result<()> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, content)?;
    fs::rename(&tmp, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_created_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let a = DeviceIdentity::load_or_create(dir.path(), "Salon");
        let b = DeviceIdentity::load_or_create(dir.path(), "Autre");
        assert_eq!(a.name, "Salon");
        assert_eq!(a.id, b.id);
        assert_eq!(b.name, "Salon");
        assert!(!a.id.is_empty());
    }

    #[test]
    fn real_name_replaces_the_stored_one_fallback_never_does() {
        let dir = tempfile::tempdir().unwrap();
        let first = DeviceIdentity::load_named(dir.path(), "Fairphone 5", true);
        // A fallback (activity not attached yet) never overwrites a real name.
        let fallback = DeviceIdentity::load_named(dir.path(), "Android", false);
        assert_eq!(fallback.name, "Fairphone 5");
        // The user renamed the device: the new name is kept, the id too.
        let renamed = DeviceIdentity::load_named(dir.path(), "Téléphone d'Alex", true);
        assert_eq!(renamed.name, "Téléphone d'Alex");
        assert_eq!(renamed.id, first.id);
        let again = DeviceIdentity::load_or_create(dir.path(), "Autre");
        assert_eq!(again.name, "Téléphone d'Alex", "the new name is saved");
        assert_eq!(again.id, first.id);
    }

    #[test]
    fn fallback_name_is_used_only_at_creation() {
        let dir = tempfile::tempdir().unwrap();
        let first = DeviceIdentity::load_named(dir.path(), "Android", false);
        assert_eq!(first.name, "Android");
        let real = DeviceIdentity::load_named(dir.path(), "Fairphone 5", true);
        assert_eq!(real.name, "Fairphone 5");
        assert_eq!(real.id, first.id);
    }

    #[test]
    fn trust_store_round_trips_and_removes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("cast-trusted.json");
        let mut s = TrustStore::load(path.clone());
        assert!(s.list().is_empty());
        s.insert("a".into(), "Salon".into(), "tok".into());
        s.save().unwrap();
        let mut r = TrustStore::load(path);
        assert_eq!(r.get("a").unwrap().token, "tok");
        assert_eq!(r.list().len(), 1);
        r.remove("a");
        assert!(r.get("a").is_none());
    }

    #[test]
    fn garbage_trust_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.json");
        std::fs::write(&path, "{ pas du json").unwrap();
        assert!(TrustStore::load(path).list().is_empty());
    }
}
