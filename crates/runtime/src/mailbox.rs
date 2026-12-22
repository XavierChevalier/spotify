use std::{
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::Duration,
};

use sillon_application::ports::Secret;
use sillon_presentation::{Intent, Message};
use sillon_web_api::Redirects;

pub(crate) enum Letter {
    Message(Message),
    Stop,
}

/// The way in, from any thread. Exists before the core, so that nothing the system says while the
/// app starts is lost.
#[derive(Clone, Debug)]
pub struct Mailbox {
    letters: Sender<Letter>,
    redirects: Arc<Redirects>,
}

impl Mailbox {
    /// Never waits. Does nothing once the core has stopped.
    pub fn send(&self, message: impl Into<Message>) {
        let _ = self.letters.send(Letter::Message(message.into()));
    }

    /// The address that ends a sign-in, as the system gave it. Any app can forge one: only the
    /// answer to the question being asked is accepted. Returns whether somebody was waiting.
    pub fn deliver_redirect(&self, address: String) -> bool {
        self.redirects.deliver(Secret::new(address))
    }

    pub(crate) fn redirects(&self) -> Arc<Redirects> {
        self.redirects.clone()
    }

    pub(crate) fn stop(&self) {
        let _ = self.letters.send(Letter::Stop);
    }
}

/// The other end, for the core.
#[derive(Debug)]
pub struct Inbox {
    letters: Receiver<Letter>,
    mailbox: Mailbox,
}

impl Inbox {
    pub(crate) fn mailbox(&self) -> Mailbox {
        self.mailbox.clone()
    }

    /// The next message, or a tick after `patience`. `None`: it is time to stop.
    pub(crate) fn next(&self, patience: Option<Duration>) -> Option<Message> {
        let letter = match patience {
            None => self.letters.recv().ok()?,
            Some(patience) => match self.letters.recv_timeout(patience) {
                Ok(letter) => letter,
                Err(RecvTimeoutError::Timeout) => return Some(Intent::Tick.into()),
                Err(RecvTimeoutError::Disconnected) => return None,
            },
        };
        match letter {
            Letter::Message(message) => Some(message),
            Letter::Stop => None,
        }
    }
}

pub fn mailbox() -> (Mailbox, Inbox) {
    let (letters, received) = channel();
    let mailbox = Mailbox { letters, redirects: Arc::new(Redirects::new()) };
    (mailbox.clone(), Inbox { letters: received, mailbox })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_mailbox_ticks_when_patience_runs_out() {
        let (_mailbox, inbox) = mailbox();
        assert!(inbox.next(Some(Duration::ZERO)).is_some());
    }

    #[test]
    fn stopping_comes_after_what_was_already_sent() {
        let (mailbox, inbox) = mailbox();
        mailbox.send(Intent::Next);
        mailbox.stop();
        assert!(inbox.next(None).is_some());
        assert!(inbox.next(None).is_none());
    }

    #[test]
    fn a_redirect_nobody_asked_for_is_refused() {
        let (mailbox, _inbox) = mailbox();
        assert!(!mailbox.deliver_redirect("sillon://callback?code=1&state=2".into()));
    }
}
