//! What the tests of this crate share: a scripted service, access tokens and invented answers.

pub mod json;
mod server;

use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use sillon_application::ports::{AccessTokens, PortError, PortResult, Secret};
use sillon_web_api::ApiClient;

pub use server::{Answer, TestServer};

/// Hands out `token-1` until it is rejected, then `token-2`, and so on up to `last`.
#[derive(Debug)]
pub struct Tokens {
    current: AtomicU32,
    last: u32,
}

impl Tokens {
    pub fn up_to(last: u32) -> Arc<Self> {
        Arc::new(Self { current: AtomicU32::new(1), last })
    }
}

impl AccessTokens for Tokens {
    fn access_token(&self) -> PortResult<Secret> {
        let current = self.current.load(Ordering::SeqCst);
        if current > self.last {
            return Err(PortError::Unauthorized);
        }
        Ok(Secret::new(format!("token-{current}")))
    }

    fn reject(&self, token: &Secret) {
        let current = self.current.load(Ordering::SeqCst);
        if token.expose() == format!("token-{current}") {
            self.current.store(current + 1, Ordering::SeqCst);
        }
    }
}

/// A service that gives `answers` in order, and a client that talks to it.
pub fn service(answers: impl IntoIterator<Item = Answer>) -> (TestServer, ApiClient) {
    let server = TestServer::new(answers);
    let client = ApiClient::new(server.url(), Tokens::up_to(9));
    (server, client)
}
