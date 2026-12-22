//! Reads the lyrics document of the service.

use std::{sync::Arc, time::Duration};

use serde::Deserialize;
use sillon_application::ports::{PortError, PortResult};
use sillon_domain::{LyricLine, Lyrics};

#[derive(Deserialize)]
struct Document {
    lyrics: Text,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Text {
    #[serde(default)]
    sync_type: String,
    lines: Vec<Line>,
    #[serde(default)]
    provider: Arc<str>,
    #[serde(default)]
    provider_display_name: Arc<str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    /// A number written as text.
    #[serde(default)]
    start_time_ms: String,
    words: Arc<str>,
}

/// `Ok(None)` when the document holds no line at all.
pub(crate) fn parse(json: &[u8]) -> PortResult<Option<Lyrics>> {
    let text = serde_json::from_slice::<Document>(json)
        .map_err(|_| PortError::Protocol("lyrics: unreadable document".into()))?
        .lyrics;
    if text.lines.is_empty() {
        return Ok(None);
    }
    let provider = if text.provider_display_name.is_empty() {
        text.provider
    } else {
        text.provider_display_name
    };
    let synced = (text.sync_type != "UNSYNCED").then(|| timed(&text.lines)).flatten();
    Ok(Some(match synced {
        Some(lines) => Lyrics::synced(lines, provider),
        None => Lyrics::unsynced(text.lines.into_iter().map(|line| line.words), provider),
    }))
}

/// `None` when a time cannot be read: plain text is better than lines at the wrong moment.
fn timed(lines: &[Line]) -> Option<Vec<LyricLine>> {
    lines
        .iter()
        .map(|line| {
            let start = Duration::from_millis(line.start_time_ms.parse().ok()?);
            Some(LyricLine { start, text: Arc::clone(&line.words) })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Same shape as a real answer, with invented words.
    fn document(sync_type: &str, starts: [&str; 2]) -> Vec<u8> {
        serde_json::json!({
            "lyrics": {
                "syncType": sync_type,
                "lines": [
                    {"startTimeMs": starts[0], "words": "Paper boats", "syllables": [],
                     "endTimeMs": "0"},
                    {"startTimeMs": starts[1], "words": "on a tin sea", "syllables": [],
                     "endTimeMs": "0"},
                ],
                "provider": "acme",
                "providerLyricsId": "1",
                "providerDisplayName": "Acme Words",
                "syncLyricsUri": "",
                "isDenseTypeface": false,
                "alternatives": [],
                "language": "en",
                "isRtlLanguage": false,
            },
            "colors": {"background": -1, "text": -2, "highlightText": -3},
            "hasVocalRemoval": false,
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn synchronized_lines_keep_their_times_and_credit_the_provider() {
        for sync_type in ["LINE_SYNCED", "SYLLABLE_SYNCED"] {
            let lyrics = parse(&document(sync_type, ["1200", "3400"])).unwrap().unwrap();
            assert!(lyrics.is_synced(), "{sync_type}");
            assert_eq!(lyrics.active_line(Duration::from_millis(3_399)), Some(0));
            assert_eq!(lyrics.active_line(Duration::from_millis(3_400)), Some(1));
            assert_eq!(lyrics.lines()[1].text.as_ref(), "on a tin sea");
            assert_eq!(lyrics.provider(), "Acme Words");
        }
    }

    #[test]
    fn text_without_usable_times_is_plain() {
        for json in [document("UNSYNCED", ["0", "0"]), document("LINE_SYNCED", ["1200", "soon"])] {
            let lyrics = parse(&json).unwrap().unwrap();
            assert!(!lyrics.is_synced());
            assert_eq!(lyrics.lines()[0].text.as_ref(), "Paper boats");
        }
    }

    #[test]
    fn a_missing_display_name_falls_back_to_the_provider() {
        let json = br#"{"lyrics":{"lines":[{"words":"la"}],"provider":"acme"}}"#;
        assert_eq!(parse(json).unwrap().unwrap().provider(), "acme");
    }

    #[test]
    fn no_line_means_no_lyrics() {
        let json = br#"{"lyrics":{"syncType":"LINE_SYNCED","lines":[]}}"#;
        assert_eq!(parse(json).unwrap(), None);
    }

    #[test]
    fn an_unknown_document_is_an_error() {
        for json in [&b"<html>"[..], b"{}", b""] {
            assert!(matches!(parse(json), Err(PortError::Protocol(_))));
        }
    }
}
