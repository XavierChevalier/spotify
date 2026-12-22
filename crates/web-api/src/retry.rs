//! When a request that failed is worth sending again.

use std::{mem, time::Duration};

/// Longer waits are left to the caller, who can tell the user.
const MAX_WAIT: Duration = Duration::from_secs(2);

/// The remedies already used for one request. Each is used once.
#[derive(Debug, Default)]
pub(crate) struct Retries {
    new_token: bool,
    wait: bool,
    repeat: bool,
}

impl Retries {
    /// How long to wait before sending the request again; `None` to give up.
    ///
    /// `repeatable` tells whether running the request twice is the same as running it once: after
    /// a server failure, nobody knows if it ran.
    pub fn after(
        &mut self,
        status: u16,
        retry_after: Duration,
        repeatable: bool,
    ) -> Option<Duration> {
        let (used, worth_it, wait) = match status {
            401 => (&mut self.new_token, true, Duration::ZERO),
            429 => (&mut self.wait, retry_after <= MAX_WAIT, retry_after),
            500..=599 => (&mut self.repeat, repeatable, Duration::ZERO),
            _ => return None,
        };
        (worth_it && !mem::replace(used, true)).then_some(wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn each_remedy_is_used_once() {
        let mut retries = Retries::default();
        for status in [401, 429, 503] {
            let wait = if status == 429 { SECOND } else { Duration::ZERO };
            assert_eq!(retries.after(status, SECOND, true), Some(wait), "first {status}");
            assert_eq!(retries.after(status, SECOND, true), None, "second {status}");
        }
    }

    #[test]
    fn only_short_waits_are_worth_it() {
        for (seconds, retried) in [(0, true), (2, true), (3, false), (86_400, false)] {
            let wait = SECOND * seconds;
            let expected = retried.then_some(wait);
            assert_eq!(Retries::default().after(429, wait, false), expected, "{seconds} s");
        }
    }

    #[test]
    fn what_may_have_run_is_not_run_again() {
        assert_eq!(Retries::default().after(500, SECOND, false), None);
        // Refused before running: safe in every case.
        assert_eq!(Retries::default().after(401, SECOND, false), Some(Duration::ZERO));
        assert_eq!(Retries::default().after(429, SECOND, false), Some(SECOND));
    }

    #[test]
    fn a_final_answer_is_final() {
        for status in [200, 204, 302, 400, 403, 404] {
            assert_eq!(Retries::default().after(status, SECOND, true), None, "{status}");
        }
    }
}
