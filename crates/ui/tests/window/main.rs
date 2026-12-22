//! The real window, drawn in memory with a clock that only moves when a test says so.
//!
//! - `look_*` compare a page with its reference image, see [`stage::Stage::compare`].
//! - The others touch the screen and check what the app is asked to do.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod content;
mod covers;
mod fields;
mod gestures;
mod looks;
mod stage;

use libtest_mimic::{Arguments, Trial};

fn main() {
    let mut arguments = Arguments::from_args();
    // Slint allows one event loop per process, on one thread.
    arguments.test_threads = Some(1);
    let all = [looks::ALL, gestures::ALL, fields::ALL, covers::ALL].concat();
    let trials = all.into_iter().map(|(name, test)| {
        Trial::test(name, move || {
            test(&mut stage::Stage::open());
            Ok(())
        })
    });
    libtest_mimic::run(&arguments, trials.collect()).exit();
}
