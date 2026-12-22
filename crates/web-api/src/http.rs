//! One HTTP exchange, with the limits every call needs.

use std::time::Duration;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, PercentEncode, utf8_percent_encode};
use sillon_application::ports::{PortError, PortResult};
use ureq::{
    Agent, Error, Proxy,
    http::{Request, header::RETRY_AFTER},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);

/// Far above the largest page of the service (a hundred tracks take about 300 kB).
const MAX_BODY: u64 = 8 * 1024 * 1024;

/// How long to wait after a refusal that does not say it.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(30);

/// Everything else is escaped: a value can never change the address it is put into.
const PLAIN: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_');

pub(crate) fn escape(text: &str) -> PercentEncode<'_> {
    utf8_percent_encode(text, PLAIN)
}

pub(crate) struct Answer {
    pub status: u16,
    /// Only means something after a refusal.
    pub retry_after: Duration,
    pub body: Vec<u8>,
}

impl Answer {
    pub const fn is_success(&self) -> bool {
        matches!(self.status, 200..=299)
    }
}

/// An agent for one service, given its base address.
pub(crate) fn agent(base_url: &str) -> Agent {
    // This machine is only ever a test server: in clear, and out of reach of a proxy.
    let local = base_url.starts_with("http://127.0.0.1:");
    Agent::config_builder()
        .user_agent(concat!("Sillon/", env!("CARGO_PKG_VERSION")))
        .https_only(!local)
        .proxy(if local { None } else { Proxy::try_from_env() })
        // Following a redirect could hand the token to another host, and none is expected.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_global(Some(EXCHANGE_TIMEOUT))
        .build()
        .into()
}

/// The service gives durations in seconds. An absurd one must not overflow a later addition.
pub(crate) fn at_most_a_day(seconds: u64) -> Duration {
    Duration::from_secs(seconds).min(Duration::from_hours(24))
}

pub(crate) fn exchange(agent: &Agent, request: Request<&[u8]>) -> PortResult<Answer> {
    let mut response = agent.run(request).map_err(|error| failure(&error))?;
    let retry_after = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok()?.trim().parse().ok())
        .map_or(DEFAULT_RETRY_AFTER, at_most_a_day);
    let body = response.body_mut().with_config().limit(MAX_BODY).read_to_vec();
    Ok(Answer {
        status: response.status().as_u16(),
        retry_after,
        body: body.map_err(|error| failure(&error))?,
    })
}

/// The text of the error is left out when it can quote an address.
fn failure(error: &Error) -> PortError {
    match error {
        // How rustls reports a certificate it does not trust.
        Error::Io(cause) if cause.kind() == std::io::ErrorKind::InvalidData => {
            PortError::Protocol("invalid data or certificate".into())
        }
        Error::Io(_) | Error::Timeout(_) | Error::HostNotFound | Error::ConnectionFailed => {
            PortError::Offline
        }
        Error::BodyExceedsLimit(limit) => {
            PortError::Protocol(format!("answer larger than {limit} bytes"))
        }
        Error::Protocol(cause) => PortError::Protocol(format!("invalid HTTP: {cause}")),
        _ => PortError::Protocol("HTTP exchange failed".into()),
    }
}
