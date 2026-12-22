//! Reusable credentials, as the text kept by the platform keystore.

use librespot_core::authentication::Credentials;
use librespot_protocol::authentication::AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS;
use sillon_application::ports::{PortError, PortResult, Secret};

/// `username` and `auth_data` as the access point returned them after a successful login.
pub(crate) fn to_secret(username: String, auth_data: Vec<u8>) -> PortResult<Secret> {
    let credentials = Credentials {
        username: Some(username),
        auth_type: AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS,
        auth_data,
    };
    serde_json::to_string(&credentials)
        .map(Secret::new)
        .map_err(|_| PortError::Protocol("credentials cannot be serialized".into()))
}

/// Text that cannot be read back is as good as expired: the user signs in again.
pub(crate) fn from_secret(secret: &Secret) -> PortResult<Credentials> {
    serde_json::from_str(secret.expose()).map_err(|_| PortError::Unauthorized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_survive_storage() {
        let secret = to_secret("ana".into(), vec![0, 159, 255]).unwrap();
        let credentials = from_secret(&secret).unwrap();
        assert_eq!(credentials.username.as_deref(), Some("ana"));
        assert_eq!(credentials.auth_type, AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS);
        assert_eq!(credentials.auth_data, [0, 159, 255]);
    }

    #[test]
    fn unreadable_credentials_ask_for_a_new_sign_in() {
        for text in ["", "{}", "not json", r#"{"username":"ana","auth_type":1,"auth_data":"%"}"#] {
            let result = from_secret(&Secret::new(text));
            assert_eq!(result.err(), Some(PortError::Unauthorized), "{text:?}");
        }
    }
}
