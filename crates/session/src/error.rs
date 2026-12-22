//! Turns librespot errors into [`PortError`]s.
//!
//! librespot reuses the same error kinds for unrelated causes (a refused audio key is
//! "unavailable", like a lost connection), so the concrete error is looked at first. Its text is
//! never copied into a [`PortError`]: some of them quote the answer of the service.

use std::io;

use librespot_core::{
    Error,
    audio_key::AudioKeyError,
    error::ErrorKind,
    http_client::{HttpClientError, RATE_LIMIT_INTERVAL},
    mercury::MercuryError,
};
use sillon_application::ports::PortError;

/// Why a request failed, seen from the session that carried it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CallError {
    pub error: PortError,
    /// The session is dead, or behaves as if it were: a new one may do better.
    pub session_lost: bool,
}

impl CallError {
    pub const fn session_lost(error: PortError) -> Self {
        Self { error, session_lost: true }
    }
}

impl From<PortError> for CallError {
    fn from(error: PortError) -> Self {
        Self { error, session_lost: false }
    }
}

/// Failure of an HTTP request to the service or to its CDN.
pub(crate) fn http_error(operation: &str, error: &Error) -> CallError {
    if let Some(HttpClientError::StatusCode(status)) = error.error.downcast_ref() {
        return status_error(operation, status.as_u16());
    }
    if let Some(error) = error.error.downcast_ref::<io::Error>() {
        return io_error(error).into();
    }
    match error.kind {
        // With HTTP statuses out of the way, only transport failures are "unknown".
        ErrorKind::Unavailable
        | ErrorKind::DeadlineExceeded
        | ErrorKind::Aborted
        | ErrorKind::Cancelled
        | ErrorKind::DataLoss
        | ErrorKind::Unknown => PortError::Offline.into(),
        ErrorKind::ResourceExhausted => rate_limited().into(),
        kind => PortError::Protocol(format!("{operation}: {kind}")).into(),
    }
}

/// Failure of a request carried by the access point connection: audio keys and Mercury.
pub(crate) fn access_point_error(operation: &str, error: &Error) -> CallError {
    if let Some(error) = error.error.downcast_ref::<AudioKeyError>() {
        return match error {
            AudioKeyError::AesKey => PortError::NativePlaybackRefused.into(),
            // A connection cut by a change of network is only noticed after a minute. Until then
            // it swallows requests, so silence means a dead session more often than a slow one.
            AudioKeyError::Timeout | AudioKeyError::Channel => {
                CallError::session_lost(PortError::Offline)
            }
            AudioKeyError::Packet(_) | AudioKeyError::Sequence(_) => {
                PortError::Protocol(format!("{operation}: unexpected packet")).into()
            }
        };
    }
    if let Some(MercuryError::Response(response)) = error.error.downcast_ref() {
        let status = u16::try_from(response.status_code).unwrap_or_default();
        return status_error(operation, status);
    }
    // What remains are the closed channels librespot leaves behind when a session ends.
    CallError::session_lost(PortError::Offline)
}

/// Failure to open a session.
pub(crate) fn login_error(error: &Error) -> PortError {
    if error.kind != ErrorKind::PermissionDenied {
        return http_error("login", error).error;
    }
    // The reason is only public as text: librespot keeps the type of this error private.
    let reason = error.error.to_string();
    let says = |text| reason.contains(text);
    if says("Premium account required") {
        PortError::PremiumRequired
    } else if says("Try another access point") {
        PortError::Offline
    } else if says("Travel restriction") || says("Application banned") || says("Invalid app key") {
        PortError::Forbidden
    } else {
        PortError::Unauthorized
    }
}

/// Failure of the local copy of a stream, or of the connection behind it.
pub(crate) fn io_error(error: &io::Error) -> PortError {
    use io::ErrorKind as Kind;
    match error.kind() {
        Kind::NotFound
        | Kind::PermissionDenied
        | Kind::AlreadyExists
        | Kind::StorageFull
        | Kind::QuotaExceeded
        | Kind::ReadOnlyFilesystem => storage_error(error),
        _ => PortError::Offline,
    }
}

/// Failure of an operation that only touches the local disk.
pub(crate) fn storage_error(error: &io::Error) -> PortError {
    PortError::Storage(error.kind().to_string())
}

fn status_error(operation: &str, status: u16) -> CallError {
    match status {
        // Tokens belong to the session: a new one brings fresh tokens.
        401 => CallError::session_lost(PortError::Unauthorized),
        402 | 403 => PortError::Forbidden.into(),
        404 | 410 => PortError::NotFound.into(),
        429 => rate_limited().into(),
        status => PortError::Protocol(format!("{operation}: status {status}")).into(),
    }
}

/// librespot waits by itself for short delays and does not report longer ones.
const fn rate_limited() -> PortError {
    PortError::RateLimited { retry_after: RATE_LIMIT_INTERVAL }
}

#[cfg(test)]
mod tests {
    use librespot_core::{mercury::MercuryResponse, session::SessionError};
    use librespot_protocol::keyexchange::{APLoginFailed, ErrorCode};

    use super::*;

    fn http(status: u16) -> Error {
        HttpClientError::StatusCode(status.try_into().unwrap()).into()
    }

    fn mercury(status_code: i32) -> Error {
        MercuryError::Response(MercuryResponse {
            uri: "hm://test".into(),
            status_code,
            payload: vec![b"s3cret".to_vec()],
        })
        .into()
    }

    /// The very error librespot returns when the access point answers `code`.
    fn refused_login(code: ErrorCode) -> Error {
        let mut answer = APLoginFailed::new();
        answer.set_error_code(code);
        match SessionError::AuthenticationError(answer.into()) {
            SessionError::AuthenticationError(error) => error.into(),
            other => panic!("not a login failure: {other}"),
        }
    }

    #[test]
    fn a_refused_key_is_told_apart_from_a_lost_connection() {
        let error = |error: AudioKeyError| access_point_error("audio key", &error.into());
        assert_eq!(error(AudioKeyError::AesKey), PortError::NativePlaybackRefused.into());
        assert_eq!(error(AudioKeyError::Timeout), CallError::session_lost(PortError::Offline));
        assert_eq!(error(AudioKeyError::Channel), CallError::session_lost(PortError::Offline));
        assert!(matches!(error(AudioKeyError::Packet(1)).error, PortError::Protocol(_)));
    }

    #[test]
    fn a_closed_access_point_connection_means_the_session_is_lost() {
        let lost = CallError::session_lost(PortError::Offline);
        assert_eq!(access_point_error("radio", &SessionError::NotConnected.into()), lost);
        assert_eq!(access_point_error("radio", &Error::internal("channel closed")), lost);
    }

    #[test]
    fn statuses_mean_the_same_over_http_and_mercury() {
        for (status, expected) in [
            (401, CallError::session_lost(PortError::Unauthorized)),
            (403, PortError::Forbidden.into()),
            (404, PortError::NotFound.into()),
            (429, PortError::RateLimited { retry_after: RATE_LIMIT_INTERVAL }.into()),
            (503, PortError::Protocol("test: status 503".into()).into()),
        ] {
            assert_eq!(http_error("test", &http(status)), expected, "HTTP {status}");
            let error = access_point_error("test", &mercury(i32::from(status)));
            assert_eq!(error, expected, "Mercury {status}");
        }
    }

    #[test]
    fn transport_failures_mean_offline() {
        for error in [
            Error::unavailable("no route"),
            Error::deadline_exceeded("slow"),
            Error::aborted("reset"),
            Error::unknown("connection closed"),
            io::Error::from(io::ErrorKind::ConnectionReset).into(),
        ] {
            assert_eq!(http_error("test", &error), PortError::Offline.into(), "{error:?}");
        }
    }

    #[test]
    fn a_full_disk_is_not_mistaken_for_a_network_failure() {
        let error = Error::from(io::Error::from(io::ErrorKind::StorageFull));
        assert!(matches!(http_error("test", &error).error, PortError::Storage(_)));
    }

    #[test]
    fn the_reason_of_a_refused_login_is_kept() {
        for (code, expected) in [
            (ErrorCode::BadCredentials, PortError::Unauthorized),
            (ErrorCode::CouldNotValidateCredentials, PortError::Unauthorized),
            (ErrorCode::PremiumAccountRequired, PortError::PremiumRequired),
            (ErrorCode::TravelRestriction, PortError::Forbidden),
            (ErrorCode::ApplicationBanned, PortError::Forbidden),
            (ErrorCode::TryAnotherAP, PortError::Offline),
        ] {
            assert_eq!(login_error(&refused_login(code)), expected, "{code:?}");
        }
        assert_eq!(login_error(&Error::unavailable("no route")), PortError::Offline);
    }

    #[test]
    fn the_text_of_an_answer_never_ends_up_in_an_error() {
        for error in [
            http_error("test", &Error::failed_precondition("s3cret")),
            access_point_error("test", &mercury(500)),
        ] {
            assert!(!format!("{error:?}").contains("s3cret"), "{error:?}");
        }
    }
}
