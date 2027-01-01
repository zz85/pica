//! Undo and redo. One step can be a change to many photos.

/// How something about a photo was, and what it became.
#[derive(Clone, Debug, PartialEq)]
pub struct Change<T> {
    pub photo: u32,
    pub before: T,
    pub after: T,
}

pub struct History<Step> {
    steps: Vec<Step>,
    /// Steps before this one are done, the others were undone.
    at: usize,
}

impl<Step> Default for History<Step> {
    fn default() -> Self {
        Self {
            steps: Vec::new(),
            at: 0,
        }
    }
}

impl<Step> History<Step> {
    /// Remembers a step. What was undone before can't be redone any more.
    pub fn push(&mut self, step: Step) {
        self.steps.truncate(self.at);
        self.steps.push(step);
        self.at = self.steps.len();
    }

    /// Changes every step, and leaves out those that `change` says no to.
    pub fn retain(&mut self, mut change: impl FnMut(&mut Step) -> bool) {
        let mut index = 0;
        let done = self.at;
        self.steps.retain_mut(|step| {
            let keep = change(step);
            self.at -= (index < done && !keep) as usize;
            index += 1;
            keep
        });
    }

    /// The step to take back.
    pub fn undo(&mut self) -> Option<&Step> {
        self.at = self.at.checked_sub(1)?;
        Some(&self.steps[self.at])
    }

    /// The step to do again.
    pub fn redo(&mut self) -> Option<&Step> {
        let step = self.steps.get(self.at)?;
        self.at += 1;
        Some(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_can_be_undone_and_redone() {
        let mut history = History::default();
        assert!(history.undo().is_none() && history.redo().is_none());
        history.push("first");
        history.push("second");
        assert_eq!(history.undo(), Some(&"second"));
        assert_eq!(history.undo(), Some(&"first"));
        assert!(history.undo().is_none());
        assert_eq!(history.redo(), Some(&"first"));
        // What was undone is gone once there's something new.
        history.push("third");
        assert!(history.redo().is_none());
        assert_eq!(history.undo(), Some(&"third"));
        assert_eq!(history.undo(), Some(&"first"));
    }

    #[test]
    fn steps_can_be_forgotten() {
        let mut history = History::default();
        (1..=6).for_each(|step| history.push(step));
        history.undo();
        history.undo();
        // 1 to 4 are done, 5 and 6 aren't.
        history.retain(|step| {
            *step *= 10;
            *step != 20 && *step != 50
        });
        assert_eq!(history.redo(), Some(&60));
        assert!(history.redo().is_none());
        assert_eq!(history.undo(), Some(&60));
        assert_eq!(history.undo(), Some(&40));
        assert_eq!(history.undo(), Some(&30));
        assert_eq!(history.undo(), Some(&10));
        assert!(history.undo().is_none());
    }
}
