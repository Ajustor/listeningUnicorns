use domain::entities::track::{Track, TrackId};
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
        let repo = Self {
            conn: Mutex::new(conn),
        };
        repo.init_schema()?;
        Ok(repo)
    }

    pub fn open_in_memory() -> Result<Self, DomainError> {
        let conn = Connection::open_in_memory().map_err(|e| DomainError::Storage(e.to_string()))?;
        let repo = Self {
            conn: Mutex::new(conn),
        };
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
                    genre        TEXT
                );
                CREATE INDEX IF NOT EXISTS idx_tracks_artist ON tracks(artist);
                CREATE INDEX IF NOT EXISTS idx_tracks_album  ON tracks(album);",
            )
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        Ok(())
    }

    fn row_to_track(row: &rusqlite::Row) -> rusqlite::Result<Track> {
        let id_str: String = row.get(0)?;
        let uuid = Uuid::parse_str(&id_str).unwrap_or_else(|_| Uuid::new_v4());
        let path_str: String = row.get(4)?;
        let duration_ms: Option<u64> = row.get(5)?;
        Ok(Track {
            id: TrackId(uuid),
            title: row.get(1)?,
            artist: row.get(2)?,
            album: row.get(3)?,
            path: PathBuf::from(path_str),
            duration: duration_ms.map(Duration::from_millis),
            track_number: row.get(6)?,
            year: row.get(7)?,
            genre: row.get(8)?,
            remote: None,
        })
    }
}

impl TrackRepository for SqliteTrackRepository {
    fn find_by_id(&self, id: &TrackId) -> Result<Option<Track>, DomainError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, title, artist, album, path, duration_ms, track_number, year, genre
                 FROM tracks WHERE id = ?1",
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
                "SELECT id, title, artist, album, path, duration_ms, track_number, year, genre
                 FROM tracks ORDER BY artist, album, track_number, title",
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
                "SELECT id, title, artist, album, path, duration_ms, track_number, year, genre
                 FROM tracks
                 WHERE lower(title) LIKE ?1 OR lower(artist) LIKE ?1 OR lower(album) LIKE ?1
                 ORDER BY title",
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
                 (id, title, artist, album, path, duration_ms, track_number, year, genre)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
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
                 (id, title, artist, album, path, duration_ms, track_number, year, genre)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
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
                ],
            )
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        }
        tx.commit()
            .map_err(|e| DomainError::Storage(e.to_string()))?;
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

    fn clear(&mut self) -> Result<(), DomainError> {
        self.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM tracks", [])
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
}
