use super::track::TrackId;

#[derive(Debug, Clone, Default)]
pub struct Queue {
    tracks: Vec<TrackId>,
    current_index: Option<usize>,
}

impl Queue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, id: TrackId) {
        self.tracks.push(id);
    }

    pub fn replace(&mut self, tracks: Vec<TrackId>) {
        self.tracks = tracks;
        self.current_index = None;
    }

    pub fn clear(&mut self) {
        self.tracks.clear();
        self.current_index = None;
    }

    pub fn set_current(&mut self, index: usize) {
        if index < self.tracks.len() {
            self.current_index = Some(index);
        }
    }

    pub fn current(&self) -> Option<&TrackId> {
        self.current_index.and_then(|i| self.tracks.get(i))
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current_index
    }

    pub fn advance(&mut self) -> Option<TrackId> {
        let next = self.current_index.map(|i| i + 1).unwrap_or(0);
        if next < self.tracks.len() {
            self.current_index = Some(next);
            self.tracks.get(next).cloned()
        } else {
            None
        }
    }

    pub fn prev(&mut self) -> Option<TrackId> {
        match self.current_index {
            Some(i) if i > 0 => {
                self.current_index = Some(i - 1);
                self.tracks.get(i - 1).cloned()
            }
            _ => None,
        }
    }

    pub fn wrap_next(&mut self) -> Option<TrackId> {
        let next = self.current_index.map(|i| (i + 1) % self.tracks.len()).unwrap_or(0);
        if !self.tracks.is_empty() {
            self.current_index = Some(next);
            self.tracks.get(next).cloned()
        } else {
            None
        }
    }

    pub fn tracks(&self) -> &[TrackId] {
        &self.tracks
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }
}
