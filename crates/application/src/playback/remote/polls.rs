use std::time::Duration;

/// Time for the service to reflect a command.
const AFTER_COMMAND: Duration = Duration::from_secs(1);
const WHILE_PLAYING: Duration = Duration::from_secs(3);
const WHILE_PAUSED: Duration = Duration::from_secs(10);
const IN_BACKGROUND: Duration = Duration::from_secs(30);
const AFTER_FAILURE: Duration = Duration::from_secs(10);

/// Decides when to ask the device for its state: often enough to be believable, rarely enough
/// for the battery and the rate limit.
#[derive(Debug, Default)]
pub(super) struct Polls {
    in_flight: bool,
    next: Duration,
    /// Until then the service does not want to hear from us.
    silent_until: Duration,
    in_background: bool,
}

impl Polls {
    pub fn is_due(&self, now: Duration) -> bool {
        !self.in_flight && now >= self.next.max(self.silent_until)
    }

    pub const fn started(&mut self) {
        self.in_flight = true;
    }

    pub const fn answered(&mut self) {
        self.in_flight = false;
    }

    pub const fn ask_now(&mut self, now: Duration) {
        self.next = now;
    }

    pub fn ask_after_command(&mut self, now: Duration) {
        self.next = now + AFTER_COMMAND;
    }

    /// `remaining` is what is left of the track being played, `None` when nothing plays.
    pub fn ask_later(&mut self, now: Duration, remaining: Option<Duration>) {
        self.next = now + self.interval(remaining);
    }

    pub fn ask_after_failure(&mut self, now: Duration, remaining: Option<Duration>) {
        self.next = now + self.interval(remaining).max(AFTER_FAILURE);
    }

    pub fn hush(&mut self, now: Duration, retry_after: Duration) {
        self.silent_until = now + retry_after;
    }

    pub fn set_foreground(&mut self, visible: bool, now: Duration) {
        if visible && self.in_background {
            self.next = now;
        }
        self.in_background = !visible;
    }

    fn interval(&self, remaining: Option<Duration>) -> Duration {
        match remaining {
            _ if self.in_background => {
                // The next track has to be announced on the lock screen soon after it starts.
                let next_track = remaining.map_or(IN_BACKGROUND, |left| left + AFTER_COMMAND);
                next_track.clamp(WHILE_PLAYING, IN_BACKGROUND)
            }
            Some(_) => WHILE_PLAYING,
            None => WHILE_PAUSED,
        }
    }
}
