use domain::entities::track::{Track, TrackId, TrackOverride, TrackSource};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use rusqlite::{params, Connection};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use uuid::Uuid;

/// Persistent SQLite-backed repository — usable across threads via internal Mutex.
pub struct SqliteTrackRepository {
    conn: Mutex<Connection>,
}

impl SqliteTrackRepository {
    pub fn open(db_path: &std::path::Path) -> Result<Self, DomainError> {
        let conn = Connection::open(db_path).map_err(|e| DomainError::Storage(e.to_string()))?;
        let repo = Self { conn: Mutex::new(conn) };
        repo.init_schema()?;
        Ok(repo)
    }

    pub fn open_in_memory() -> Result<Self, DomainError> {
        let conn =
            Connection::open_in_memory().map_err(|e| DomainError::Storage(e.to_string()))?;
        let repo = Self { conn: Mutex::new(conn) };
        repo.init_schema()?;
        Ok(repo)
    }

    fn init_schema(&self) -> Result<(), DomainError> {
        self.conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS tracks (
                    id           TEXT PRIMARY KEY,
                    title        TEXT NOT NULL,
                    artist       TEXT NOT NULL,
                    album        TEXT NOT NULL,
                    path         TEXT NOT NULL,
                    duration_ms  INTEGER,
                    track_number INTEGER,
                    year         INTEGER,
                    genre        TEXT,
                    has_artwork  INTEGER NOT NULL DEFAULT 0
                );
                CREATE INDEX IF NOT EXISTS idx_tracks_artist ON tracks(artist);
                CREATE INDEX IF NOT EXISTS idx_tracks_album  ON tracks(album);
                CREATE TABLE IF NOT EXISTS overrides (
                    track_id     TEXT PRIMARY KEY,
                    title        TEXT,
                    artist       TEXT,
                    album        TEXT,
                    track_number INTEGER,
                    year         INTEGER,
                    genre        TEXT
                );
                CREATE TABLE IF NOT EXISTS excluded (
                    track_id TEXT PRIMARY KEY
                );",
            )
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        // Migration idempotente pour bases pré-existantes ; échoue si déjà présente => ignoré.
        let _ = self
            .conn
            .lock()
            .unwrap()
            .execute("ALTER TABLE tracks ADD COLUMN has_artwork INTEGER NOT NULL DEFAULT 0", []);
        Ok(())
    }

    fn row_to_track(row: &rusqlite::Row) -> rusqlite::Result<Track> {
        let id_str: String = row.get(0)?;
        let uuid = Uuid::parse_str(&id_str).unwrap_or_else(|_| Uuid::new_v4());
        let path_str: String = row.get(4)?;
        let duration_ms: Option<u64> = row.get(5)?;
        let has_artwork: i64 = row.get(9)?;
        Ok(Track {
            id: TrackId(uuid),
            title: row.get(1)?,
            artist: row.get(2)?,
            album: row.get(3)?,
            source: TrackSource::Local(PathBuf::from(&path_str)),
            path: PathBuf::from(path_str),
            duration: duration_ms.map(Duration::from_millis),
            track_number: row.get(6)?,
            year: row.get(7)?,
            genre: row.get(8)?,
            has_artwork: has_artwork != 0,
        })
    }
}

impl TrackRepository for SqliteTrackRepository {
    fn find_by_id(&self, id: &TrackId) -> Result<Option<Track>, DomainError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT t.id,
                        COALESCE(o.title,  t.title),
                        COALESCE(o.artist, t.artist),
                        COALESCE(o.album,  t.album),
                        t.path, t.duration_ms,
                        COALESCE(o.track_number, t.track_number),
                        COALESCE(o.year,   t.year),
                        COALESCE(o.genre,  t.genre),
                        t.has_artwork
                 FROM tracks t LEFT JOIN overrides o ON o.track_id = t.id
                 WHERE t.id = ?1 AND t.id NOT IN (SELECT track_id FROM excluded)",
            )
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query_map(params![id.0.to_string()], Self::row_to_track)
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        rows.next()
            .transpose()
            .map_err(|e| DomainError::Storage(e.to_string()))
    }

    fn find_all(&self) -> Result<Vec<Track>, DomainError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT t.id,
                        COALESCE(o.title,  t.title),
                        COALESCE(o.artist, t.artist),
                        COALESCE(o.album,  t.album),
                        t.path, t.duration_ms,
                        COALESCE(o.track_number, t.track_number),
                        COALESCE(o.year,   t.year),
                        COALESCE(o.genre,  t.genre),
                        t.has_artwork
                 FROM tracks t LEFT JOIN overrides o ON o.track_id = t.id
                 WHERE t.id NOT IN (SELECT track_id FROM excluded)
                 ORDER BY COALESCE(o.artist,t.artist), COALESCE(o.album,t.album), COALESCE(o.track_number,t.track_number), COALESCE(o.title,t.title)",
            )
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        let tracks: rusqlite::Result<Vec<Track>> = stmt
            .query_map([], Self::row_to_track)
            .map_err(|e| DomainError::Storage(e.to_string()))?
            .collect();
        tracks.map_err(|e| DomainError::Storage(e.to_string()))
    }

    fn search(&self, query: &str) -> Result<Vec<Track>, DomainError> {
        let pattern = format!("%{}%", query.to_lowercase());
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT t.id,
                        COALESCE(o.title,  t.title),
                        COALESCE(o.artist, t.artist),
                        COALESCE(o.album,  t.album),
                        t.path, t.duration_ms,
                        COALESCE(o.track_number, t.track_number),
                        COALESCE(o.year,   t.year),
                        COALESCE(o.genre,  t.genre),
                        t.has_artwork
                 FROM tracks t LEFT JOIN overrides o ON o.track_id = t.id
                 WHERE (lower(COALESCE(o.title,t.title)) LIKE ?1 OR lower(COALESCE(o.artist,t.artist)) LIKE ?1 OR lower(COALESCE(o.album,t.album)) LIKE ?1)
                       AND t.id NOT IN (SELECT track_id FROM excluded)
                 ORDER BY COALESCE(o.title,t.title)",
            )
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        let tracks: rusqlite::Result<Vec<Track>> = stmt
            .query_map(params![pattern], Self::row_to_track)
            .map_err(|e| DomainError::Storage(e.to_string()))?
            .collect();
        tracks.map_err(|e| DomainError::Storage(e.to_string()))
    }

    fn save(&mut self, track: Track) -> Result<(), DomainError> {
        self.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO tracks
                 (id, title, artist, album, path, duration_ms, track_number, year, genre, has_artwork)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    track.id.0.to_string(),
                    track.title,
                    track.artist,
                    track.album,
                    track.path.to_string_lossy().to_string(),
                    track.duration.map(|d| d.as_millis() as u64),
                    track.track_number,
                    track.year,
                    track.genre,
                    track.has_artwork,
                ],
            )
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        Ok(())
    }

    fn save_many(&mut self, tracks: Vec<Track>) -> Result<(), DomainError> {
        let conn = self.conn.lock().unwrap();
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        for track in tracks {
            tx.execute(
                "INSERT OR REPLACE INTO tracks
                 (id, title, artist, album, path, duration_ms, track_number, year, genre, has_artwork)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    track.id.0.to_string(),
                    track.title,
                    track.artist,
                    track.album,
                    track.path.to_string_lossy().to_string(),
                    track.duration.map(|d| d.as_millis() as u64),
                    track.track_number,
                    track.year,
                    track.genre,
                    track.has_artwork,
                ],
            )
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        }
        tx.commit().map_err(|e| DomainError::Storage(e.to_string()))?;
        Ok(())
    }

    fn delete(&mut self, id: &TrackId) -> Result<(), DomainError> {
        self.conn
            .lock()
            .unwrap()
            .execute(
                "DELETE FROM tracks WHERE id = ?1",
                params![id.0.to_string()],
            )
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        Ok(())
    }

    fn count(&self) -> Result<usize, DomainError> {
        let n: usize = self
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        Ok(n)
    }

    fn set_override(&mut self, id: &TrackId, ov: TrackOverride) -> Result<(), DomainError> {
        self.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO overrides (track_id, title, artist, album, track_number, year, genre)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id.0.to_string(),
                    ov.title,
                    ov.artist,
                    ov.album,
                    ov.track_number,
                    ov.year,
                    ov.genre
                ],
            )
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        Ok(())
    }

    fn exclude(&mut self, id: &TrackId) -> Result<(), DomainError> {
        self.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT OR IGNORE INTO excluded (track_id) VALUES (?1)",
                params![id.0.to_string()],
            )
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::track::Track;

    #[test]
    fn roundtrip_preserves_has_artwork_and_is_idempotent() {
        let repo = SqliteTrackRepository::open_in_memory().unwrap();
        let mut t = Track::new("Song", "Artist", "Album", PathBuf::from("/m/song.mp3"));
        t.id = domain::entities::track::TrackId::from_path(&t.path);
        t.has_artwork = true;

        let mut repo = repo;
        repo.save(t.clone()).unwrap();
        repo.save(t.clone()).unwrap(); // re-save même id => pas de doublon

        let all = repo.find_all().unwrap();
        assert_eq!(all.len(), 1);
        assert!(all[0].has_artwork);
        assert_eq!(all[0].title, "Song");
    }

    #[test]
    fn override_overrides_at_read_and_survives_resave() {
        let mut repo = SqliteTrackRepository::open_in_memory().unwrap();
        let mut t = Track::new("Base", "BaseArtist", "BaseAlbum", PathBuf::from("/m/x.mp3"));
        t.id = domain::entities::track::TrackId::from_path(&t.path);
        repo.save(t.clone()).unwrap();
        repo.set_override(
            &t.id,
            domain::entities::track::TrackOverride {
                title: Some("Edited".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(repo.find_by_id(&t.id).unwrap().unwrap().title, "Edited");
        repo.save(t.clone()).unwrap(); // re-scan/re-save de la base
        assert_eq!(
            repo.find_by_id(&t.id).unwrap().unwrap().title,
            "Edited",
            "l'override survit"
        );
    }

    #[test]
    fn exclude_hides_track_and_survives_resave() {
        let mut repo = SqliteTrackRepository::open_in_memory().unwrap();
        let mut t = Track::new("Song", "Artist", "Album", PathBuf::from("/m/del.mp3"));
        t.id = domain::entities::track::TrackId::from_path(&t.path);
        repo.save(t.clone()).unwrap();
        assert!(repo.find_by_id(&t.id).unwrap().is_some());

        repo.exclude(&t.id).unwrap();
        assert!(repo.find_by_id(&t.id).unwrap().is_none(), "masquée par id");
        assert!(
            !repo.find_all().unwrap().iter().any(|x| x.id == t.id),
            "absente de find_all"
        );

        repo.save(t.clone()).unwrap(); // re-scan/re-save de la base
        assert!(
            repo.find_by_id(&t.id).unwrap().is_none(),
            "l'exclusion survit au re-save"
        );
        assert!(
            !repo.find_all().unwrap().iter().any(|x| x.id == t.id),
            "toujours absente après re-save"
        );
    }
}
