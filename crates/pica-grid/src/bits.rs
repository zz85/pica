//! A set of small numbers, one bit each.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bits(Vec<u32>);

impl Bits {
    pub fn contains(&self, number: u32) -> bool {
        let word = self.0.get(number as usize / 32);
        word.is_some_and(|word| word >> (number % 32) & 1 == 1)
    }

    /// Adds a number. Returns whether it's new.
    pub fn insert(&mut self, number: u32) -> bool {
        let at = number as usize / 32;
        if self.0.len() <= at {
            self.0.resize(at + 1, 0);
        }
        let new = !self.contains(number);
        self.0[at] |= 1 << (number % 32);
        new
    }

    /// Takes a number out. Returns whether it was there.
    pub fn remove(&mut self, number: u32) -> bool {
        let had = self.contains(number);
        if had {
            self.0[number as usize / 32] &= !(1 << (number % 32));
        }
        had
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn words(&self) -> &[u32] {
        &self.0
    }
}

impl FromIterator<u32> for Bits {
    fn from_iter<T: IntoIterator<Item = u32>>(numbers: T) -> Self {
        let mut bits = Self::default();
        for number in numbers {
            bits.insert(number);
        }
        bits
    }
}
