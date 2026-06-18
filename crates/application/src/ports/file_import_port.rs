use domain::errors::DomainError;
use std::path::{Path, PathBuf};

/// Opérations de système de fichiers nécessaires à l'import (isolées derrière un port).
pub trait FileImportPort: Send + Sync {
    fn ensure_dir(&self, dir: &Path) -> Result<(), DomainError>;
    fn copy_file(&self, from: &Path, to: &Path) -> Result<(), DomainError>;
    fn path_exists(&self, path: &Path) -> bool;
    fn read_to_string(&self, path: &Path) -> Result<String, DomainError>;
    /// Cherche une pochette « voisine » dans `dir` (cover/folder/front .jpg/.png).
    fn find_cover_in(&self, dir: &Path) -> Option<PathBuf>;
}
