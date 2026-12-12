use super::player_state::RepeatMode;
use super::track::TrackId;

/// Ordered list of tracks to play.
///
/// `original` keeps the order the queue was created with, `tracks` is the
/// order actually played (equal to `original` unless shuffled).
#[derive(Debug, Clone, Default)]
pub struct Queue {
    original: Vec<TrackId>,
    tracks: Vec<TrackId>,
    current_index: Option<usize>,
    shuffled: bool,
}

impl Queue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, id: TrackId) {
        self.original.push(id.clone());
        self.tracks.push(id);
    }

    pub fn replace(&mut self, tracks: Vec<TrackId>) {
        self.original = tracks.clone();
        self.tracks = tracks;
        self.current_index = None;
        self.shuffled = false;
    }

    pub fn clear(&mut self) {
        self.original.clear();
        self.tracks.clear();
        self.current_index = None;
        self.shuffled = false;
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
        if self.tracks.is_empty() {
            return None;
        }
        let next = self
            .current_index
            .map(|i| (i + 1) % self.tracks.len())
            .unwrap_or(0);
        self.current_index = Some(next);
        self.tracks.get(next).cloned()
    }

    /// The track that would follow the current one, without moving.
    pub fn peek_next(&self, repeat: RepeatMode) -> Option<&TrackId> {
        if self.tracks.is_empty() {
            return None;
        }
        match repeat {
            RepeatMode::One => self.current(),
            RepeatMode::All => {
                let next = self.current_index.map(|i| (i + 1) % self.tracks.len());
                self.tracks.get(next.unwrap_or(0))
            }
            RepeatMode::None => self.tracks.get(self.current_index.map_or(0, |i| i + 1)),
        }
    }

    /// Randomise the play order. The current track (if any) moves to the
    /// front so playback continues seamlessly.
    pub fn shuffle(&mut self) {
        let current = self.current().cloned();
        let mut rest: Vec<TrackId> = self
            .original
            .iter()
            .filter(|id| Some(*id) != current.as_ref())
            .cloned()
            .collect();
        fastrand::shuffle(&mut rest);
        self.tracks = match &current {
            Some(c) => std::iter::once(c.clone()).chain(rest).collect(),
            None => rest,
        };
        self.current_index = current.map(|_| 0);
        self.shuffled = true;
    }

    /// Restore the original order, keeping the current track selected.
    pub fn unshuffle(&mut self) {
        let current = self.current().cloned();
        self.tracks = self.original.clone();
        self.current_index = current.and_then(|c| self.tracks.iter().position(|t| *t == c));
        self.shuffled = false;
    }

    pub fn is_shuffled(&self) -> bool {
        self.shuffled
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peek_next_follows_repeat_mode_without_moving() {
        let list = ids(3);
        let mut q = Queue::new();
        assert_eq!(q.peek_next(RepeatMode::All), None);
        q.replace(list.clone());
        q.set_current(1);
        assert_eq!(q.peek_next(RepeatMode::None), Some(&list[2]));
        assert_eq!(q.peek_next(RepeatMode::One), Some(&list[1]));
        q.set_current(2);
        assert_eq!(q.peek_next(RepeatMode::None), None);
        assert_eq!(q.peek_next(RepeatMode::All), Some(&list[0]));
        assert_eq!(q.peek_next(RepeatMode::One), Some(&list[2]));
        assert_eq!(q.current_index(), Some(2));
    }

    fn ids(n: usize) -> Vec<TrackId> {
        (0..n).map(|_| TrackId::new()).collect()
    }

    #[test]
    fn shuffle_keeps_current_first_and_all_tracks() {
        let list = ids(20);
        let mut q = Queue::new();
        q.replace(list.clone());
        q.set_current(7);
        q.shuffle();
        assert_eq!(q.current(), Some(&list[7]));
        assert_eq!(q.current_index(), Some(0));
        let mut a: Vec<_> = q.tracks().iter().map(|t| t.0).collect();
        let mut b: Vec<_> = list.iter().map(|t| t.0).collect();
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }

    #[test]
    fn unshuffle_restores_order_and_position() {
        let list = ids(10);
        let mut q = Queue::new();
        q.replace(list.clone());
        q.set_current(3);
        q.shuffle();
        q.advance();
        let cur = q.current().cloned().unwrap();
        q.unshuffle();
        assert_eq!(q.tracks(), &list[..]);
        assert_eq!(q.current(), Some(&cur));
    }

    #[test]
    fn wrap_next_on_empty_queue() {
        let mut q = Queue::new();
        assert!(q.wrap_next().is_none());
    }
}
