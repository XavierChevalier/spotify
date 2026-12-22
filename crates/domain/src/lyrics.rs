//! Lyrics and their synchronization with playback.

use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    pub start: Duration,
    pub text: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lyrics {
    lines: Vec<LyricLine>,
    synced: bool,
    provider: Arc<str>,
}

impl Lyrics {
    /// Lines with a start time. They are sorted, so the source order does not matter.
    pub fn synced(mut lines: Vec<LyricLine>, provider: impl Into<Arc<str>>) -> Self {
        lines.sort_by_key(|line| line.start);
        Self { lines, synced: true, provider: provider.into() }
    }

    pub fn unsynced<T: Into<Arc<str>>>(
        lines: impl IntoIterator<Item = T>,
        provider: impl Into<Arc<str>>,
    ) -> Self {
        let lines = lines
            .into_iter()
            .map(|text| LyricLine { start: Duration::ZERO, text: text.into() })
            .collect();
        Self { lines, synced: false, provider: provider.into() }
    }

    pub fn lines(&self) -> &[LyricLine] {
        &self.lines
    }

    pub const fn is_synced(&self) -> bool {
        self.synced
    }

    /// Who supplies the text, to be credited on screen.
    pub fn provider(&self) -> &str {
        &self.provider
    }

    /// Index of the line being sung at `position`; `None` before the first one or when unsynced.
    pub fn active_line(&self, position: Duration) -> Option<usize> {
        if !self.synced {
            return None;
        }
        self.lines.partition_point(|line| line.start <= position).checked_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64, text: &str) -> LyricLine {
        LyricLine { start: Duration::from_millis(ms), text: text.into() }
    }

    #[test]
    fn active_line_follows_the_position() {
        let lyrics = Lyrics::synced(vec![at(2_000, "b"), at(1_000, "a"), at(3_000, "c")], "test");
        let active = |ms| lyrics.active_line(Duration::from_millis(ms));
        assert_eq!(active(0), None);
        assert_eq!(active(1_000), Some(0));
        assert_eq!(active(1_999), Some(0));
        assert_eq!(active(2_000), Some(1));
        assert_eq!(active(900_000), Some(2));
    }

    #[test]
    fn unsynced_or_empty_lyrics_have_no_active_line() {
        let plain = Lyrics::unsynced(["a", "b"], "test");
        assert_eq!(plain.active_line(Duration::from_secs(9)), None);
        assert_eq!(Lyrics::synced(vec![], "test").active_line(Duration::MAX), None);
    }
}
