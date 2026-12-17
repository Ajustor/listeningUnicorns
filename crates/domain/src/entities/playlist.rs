//! Les playlists de l'utilisateur, gardées dans l'app.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::track::TrackId;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PlaylistId(pub Uuid);

impl PlaylistId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for PlaylistId {
    fn default() -> Self {
        Self::new()
    }
}

/// Un titre de playlist. Titre et artiste sont copiés : un titre disparu de
/// la bibliothèque reste lisible dans la liste.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaylistEntry {
    pub track: TrackId,
    pub title: String,
    pub artist: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: PlaylistId,
    pub name: String,
    pub entries: Vec<PlaylistEntry>,
}

/// Toutes les playlists, dans l'ordre de création.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Playlists(Vec<Playlist>);

impl Playlists {
    pub fn all(&self) -> &[Playlist] {
        &self.0
    }

    pub fn get(&self, id: &PlaylistId) -> Option<&Playlist> {
        self.0.iter().find(|p| &p.id == id)
    }

    fn get_mut(&mut self, id: &PlaylistId) -> Option<&mut Playlist> {
        self.0.iter_mut().find(|p| &p.id == id)
    }

    /// Une nouvelle playlist vide, en dernier. Un nom vide est refusé.
    pub fn create(&mut self, name: &str) -> Option<PlaylistId> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let id = PlaylistId::new();
        self.0.push(Playlist {
            id: id.clone(),
            name: name.to_string(),
            entries: Vec::new(),
        });
        Some(id)
    }

    pub fn rename(&mut self, id: &PlaylistId, name: &str) -> bool {
        let name = name.trim();
        match self.get_mut(id) {
            Some(p) if !name.is_empty() => {
                p.name = name.to_string();
                true
            }
            _ => false,
        }
    }

    pub fn delete(&mut self, id: &PlaylistId) -> bool {
        let before = self.0.len();
        self.0.retain(|p| &p.id != id);
        self.0.len() != before
    }

    /// Ajoute en fin, doublons compris.
    pub fn add(&mut self, id: &PlaylistId, entries: Vec<PlaylistEntry>) -> bool {
        match self.get_mut(id) {
            Some(p) => {
                p.entries.extend(entries);
                true
            }
            None => false,
        }
    }

    /// Retire l'entrée à cette position (un même titre peut y être deux fois).
    pub fn remove_at(&mut self, id: &PlaylistId, at: usize) -> bool {
        match self.get_mut(id) {
            Some(p) if at < p.entries.len() => {
                p.entries.remove(at);
                true
            }
            _ => false,
        }
    }

    pub fn move_up(&mut self, id: &PlaylistId, at: usize) -> bool {
        match self.get_mut(id) {
            Some(p) if at > 0 && at < p.entries.len() => {
                p.entries.swap(at - 1, at);
                true
            }
            _ => false,
        }
    }

    pub fn move_down(&mut self, id: &PlaylistId, at: usize) -> bool {
        match self.get_mut(id) {
            Some(p) if at + 1 < p.entries.len() => {
                p.entries.swap(at, at + 1);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(t: &TrackId, title: &str) -> PlaylistEntry {
        PlaylistEntry {
            track: t.clone(),
            title: title.into(),
            artist: "Nova Lune".into(),
        }
    }

    fn titles(p: &Playlists, id: &PlaylistId) -> Vec<String> {
        p.get(id)
            .unwrap()
            .entries
            .iter()
            .map(|e| e.title.clone())
            .collect()
    }

    #[test]
    fn create_trims_and_refuses_blank() {
        let mut p = Playlists::default();
        assert_eq!(p.create("   "), None);
        let id = p.create("  Route  ").unwrap();
        assert_eq!(p.get(&id).unwrap().name, "Route");
        let again = p.create("Route").unwrap();
        assert_ne!(id, again);
        assert_eq!(p.all().len(), 2);
    }

    #[test]
    fn rename_refuses_blank_and_unknown() {
        let mut p = Playlists::default();
        let id = p.create("A").unwrap();
        assert!(!p.rename(&id, " "));
        assert!(!p.rename(&PlaylistId::new(), "B"));
        assert!(p.rename(&id, " B "));
        assert_eq!(p.get(&id).unwrap().name, "B");
    }

    #[test]
    fn add_keeps_order_and_duplicates() {
        let mut p = Playlists::default();
        let id = p.create("A").unwrap();
        let (x, y) = (TrackId::new(), TrackId::new());
        assert!(p.add(&id, vec![entry(&x, "x"), entry(&y, "y")]));
        assert!(p.add(&id, vec![entry(&x, "x")]));
        assert_eq!(titles(&p, &id), ["x", "y", "x"]);
        assert!(!p.add(&PlaylistId::new(), vec![entry(&x, "x")]));
    }

    #[test]
    fn move_and_remove_act_on_the_position_not_the_track() {
        let mut p = Playlists::default();
        let id = p.create("A").unwrap();
        let (x, y) = (TrackId::new(), TrackId::new());
        p.add(&id, vec![entry(&x, "x1"), entry(&y, "y"), entry(&x, "x2")]);
        assert!(p.move_up(&id, 2));
        assert_eq!(titles(&p, &id), ["x1", "x2", "y"]);
        assert!(p.move_down(&id, 0));
        assert_eq!(titles(&p, &id), ["x2", "x1", "y"]);
        assert!(p.remove_at(&id, 1));
        assert_eq!(titles(&p, &id), ["x2", "y"]);
    }

    #[test]
    fn moves_at_the_edges_do_nothing() {
        let mut p = Playlists::default();
        let id = p.create("A").unwrap();
        let x = TrackId::new();
        p.add(&id, vec![entry(&x, "a"), entry(&x, "b")]);
        assert!(!p.move_up(&id, 0));
        assert!(!p.move_down(&id, 1));
        assert!(!p.move_down(&id, 7));
        assert!(!p.remove_at(&id, 2));
        assert_eq!(titles(&p, &id), ["a", "b"]);
    }

    #[test]
    fn delete_removes_only_that_playlist() {
        let mut p = Playlists::default();
        let a = p.create("A").unwrap();
        let b = p.create("B").unwrap();
        assert!(p.delete(&a));
        assert!(!p.delete(&a));
        assert_eq!(p.all().len(), 1);
        assert!(p.get(&b).is_some());
    }

    #[test]
    fn serde_round_trip() {
        let mut p = Playlists::default();
        let id = p.create("A").unwrap();
        p.add(&id, vec![entry(&TrackId::new(), "x")]);
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.starts_with('['));
        assert_eq!(serde_json::from_str::<Playlists>(&json).unwrap(), p);
    }
}
