//! Text matching that behaves the way people type: no accents, no punctuation, prefixes first.

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Lower-cased, accent-free words separated by single spaces.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for c in text.nfkd().filter(|c| !is_combining_mark(*c)) {
        // Apostrophes join words: "l'été" and "lete" must match.
        if matches!(c, '\'' | '’' | 'ʼ') {
            continue;
        }
        if !c.is_alphanumeric() {
            pending_space = !out.is_empty();
            continue;
        }
        if std::mem::take(&mut pending_space) {
            out.push(' ');
        }
        for lower in c.to_lowercase() {
            match lower {
                'ß' => out.push_str("ss"),
                'æ' => out.push_str("ae"),
                'œ' => out.push_str("oe"),
                'ø' => out.push('o'),
                'ł' => out.push('l'),
                'đ' | 'ð' => out.push('d'),
                'ı' => out.push('i'),
                other if is_combining_mark(other) => {}
                other => out.push(other),
            }
        }
    }
    out
}

/// How well a candidate answers a query. Greater is better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MatchQuality {
    /// Every query word starts some word of the candidate.
    Words,
    /// The query appears as is, at the start of a word.
    Phrase,
    /// The candidate starts with the query.
    Prefix,
    Exact,
}

/// Compares two texts already passed through [`normalize`]. `None` when they do not match.
pub fn match_quality(query: &str, candidate: &str) -> Option<MatchQuality> {
    if query.is_empty() {
        return None;
    }
    if candidate == query {
        return Some(MatchQuality::Exact);
    }
    if candidate.starts_with(query) {
        return Some(MatchQuality::Prefix);
    }
    if candidate.match_indices(query).any(|(at, _)| candidate[..at].ends_with(' ')) {
        return Some(MatchQuality::Phrase);
    }
    query
        .split(' ')
        .all(|word| candidate.split(' ').any(|other| other.starts_with(word)))
        .then_some(MatchQuality::Words)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn normalize_folds_case_accents_and_punctuation() {
        for (raw, expected) in [
            ("Été à la Plage", "ete a la plage"),
            ("L'Été", "lete"),
            ("  Déjà —  Vu!! ", "deja vu"),
            ("Straße Œuvre Bjørk", "strasse oeuvre bjork"),
            ("ＦＵＬＬ", "full"),
            ("夜 の 街", "夜 の 街"),
            ("...", ""),
        ] {
            assert_eq!(normalize(raw), expected, "{raw:?}");
        }
    }

    #[test]
    fn better_matches_rank_higher() {
        let quality = |candidate| match_quality("blue river", candidate);
        assert_eq!(quality("blue river"), Some(MatchQuality::Exact));
        assert_eq!(quality("blue riverside"), Some(MatchQuality::Prefix));
        assert_eq!(quality("the blue river"), Some(MatchQuality::Phrase));
        assert_eq!(quality("river of blue"), Some(MatchQuality::Words));
        assert_eq!(quality("blue sky"), None);
        assert!(MatchQuality::Exact > MatchQuality::Prefix);
        assert!(MatchQuality::Phrase > MatchQuality::Words);
    }

    #[test]
    fn matches_only_start_at_word_boundaries() {
        assert_eq!(match_quality("art", "heart"), None);
        assert_eq!(match_quality("art", "heart art"), Some(MatchQuality::Phrase));
        assert_eq!(match_quality("", "anything"), None);
    }

    proptest! {
        #[test]
        fn normalize_is_idempotent(text in ".{0,40}") {
            let once = normalize(&text);
            prop_assert_eq!(normalize(&once), once.clone());
            prop_assert!(!once.starts_with(' ') && !once.ends_with(' ') && !once.contains("  "));
        }

        #[test]
        fn any_text_matches_itself_and_its_prefixes(text in "[a-z]{1,8}( [a-z]{1,8}){0,3}", cut in 1usize..8) {
            prop_assert_eq!(match_quality(&text, &text), Some(MatchQuality::Exact));
            let prefix = &text[..cut.min(text.len())];
            prop_assert!(match_quality(prefix.trim_end(), &text) >= Some(MatchQuality::Prefix));
        }
    }
}
