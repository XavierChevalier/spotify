//! Every sentence of the interface exists in French, with the same placeholders.
#![allow(clippy::expect_used)]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

fn sources(directory: &Path, found: &mut String) {
    for entry in fs::read_dir(directory).expect("the slint directory") {
        let path = entry.expect("a readable entry").path();
        if path.is_dir() {
            sources(&path, found);
        } else {
            found.push_str(&fs::read_to_string(&path).expect("a source file"));
        }
    }
}

/// First literal of each `@tr("…")`.
fn sentences(source: &str) -> BTreeSet<String> {
    source
        .split("@tr(")
        .skip(1)
        .filter_map(|rest| rest.trim_start().strip_prefix('"')?.split_once('"'))
        .map(|(sentence, _)| sentence.to_owned())
        .collect()
}

/// `msgid` to all its `msgstr`.
fn catalog(text: &str) -> BTreeMap<String, Vec<String>> {
    let mut entries: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut current = String::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(' ') else { continue };
        let value = value.trim_matches('"').to_owned();
        if key == "msgid" {
            current.clone_from(&value);
        } else if key.starts_with("msgstr") {
            entries.entry(current.clone()).or_default().push(value);
        }
    }
    entries.remove("");
    entries
}

fn placeholders(sentence: &str) -> usize {
    sentence.matches("{}").count()
}

#[test]
fn every_sentence_is_translated_and_no_translation_is_left_over() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut source = String::new();
    sources(&root.join("slint"), &mut source);
    let used = sentences(&source);
    let french = catalog(
        &fs::read_to_string(root.join("lang/fr/LC_MESSAGES/sillon-ui.po")).expect("the catalog"),
    );
    let translated: BTreeSet<String> = french.keys().cloned().collect();

    assert!(used.len() > 100, "the extraction found only {} sentences", used.len());
    assert_eq!(used.difference(&translated).collect::<Vec<_>>(), Vec::<&String>::new(), "missing");
    assert_eq!(translated.difference(&used).collect::<Vec<_>>(), Vec::<&String>::new(), "unused");
    for (sentence, translations) in &french {
        for translation in translations {
            assert!(!translation.is_empty(), "empty translation of {sentence:?}");
            assert_eq!(placeholders(sentence), placeholders(translation), "{sentence:?}");
        }
    }
}
