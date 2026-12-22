use log::{Level, Log, Metadata, Record};

/// A logger that keeps secrets out of the logs: some libraries write tokens, account names and
/// signed addresses in theirs.
#[derive(Clone, Copy, Debug)]
pub struct Discreet<L>(pub L);

/// The most a library may say. `None`: nothing, not even its errors.
fn loudest(target: &str) -> Option<Level> {
    let library = target.split("::").next().unwrap_or(target);
    if library.starts_with("librespot") {
        return None;
    }
    match library {
        "ureq" | "ureq_proto" | "rustls" => Some(Level::Warn),
        "sillon" => Some(Level::Trace),
        name if name.starts_with("sillon_") => Some(Level::Trace),
        _ => Some(Level::Info),
    }
}

impl<L: Log> Log for Discreet<L> {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        loudest(metadata.target()).is_some_and(|most| metadata.level() <= most)
            && self.0.enabled(metadata)
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            self.0.log(record);
        }
    }

    fn flush(&self) {
        self.0.flush();
    }
}

#[cfg(test)]
mod tests {
    use parking_lot::Mutex;

    use super::*;

    #[derive(Default)]
    struct Paper(Mutex<Vec<String>>);

    impl Log for &Paper {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }

        fn log(&self, record: &Record<'_>) {
            self.0.lock().push(record.args().to_string());
        }

        fn flush(&self) {}
    }

    #[test]
    fn libraries_that_write_secrets_are_not_heard() {
        let paper = Paper::default();
        let logger = Discreet(&paper);
        for (target, level, text) in [
            ("librespot_core::session", Level::Error, "token"),
            ("ureq_proto::client", Level::Debug, "authorization"),
            ("ureq::run", Level::Warn, "slow"),
            ("sillon_session::live", Level::Debug, "ours"),
            ("cpal", Level::Trace, "noise"),
        ] {
            logger.log(
                &Record::builder().target(target).level(level).args(format_args!("{text}")).build(),
            );
        }
        assert_eq!(*paper.0.lock(), ["slow", "ours"]);
    }
}
