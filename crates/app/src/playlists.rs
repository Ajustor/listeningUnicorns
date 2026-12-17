//! Les playlists : créer, remplir, réordonner, lire, renommer, supprimer.
//! Les titres sont retrouvés par leur identifiant à chaque usage : les indices
//! de la bibliothèque changent quand elle est reconstruite.

use std::sync::mpsc::channel;

use domain::entities::playlist::{PlaylistEntry, PlaylistId, Playlists};
use domain::entities::track::TrackId;
use rune::TextEdit;

use crate::state::{App, Msg, View, services};

/// Le menu d'un titre (appui long / clic droit).
#[derive(Debug, Clone, PartialEq)]
pub struct TrackMenu {
    /// Les titres concernés (indices de bibliothèque) : un titre, ou un album.
    pub tracks: Vec<usize>,
    /// Ouvert depuis une playlist : laquelle et quelle position.
    pub from: Option<(PlaylistId, usize)>,
    /// Le choix d'une playlist où ajouter est affiché.
    pub picking: bool,
}

/// Ce que valide la sheet de nom.
#[derive(Debug, Clone, PartialEq)]
pub enum NamePurpose {
    /// Une nouvelle playlist, qui reçoit ensuite ces titres.
    Create {
        then_add: Vec<usize>,
    },
    Rename(PlaylistId),
    /// La file de lecture devient une playlist.
    SaveQueue,
}

pub struct NameSheet {
    pub name: TextEdit,
    pub purpose: NamePurpose,
}

impl App {
    /// Pour chaque entrée, l'indice du titre dans la bibliothèque, ou `None`
    /// s'il est introuvable.
    pub fn playlist_tracks(&self, id: &PlaylistId) -> Vec<Option<usize>> {
        self.playlists
            .get(id)
            .map(|p| {
                p.entries
                    .iter()
                    .map(|e| self.by_id.get(&e.track).copied())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Les titres trouvés, et où tombe l'entrée `from` parmi eux (la première
    /// trouvée à partir d'elle).
    fn found(&self, id: &PlaylistId, from: usize) -> (Vec<usize>, usize) {
        let all = self.playlist_tracks(id);
        let start = all.iter().take(from).filter(|t| t.is_some()).count();
        (all.into_iter().flatten().collect(), start)
    }

    pub fn play_playlist(&mut self, id: &PlaylistId, from: usize) {
        let (list, start) = self.found(id, from);
        if list.is_empty() {
            self.toast("Aucun titre disponible");
            return;
        }
        self.play_list(&list, start.min(list.len() - 1));
    }

    pub fn shuffle_playlist(&mut self, id: &PlaylistId) {
        let (list, _) = self.found(id, 0);
        if list.is_empty() {
            self.toast("Aucun titre disponible");
            return;
        }
        self.shuffle_list(&list);
    }

    pub fn enqueue_playlist(&mut self, id: &PlaylistId) {
        let (list, _) = self.found(id, 0);
        if list.is_empty() {
            self.toast("Aucun titre disponible");
            return;
        }
        self.enqueue(&list);
    }

    pub fn create_playlist(&mut self, name: &str) -> Option<PlaylistId> {
        let id = self.playlists.create(name)?;
        self.save_playlists();
        Some(id)
    }

    pub fn rename_playlist(&mut self, id: &PlaylistId, name: &str) -> bool {
        let done = self.playlists.rename(id, name);
        if done {
            self.save_playlists();
        }
        done
    }

    /// Supprime la playlist ; ses pages quittent l'écran et l'historique.
    pub fn delete_playlist(&mut self, id: &PlaylistId) {
        if !self.playlists.delete(id) {
            return;
        }
        self.save_playlists();
        let page = View::Playlist(id.clone());
        self.history.retain(|v| *v != page);
        if self.view == page {
            self.go(View::Playlists);
        }
    }

    pub fn ask_delete_playlist(&mut self, id: &PlaylistId) {
        self.playlist_delete_ask = Some(id.clone());
    }

    pub fn confirm_delete_playlist(&mut self, yes: bool) {
        if let Some(id) = self.playlist_delete_ask.take()
            && yes
        {
            self.delete_playlist(&id);
            self.toast("Playlist supprimée");
        }
    }

    fn entries_of(&self, tracks: &[usize]) -> Vec<PlaylistEntry> {
        tracks
            .iter()
            .filter_map(|&i| self.tracks.get(i))
            .map(|t| PlaylistEntry {
                track: t.id.clone(),
                title: t.title.clone(),
                artist: t.artist.clone(),
            })
            .collect()
    }

    /// Ajoute ces titres de la bibliothèque à la fin de la playlist.
    pub fn add_to_playlist(&mut self, id: &PlaylistId, tracks: &[usize]) {
        let entries = self.entries_of(tracks);
        let n = entries.len();
        if n == 0 || !self.playlists.add(id, entries) {
            return;
        }
        self.save_playlists();
        let name = self
            .playlists
            .get(id)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        self.toast(if n == 1 {
            format!("Ajouté à {name}")
        } else {
            format!("{n} titres ajoutés à {name}")
        });
    }

    pub fn remove_from_playlist(&mut self, id: &PlaylistId, at: usize) {
        if self.playlists.remove_at(id, at) {
            self.save_playlists();
        }
    }

    pub fn move_in_playlist(&mut self, id: &PlaylistId, at: usize, up: bool) {
        let moved = if up {
            self.playlists.move_up(id, at)
        } else {
            self.playlists.move_down(id, at)
        };
        if moved {
            self.save_playlists();
        }
    }

    /// La file de lecture, ses titres de la bibliothèque, en une playlist.
    pub fn save_queue_as_playlist(&mut self, name: &str) -> Option<PlaylistId> {
        let queue: Vec<TrackId> = services()
            .player
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .queue()
            .tracks()
            .to_vec();
        let list: Vec<usize> = queue
            .iter()
            .filter_map(|t| self.by_id.get(t).copied())
            .collect();
        let id = self.playlists.create(name)?;
        let entries = self.entries_of(&list);
        self.playlists.add(&id, entries);
        self.save_playlists();
        self.toast("File enregistrée comme playlist");
        Some(id)
    }

    /// Preview scenes: two playlists from the demo library, the first one's
    /// id.
    pub fn demo_playlists(&mut self) -> Option<PlaylistId> {
        let n = self.tracks.len();
        let first = self.playlists.create("Route du dimanche")?;
        let picks: Vec<usize> = (0..n.min(6)).collect();
        self.playlists.add(&first, self.entries_of(&picks));
        let second = self.playlists.create("Concentration")?;
        let picks: Vec<usize> = (0..n.min(3)).rev().collect();
        self.playlists.add(&second, self.entries_of(&picks));
        Some(first)
    }

    // ── Menus ───────────────────────────────────────────────────────────────

    pub fn open_track_menu(&mut self, tracks: Vec<usize>, from: Option<(PlaylistId, usize)>) {
        self.track_menu = Some(TrackMenu {
            tracks,
            from,
            picking: false,
        });
    }

    /// Directement sur le choix d'une playlist (bouton d'un album).
    pub fn open_playlist_picker(&mut self, tracks: Vec<usize>) {
        self.track_menu = Some(TrackMenu {
            tracks,
            from: None,
            picking: true,
        });
    }

    pub fn close_track_menu(&mut self) {
        self.track_menu = None;
    }

    pub fn open_name_sheet(&mut self, purpose: NamePurpose) {
        let name = match &purpose {
            NamePurpose::Rename(id) => self
                .playlists
                .get(id)
                .map(|p| p.name.clone())
                .unwrap_or_default(),
            _ => String::new(),
        };
        self.track_menu = None;
        self.name_sheet = Some(NameSheet {
            name: TextEdit::new(name),
            purpose,
        });
    }

    pub fn close_name_sheet(&mut self) {
        self.name_sheet = None;
    }

    /// Valide la sheet de nom ; un nom vide la laisse ouverte.
    pub fn submit_name_sheet(&mut self) {
        let Some(sheet) = &self.name_sheet else {
            return;
        };
        let name = sheet.name.text.trim().to_string();
        if name.is_empty() {
            self.toast("Donne un nom à la playlist");
            return;
        }
        let purpose = sheet.purpose.clone();
        self.name_sheet = None;
        match purpose {
            NamePurpose::Create { then_add } => {
                if let Some(id) = self.create_playlist(&name) {
                    if then_add.is_empty() {
                        self.toast(format!("Playlist « {name} » créée"));
                    } else {
                        self.add_to_playlist(&id, &then_add);
                    }
                }
            }
            NamePurpose::Rename(id) => {
                self.rename_playlist(&id, &name);
            }
            NamePurpose::SaveQueue => {
                self.save_queue_as_playlist(&name);
            }
        }
    }

    /// Confie l'écriture de `playlists.json` au fil d'écriture (la plus
    /// récente seulement, dans l'ordre).
    pub(crate) fn save_playlists(&mut self) {
        let Some(store) = self.playlist_store.clone() else {
            return;
        };
        let report = self.tx.clone();
        let tx = self.playlist_tx.get_or_insert_with(|| {
            let (tx, rx) = channel::<Playlists>();
            std::thread::spawn(move || {
                while let Ok(mut next) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        next = newer;
                    }
                    if store.save(&next).is_err() {
                        let _ = report.send(Msg::PlaylistsUnsaved);
                    }
                }
            });
            tx
        });
        let _ = tx.send(self.playlists.clone());
    }
}
