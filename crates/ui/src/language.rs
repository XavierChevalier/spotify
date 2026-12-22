//! The language of the interface. English is the one the sentences are written in.

use std::cell::Cell;

use sillon_application::account::Language;

thread_local! {
    /// Everything about the interface happens on one thread.
    static SYSTEM: Cell<&'static str> = const { Cell::new(ENGLISH) };
}

const ENGLISH: &str = "";
const FRENCH: &str = "fr";

/// Remembers the language of the phone, and uses it until the user chooses another.
pub(crate) fn follow_system(tag: &str) {
    SYSTEM.set(translation_for(tag));
    select(Language::System);
}

pub(crate) fn select(language: Language) {
    let translation = match language {
        Language::System => SYSTEM.get(),
        Language::French => FRENCH,
        Language::English => ENGLISH,
    };
    if let Err(error) = slint::select_bundled_translation(translation) {
        log::error!("the language {translation:?} is not available: {error}");
    }
}

/// The best translation for a BCP 47 tag.
fn translation_for(tag: &str) -> &'static str {
    let language = tag.split(['-', '_']).next().unwrap_or_default();
    if language.eq_ignore_ascii_case(FRENCH) { FRENCH } else { ENGLISH }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_french_is_french_and_the_rest_is_english() {
        for tag in ["fr", "fr-CA", "FR_be"] {
            assert_eq!(translation_for(tag), FRENCH, "{tag}");
        }
        for tag in ["en-GB", "de", "", "fro"] {
            assert_eq!(translation_for(tag), ENGLISH, "{tag}");
        }
    }
}
