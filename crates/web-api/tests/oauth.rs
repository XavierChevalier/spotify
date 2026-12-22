use std::{sync::Arc, time::Duration};

use percent_encoding::percent_decode_str;
use serde_json::json;
use sillon_application::ports::{
    AuthorizationScope, IdentityProvider, IdentityProviders, PortError, Secret,
};
use sillon_web_api::{Accounts, is_valid_client_id};

use crate::support::{Answer, TestServer};

const CLIENT_ID: &str = "0123456789abcdef0123456789abcdef";

fn account(server_url: String) -> Arc<dyn IdentityProvider> {
    let scope = AuthorizationScope::Account { client_id: CLIENT_ID.into() };
    Accounts::new(server_url).provider(&scope)
}

fn in_app(server_url: String) -> Arc<dyn IdentityProvider> {
    Accounts::new(server_url).provider(&AuthorizationScope::InAppPlayback)
}

/// The value of a parameter of an authorization address, decoded.
fn parameter(url: &str, name: &str) -> String {
    let (_, query) = url.split_once('?').unwrap();
    let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    let (_, value) = pairs.find(|(other, _)| *other == name).unwrap();
    percent_decode_str(value).decode_utf8().unwrap().into_owned()
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect()
}

// --- Authorization address -----------------------------------------------------------------

#[test]
fn the_challenge_is_the_one_of_rfc_7636() {
    let verifier = Secret::new("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
    let url = in_app("https://accounts.test".into()).authorization_url("s", &verifier);
    assert_eq!(parameter(&url, "code_challenge"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    assert_eq!(parameter(&url, "code_challenge_method"), "S256");
    assert!(!url.contains(verifier.expose()));
}

#[test]
fn the_account_is_asked_for_with_the_users_own_client_id() {
    let url = account("https://accounts.test".into()).authorization_url("a&b=c", &Secret::new("v"));
    assert!(url.starts_with("https://accounts.test/authorize?"));
    assert_eq!(parameter(&url, "response_type"), "code");
    assert_eq!(parameter(&url, "client_id"), CLIENT_ID);
    assert_eq!(parameter(&url, "redirect_uri"), "sillon://callback");
    assert_eq!(parameter(&url, "state"), "a&b=c");
    let scope = parameter(&url, "scope");
    let mut permissions: Vec<_> = scope.split(' ').collect();
    permissions.sort_unstable();
    assert_eq!(
        permissions,
        [
            "playlist-modify-private",
            "playlist-modify-public",
            "playlist-read-collaborative",
            "playlist-read-private",
            "user-follow-modify",
            "user-follow-read",
            "user-library-modify",
            "user-library-read",
            "user-modify-playback-state",
            "user-read-currently-playing",
            "user-read-playback-state",
            "user-read-recently-played",
            "user-top-read",
        ]
    );
}

#[test]
fn in_app_playback_is_asked_for_with_the_identity_of_librespot() {
    let url = in_app("https://accounts.test".into()).authorization_url("s", &Secret::new("v"));
    assert_eq!(parameter(&url, "client_id"), "65b708073fc0480ea92a077233ca87bd");
    assert_eq!(parameter(&url, "redirect_uri"), "http://127.0.0.1:8898/login");
    assert_eq!(parameter(&url, "scope"), "streaming");
}

#[test]
fn a_client_id_is_32_hexadecimal_digits() {
    assert!(is_valid_client_id(CLIENT_ID));
    assert!(is_valid_client_id(&CLIENT_ID.to_uppercase()));
    for text in ["", &CLIENT_ID[1..], &format!("{CLIENT_ID}0"), &CLIENT_ID.replace('a', "g")] {
        assert!(!is_valid_client_id(text), "{text}");
    }
    assert!(!is_valid_client_id(&format!(" {}", &CLIENT_ID[1..])));
}

// --- Tokens --------------------------------------------------------------------------------

#[test]
fn a_code_is_traded_for_tokens() {
    let server = TestServer::new([Answer::json(&json!({
        "access_token": "acc", "token_type": "Bearer", "scope": "x", "expires_in": 1800,
        "refresh_token": "ref",
    }))]);
    let grant = account(server.url()).exchange(&Secret::new("c/1"), &Secret::new("ver")).unwrap();
    assert_eq!(grant.access.token.expose(), "acc");
    assert_eq!(grant.access.expires_in, Duration::from_mins(30));
    assert_eq!(grant.refresh, Some(Secret::new("ref")));

    let request = server.only();
    assert_eq!(request.line(), "POST /api/token");
    assert_eq!(request.header("content-type"), Some("application/x-www-form-urlencoded"));
    let expected = [
        ("grant_type", "authorization_code"),
        ("code", "c/1"),
        ("redirect_uri", "sillon://callback"),
        ("client_id", CLIENT_ID),
        ("code_verifier", "ver"),
    ];
    assert_eq!(request.form(), owned(&expected));
}

#[test]
fn a_token_never_lasts_more_than_a_day() {
    let answer = json!({ "access_token": "acc", "expires_in": u64::MAX });
    let server = TestServer::new([Answer::json(&answer)]);
    let grant = in_app(server.url()).refresh(&Secret::new("ref")).unwrap();
    assert_eq!(grant.access.expires_in, Duration::from_hours(24));
}

#[test]
fn a_refresh_may_keep_the_previous_refresh_token() {
    let server = TestServer::new([Answer::json(&json!({ "access_token": "acc" }))]);
    let grant = in_app(server.url()).refresh(&Secret::new("ref")).unwrap();
    assert_eq!(grant.refresh, None);
    assert_eq!(grant.access.expires_in, Duration::from_hours(1));
    let expected = [
        ("grant_type", "refresh_token"),
        ("refresh_token", "ref"),
        ("client_id", "65b708073fc0480ea92a077233ca87bd"),
    ];
    assert_eq!(server.only().form(), owned(&expected));
}

#[test]
fn a_dead_grant_means_signing_in_again_and_nothing_else_does() {
    let refused = |status, error: &str| {
        Answer::status(status).body(json!({ "error": error, "error_description": "x" }).to_string())
    };
    for (answer, expected) in [
        (refused(400, "invalid_grant"), PortError::Unauthorized),
        (refused(400, "invalid_client"), PortError::Unauthorized),
        (refused(401, "unauthorized_client"), PortError::Unauthorized),
        (refused(400, "invalid_request"), PortError::Protocol("token: status 400".into())),
        (Answer::status(503), PortError::Protocol("token: status 503".into())),
        (Answer::status(302), PortError::Protocol("token: status 302".into())),
        (
            Answer::status(429).header("Retry-After", "7"),
            PortError::RateLimited { retry_after: Duration::from_secs(7) },
        ),
    ] {
        let server = TestServer::new([answer.clone()]);
        assert_eq!(in_app(server.url()).refresh(&Secret::new("r")), Err(expected), "{answer:?}");
        assert_eq!(server.seen().len(), 1);
    }
}

#[test]
fn no_error_quotes_a_token() {
    for body in [
        r#"{"access_token":"hunter2","expires_in":"hunter2"}"#,
        r#"{"access_token":"hunter2""#,
        r#"["hunter2"]"#,
    ] {
        let server = TestServer::new([Answer::status(200).body(body)]);
        let error = in_app(server.url()).refresh(&Secret::new("hunter3")).unwrap_err();
        assert_eq!(error, PortError::Protocol("token: not a token".into()));
    }
}

#[test]
fn tokens_are_only_sent_over_a_secure_connection() {
    let result = in_app("http://accounts.test".into()).refresh(&Secret::new("r"));
    assert!(matches!(result, Err(PortError::Protocol(_))));
}
