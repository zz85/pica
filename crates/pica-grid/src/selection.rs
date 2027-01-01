//! Which photos are selected. Survives photos being added around them.

use crate::bits::Bits;

#[derive(Default)]
pub struct Selection {
    photos: Bits,
    count: u32,
    /// The photo last clicked or moved to.
    cursor: Option<u32>,
    /// Where a range being extended starts.
    start: Option<u32>,
}

impl Selection {
    pub fn contains(&self, photo: u32) -> bool {
        self.photos.contains(photo)
    }

    pub fn count(&self) -> u32 {
        self.count
    }

    pub fn cursor(&self) -> Option<u32> {
        self.cursor
    }

    pub fn start(&self) -> Option<u32> {
        self.start
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn only(&mut self, photo: u32) {
        self.clear();
        self.toggle(photo);
    }

    pub fn toggle(&mut self, photo: u32) {
        if self.photos.insert(photo) {
            self.count += 1;
        } else {
            self.photos.remove(photo);
            self.count -= 1;
        }
        (self.cursor, self.start) = (Some(photo), Some(photo));
    }

    /// Goes to a photo. Stays among the selected ones if it's one of them.
    pub fn go_to(&mut self, photo: u32) {
        if self.contains(photo) {
            self.cursor = Some(photo);
        } else {
            self.only(photo);
        }
    }

    /// Selects a range, given as the photos in it. `to` is the end that moves.
    pub fn range(&mut self, photos: &[u32], to: u32) {
        self.photos = photos.iter().copied().collect();
        self.count = photos.len() as u32;
        self.cursor = Some(to);
    }

    /// Deselects photos that aren't in a list any more.
    pub fn retain(&mut self, photos: &[u32]) {
        let left = |photo: &u32| self.photos.contains(*photo);
        if photos.iter().filter(|p| left(p)).count() as u32 == self.count {
            return;
        }
        let photos: Bits = photos.iter().copied().filter(left).collect();
        let here = |photo: &u32| photos.contains(*photo);
        (self.cursor, self.start) = (self.cursor.filter(here), self.start.filter(here));
        self.count = photos.words().iter().map(|w| w.count_ones()).sum();
        self.photos = photos;
    }

    /// The selected photos, in the order of a list.
    pub fn among(&self, photos: &[u32]) -> Vec<u32> {
        let mut found = Vec::with_capacity(self.count as usize);
        found.extend(photos.iter().filter(|p| self.photos.contains(**p)));
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicking_toggling_and_ranges() {
        let list = [9, 4, 70, 2, 33];
        let mut s = Selection::default();
        s.only(4);
        s.toggle(33);
        assert_eq!(
            (s.among(&list), s.count(), s.cursor()),
            (vec![4, 33], 2, Some(33))
        );
        s.toggle(4);
        assert_eq!((s.among(&list), s.start()), (vec![33], Some(4)));
        s.range(&list[1..4], 2);
        assert_eq!(
            (s.among(&list), s.cursor(), s.start()),
            (vec![4, 70, 2], Some(2), Some(4))
        );

        s.retain(&[1, 2, 4, 70, 5]);
        assert_eq!((s.count(), s.cursor()), (3, Some(2)));
        s.retain(&[5, 70, 4]);
        assert_eq!((s.count(), s.cursor(), s.start()), (2, None, Some(4)));
        s.retain(&[]);
        assert_eq!((s.count(), s.start()), (0, None));
        s.only(1_000_000);
        assert!(s.contains(1_000_000) && !s.contains(999_999) && !s.contains(u32::MAX));
    }
}
