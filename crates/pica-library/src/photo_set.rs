//! A set of photos that can have most of a library in it. Sets of numbers that are
//! looked up by their hash take a hundred times as long.

/// Says of each photo whether it's in there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhotoSet(Vec<bool>);

impl PhotoSet {
    /// Returns whether it's new.
    pub fn insert(&mut self, photo: u32) -> bool {
        let at = photo as usize;
        if self.0.len() <= at {
            self.0.resize(at + 1, false);
        }
        !std::mem::replace(&mut self.0[at], true)
    }

    pub fn contains(&self, photo: u32) -> bool {
        self.0.get(photo as usize).is_some_and(|is_in| *is_in)
    }

    pub fn is_empty(&self) -> bool {
        !self.0.contains(&true)
    }

    /// Keeps those that are in the other one, too.
    pub fn keep(&mut self, other: &Self) {
        self.0.truncate(other.0.len());
        for (is_in, too) in self.0.iter_mut().zip(&other.0) {
            *is_in &= too;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = u32> {
        let all = (0..).zip(&self.0);
        all.filter_map(|(photo, is_in)| is_in.then_some(photo))
    }
}

impl From<Vec<bool>> for PhotoSet {
    fn from(all: Vec<bool>) -> Self {
        Self(all)
    }
}

impl Extend<u32> for PhotoSet {
    fn extend<T: IntoIterator<Item = u32>>(&mut self, photos: T) {
        for photo in photos {
            self.insert(photo);
        }
    }
}

impl FromIterator<u32> for PhotoSet {
    fn from_iter<T: IntoIterator<Item = u32>>(photos: T) -> Self {
        let mut all = Self::default();
        all.extend(photos);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photos_are_in_it_or_not() {
        let mut set: PhotoSet = [3, 1, 70].into_iter().collect();
        assert!(!set.insert(3) && set.insert(5) && set.contains(70));
        assert!(!set.contains(2) && !set.contains(1000));
        assert!(set.iter().eq([1, 3, 5, 70]));
        set.keep(&[5, 1, 9].into_iter().collect());
        assert!(set.iter().eq([1, 5]) && !set.is_empty());
        set.keep(&PhotoSet::default());
        assert!(set.is_empty() && PhotoSet::from(vec![false; 9]).is_empty());
    }
}
