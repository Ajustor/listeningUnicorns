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
    /// Where the next shuffled append goes: after the previous batch, as long
    /// as the current track stays the same.
    append_at: Option<usize>,
}

impl Queue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, id: TrackId) {
        self.original.push(id.clone());
        self.tracks.push(id);
    }

    /// Add tracks, in the given order, without moving the current one: at the
    /// end, or when shuffled right after the current track and the batches
    /// already added since it became current (they still go last in the
    /// original order). Returns where the first one landed.
    pub fn append(&mut self, ids: Vec<TrackId>) -> usize {
        self.original.extend(ids.iter().cloned());
        let n = ids.len();
        let at = match (self.shuffled, self.current_index) {
            (true, Some(i)) => self.append_at.unwrap_or(i + 1),
            _ => self.tracks.len(),
        };
        self.tracks.splice(at..at, ids);
        if self.shuffled && self.current_index.is_some() {
            self.append_at = Some(at + n);
        }
        at
    }

    /// A queue as it was saved: both orders, the current index (dropped when
    /// out of range) and whether it is shuffled.
    pub fn restore(
        original: Vec<TrackId>,
        tracks: Vec<TrackId>,
        index: Option<usize>,
        shuffled: bool,
    ) -> Self {
        let current_index = index.filter(|&i| i < tracks.len());
        Self {
            original,
            tracks,
            current_index,
            shuffled,
            append_at: None,
        }
    }

    pub fn replace(&mut self, tracks: Vec<TrackId>) {
        self.original = tracks.clone();
        self.tracks = tracks;
        self.current_index = None;
        self.shuffled = false;
        self.append_at = None;
    }

    /// Keep only the tracks `keep` accepts, in their order. The current track
    /// stays current if kept; otherwise nothing is current.
    pub fn retain(&mut self, keep: impl Fn(&TrackId) -> bool) {
        let current = self.current().cloned().filter(|c| keep(c));
        self.original.retain(&keep);
        self.tracks.retain(&keep);
        self.current_index = current.and_then(|c| self.tracks.iter().position(|t| *t == c));
        self.append_at = None;
    }

    pub fn clear(&mut self) {
        self.original.clear();
        self.tracks.clear();
        self.current_index = None;
        self.shuffled = false;
        self.append_at = None;
    }

    pub fn set_current(&mut self, index: usize) {
        if index < self.tracks.len() {
            self.current_index = Some(index);
            self.append_at = None;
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
            self.append_at = None;
            self.tracks.get(next).cloned()
        } else {
            None
        }
    }

    pub fn prev(&mut self) -> Option<TrackId> {
        match self.current_index {
            Some(i) if i > 0 => {
                self.current_index = Some(i - 1);
                self.append_at = None;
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
        self.append_at = None;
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
        self.append_at = None;
    }

    /// Restore the original order, keeping the current track selected.
    pub fn unshuffle(&mut self) {
        let current = self.current().cloned();
        self.tracks = self.original.clone();
        self.current_index = current.and_then(|c| self.tracks.iter().position(|t| *t == c));
        self.shuffled = false;
        self.append_at = None;
    }

    pub fn is_shuffled(&self) -> bool {
        self.shuffled
    }

    /// The order the queue was created with.
    pub fn original(&self) -> &[TrackId] {
        &self.original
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
    fn restore_keeps_both_orders_and_rejects_bad_index() {
        let list = ids(3);
        let mut shuffled = list.clone();
        shuffled.reverse();
        let q = Queue::restore(list.clone(), shuffled.clone(), Some(9), true);
        assert_eq!(q.current_index(), None);
        assert_eq!(q.original(), &list[..]);
        assert_eq!(q.tracks(), &shuffled[..]);
        assert!(q.is_shuffled());
        let q = Queue::restore(list.clone(), list.clone(), Some(2), false);
        assert_eq!(q.current(), Some(&list[2]));
        assert!(!q.is_shuffled());
    }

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
    fn append_goes_last_or_after_current_when_shuffled() {
        let list = ids(6);
        let mut q = Queue::new();
        q.replace(list[..3].to_vec());
        q.set_current(1);
        assert_eq!(q.append(list[3..5].to_vec()), 3);
        assert_eq!(q.tracks(), &list[..5]);
        assert_eq!(q.current_index(), Some(1));

        q.shuffle();
        let at = q.current_index().unwrap();
        assert_eq!(q.append(vec![list[5].clone()]), at + 1);
        assert_eq!(q.tracks()[at + 1], list[5]);
        assert_eq!(q.current(), Some(&list[1]));
        q.unshuffle();
        assert_eq!(q.tracks(), &list[..]);
    }

    #[test]
    fn retain_keeps_the_current_track_and_the_order() {
        let list = ids(5);
        let mut q = Queue::new();
        q.replace(list.clone());
        q.set_current(3);
        q.retain(|t| *t != list[1] && *t != list[4]);
        assert_eq!(
            q.tracks(),
            &[list[0].clone(), list[2].clone(), list[3].clone()]
        );
        assert_eq!(q.current(), Some(&list[3]));
        q.shuffle();
        q.retain(|t| *t != list[0]);
        assert_eq!(q.len(), 2);
        assert_eq!(q.current(), Some(&list[3]));
        q.unshuffle();
        assert_eq!(q.tracks(), &[list[2].clone(), list[3].clone()]);
    }

    #[test]
    fn retain_without_the_current_track_leaves_none_current() {
        let list = ids(3);
        let mut q = Queue::new();
        q.replace(list.clone());
        q.set_current(1);
        q.retain(|t| *t != list[1]);
        assert_eq!(q.current(), None);
        assert_eq!(q.tracks(), &[list[0].clone(), list[2].clone()]);
    }

    #[test]
    fn shuffled_appends_keep_their_order_until_the_current_track_changes() {
        let list = ids(8);
        let mut q = Queue::new();
        q.replace(list[..3].to_vec());
        q.set_current(0);
        q.shuffle();
        assert_eq!(q.append(list[3..5].to_vec()), 1);
        assert_eq!(q.append(list[5..6].to_vec()), 3);
        assert_eq!(&q.tracks()[1..4], &list[3..6]);
        // Moving on: the next batch goes right after the new current track.
        q.advance();
        assert_eq!(q.append(list[6..8].to_vec()), 2);
        assert_eq!(&q.tracks()[2..4], &list[6..8]);
    }

    #[test]
    fn wrap_next_on_empty_queue() {
        let mut q = Queue::new();
        assert!(q.wrap_next().is_none());
    }
}
