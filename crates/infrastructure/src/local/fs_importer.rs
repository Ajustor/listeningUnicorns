use application::ports::file_import_port::FileImportPort;
use domain::errors::DomainError;
use std::path::{Path, PathBuf};

pub struct FsImporter;

impl FsImporter {
    pub fn new() -> Self {
        Self
    }
}

impl Default for FsImporter {
    fn default() -> Self {
        Self::new()
    }
}

impl FileImportPort for FsImporter {
    fn ensure_dir(&self, dir: &Path) -> Result<(), DomainError> {
        std::fs::create_dir_all(dir).map_err(|e| DomainError::Io(e.to_string()))
    }

    fn copy_file(&self, from: &Path, to: &Path) -> Result<(), DomainError> {
        std::fs::copy(from, to)
            .map(|_| ())
            .map_err(|e| DomainError::Io(e.to_string()))
    }

    fn path_exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn read_to_string(&self, path: &Path) -> Result<String, DomainError> {
        std::fs::read_to_string(path).map_err(|e| DomainError::Io(e.to_string()))
    }

    fn find_cover_in(&self, dir: &Path) -> Option<PathBuf> {
        crate::local::artwork_provider::find_cover_file(dir)
    }
}
