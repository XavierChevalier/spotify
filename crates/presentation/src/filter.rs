use sillon_domain::{match_quality, normalize};

/// What the user typed to narrow a list down.
#[derive(Debug)]
pub struct Filter(String);

impl Filter {
    pub fn new(text: &str) -> Self {
        Self(normalize(text))
    }

    /// Nothing worth searching for was typed: everything passes.
    pub fn is_blank(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the words typed are in these names, taken together.
    pub fn accepts(&self, names: &[&str]) -> bool {
        self.is_blank() || match_quality(&self.0, &normalize(&names.join(" "))).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_and_case_do_not_matter_on_either_side() {
        assert!(Filter::new("zebre").accepts(&["Zèbre"]));
        assert!(Filter::new("ZÈB").accepts(&["zebre"]));
        assert!(!Filter::new("ebre").accepts(&["Zèbre"]), "not the middle of a word");
    }

    #[test]
    fn words_may_come_from_several_names() {
        let filter = Filter::new("ana rain");
        assert!(filter.accepts(&["Rain", "Ana"]));
        assert!(!filter.accepts(&["Rain", "Bea"]));
    }

    #[test]
    fn punctuation_alone_hides_nothing() {
        assert!(Filter::new(" … ").is_blank() && Filter::new("?").accepts(&["Rain"]));
    }
}
