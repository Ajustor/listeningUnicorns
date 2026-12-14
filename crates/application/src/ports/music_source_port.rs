use domain::entities::source::{RemoteAlbum, RemoteArtist, RemoteRef, RemoteTrack, SearchResults};
use domain::errors::SourceError;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Flux audio ouvert sur une source distante.
pub struct StreamBody {
    pub reader: Box<dyn Read + Send>,
    /// Taille du fichier entier (pas seulement de ce qui reste à lire), si connue.
    pub total: Option<u64>,
    /// Extension du fichier d'après le type de contenu (`mp3`, `flac`…).
    pub ext: String,
}

/// Accès à une source de musique distante (ex. un serveur Subsonic).
pub trait MusicSourcePort: Send + Sync {
    fn ping(&self) -> Result<(), SourceError>;
    fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError>;
    fn artist_albums(&self, artist: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError>;
    fn album_tracks(&self, album: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError>;
    fn search(&self, q: &str) -> Result<SearchResults, SourceError>;
    fn cover(&self, cover: &str, size: u32) -> Result<Vec<u8>, SourceError>;
    /// Télécharge une piste dans `out`. `progress` reçoit (octets reçus, total connu) ;
    /// s'il renvoie `false`, le téléchargement s'arrête avec `SourceError::Cancelled`.
    fn download(
        &self,
        track: &RemoteRef,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<(), SourceError>;

    /// Tous les titres de la source ; `progress` reçoit le nombre de titres lus jusque-là.
    /// La moindre erreur rend `Err`, sans résultat partiel.
    fn catalog(&self, _progress: &mut dyn FnMut(usize)) -> Result<Vec<RemoteTrack>, SourceError> {
        Ok(Vec::new())
    }

    /// Ouvre la lecture d'un titre à partir de l'octet `from`.
    fn open_stream(&self, _track: &RemoteRef, _from: u64) -> Result<StreamBody, SourceError> {
        Err(SourceError::NotFound)
    }

    /// Albums mis en avant par la source (« Populaires ») ; vide si elle n'en propose pas.
    fn featured(&self) -> Result<Vec<RemoteAlbum>, SourceError> {
        Ok(Vec::new())
    }

    /// Vrai si la source ne vend que des albums entiers (pas de titre isolé).
    fn whole_albums(&self) -> bool {
        false
    }

    /// Album auquel appartient une piste, si la source le sait.
    fn album_of(&self, _track: &RemoteRef) -> Option<RemoteAlbum> {
        None
    }

    /// Télécharge un album entier dans `dir` et renvoie les chemins finaux de ses titres.
    /// Contrat : n'écrire que dans `dir` ; ignorer les titres de `skip` ; si une erreur
    /// survient ou si `progress` renvoie `false` (`SourceError::Cancelled`), laisser `dir`
    /// dans l'état d'avant l'appel.
    fn download_album(
        &self,
        _album: &RemoteRef,
        _dir: &Path,
        _skip: &HashSet<RemoteRef>,
        _progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<Vec<(RemoteRef, PathBuf)>, SourceError> {
        Err(SourceError::NotFound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::source::SourceId;

    struct Minimal;

    impl MusicSourcePort for Minimal {
        fn ping(&self) -> Result<(), SourceError> {
            Ok(())
        }
        fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError> {
            Ok(vec![])
        }
        fn artist_albums(&self, _: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError> {
            Ok(vec![])
        }
        fn album_tracks(&self, _: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError> {
            Ok(vec![])
        }
        fn search(&self, _: &str) -> Result<SearchResults, SourceError> {
            Err(SourceError::NotFound)
        }
        fn cover(&self, _: &str, _: u32) -> Result<Vec<u8>, SourceError> {
            Ok(vec![])
        }
        fn download(
            &self,
            _: &RemoteRef,
            _: &mut dyn Write,
            _: &mut dyn FnMut(u64, Option<u64>) -> bool,
        ) -> Result<(), SourceError> {
            Ok(())
        }
    }

    #[test]
    fn default_port_is_not_whole_albums() {
        let port = Minimal;
        let r = RemoteRef {
            source: SourceId::new(),
            item: "a1".into(),
        };
        assert!(!port.whole_albums());
        assert_eq!(port.featured(), Ok(vec![]));
        assert_eq!(port.album_of(&r), None);
        let res = port.download_album(&r, Path::new("/x"), &HashSet::new(), &mut |_, _| true);
        assert_eq!(res, Err(SourceError::NotFound));
    }
}
