//! What just happened, for the console. All of it stays in memory, and none of it
//! has a link, an ID or a sign-in in it.

use crate::dates;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

/// Older lines make way for new ones.
const LINES: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    /// Something came from a service, or went there.
    Cloud,
    App,
    /// It didn't work, or took too long.
    Problem,
}

/// One thing that happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// In milliseconds since 1970, as clocks here show it.
    pub at: i64,
    pub topic: Topic,
    /// A service, or a part of the app.
    pub who: &'static str,
    pub words: String,
    pub took: Option<Duration>,
    pub bytes: u64,
}

impl Line {
    pub fn new(topic: Topic, who: &'static str, words: impl Into<String>) -> Self {
        Self {
            at: dates::from_file_time(SystemTime::now()),
            topic,
            who,
            words: words.into(),
            took: None,
            bytes: 0,
        }
    }

    pub fn took(self, took: Duration) -> Self {
        Self {
            took: Some(took),
            ..self
        }
    }

    pub fn bytes(self, bytes: u64) -> Self {
        Self { bytes, ..self }
    }
}

/// "1 photo", "2 photos".
pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// The last lines. Nobody holds on to them for longer than it takes to add one or
/// to copy where they are.
#[derive(Default)]
pub struct Log {
    lines: Mutex<VecDeque<Arc<Line>>>,
    said: AtomicU64,
    /// Files that are being fetched right now.
    pub loading: AtomicUsize,
}

impl Log {
    pub fn add(&self, line: Line) {
        let mut lines = self.lines.lock().unwrap();
        if lines.len() == LINES {
            lines.pop_front();
        }
        lines.push_back(line.into());
        self.said.fetch_add(1, Ordering::Relaxed);
    }

    /// Goes up with every line.
    pub fn said(&self) -> u64 {
        self.said.load(Ordering::Relaxed)
    }

    /// All that are left, oldest first.
    pub fn lines(&self) -> Vec<Arc<Line>> {
        self.lines.lock().unwrap().iter().cloned().collect()
    }

    /// Counts a file as being fetched for as long as this takes.
    pub fn while_loading<T>(&self, fetch: impl FnOnce() -> T) -> T {
        self.loading.fetch_add(1, Ordering::Relaxed);
        let done = fetch();
        self.loading.fetch_sub(1, Ordering::Relaxed);
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_lines_make_way() {
        let log = Log::default();
        for number in 0..LINES + 5 {
            log.add(Line::new(Topic::App, "Test", number.to_string()));
        }
        let lines = log.lines();
        assert_eq!(
            (lines.len(), log.said()),
            (LINES, LINES as u64 + 5),
            "every line counts"
        );
        assert_eq!(lines[0].words, "5");
        assert_eq!(lines[LINES - 1].words, (LINES + 4).to_string());
    }

    #[test]
    fn files_on_their_way_are_counted() {
        let log = Log::default();
        let loading = || log.loading.load(Ordering::Relaxed);
        assert_eq!(log.while_loading(loading), 1);
        assert_eq!(loading(), 0);
    }
}
