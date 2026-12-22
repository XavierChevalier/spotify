//! What every call has in common: authorization, retries, limits and errors.

use std::{net::TcpListener, time::Duration};

use sillon_application::ports::{Catalog, PortError, RemoteLibrary, RemotePlayer};
use sillon_web_api::ApiClient;

use crate::support::{Answer, TestServer, Tokens, json, service};

fn ok() -> Answer {
    Answer::json(&json::track("a"))
}

fn is_protocol<T>(result: &Result<T, PortError>) -> bool {
    matches!(result, Err(PortError::Protocol(_)))
}

#[test]
fn a_request_carries_the_token_and_names_the_app() {
    let (server, client) = service([ok()]);
    client.track(&"a".into()).unwrap();
    let request = server.only();
    assert_eq!(request.header("authorization"), Some("Bearer token-1"));
    assert!(request.header("user-agent").unwrap().starts_with("Sillon/"));
}

#[test]
fn a_rejected_token_is_replaced_once_and_the_call_succeeds() {
    let (server, client) = service([Answer::refusal(401, None), ok()]);
    assert!(client.track(&"a".into()).is_ok());
    let tokens: Vec<_> =
        server.seen().iter().map(|r| r.header("authorization").unwrap().to_owned()).collect();
    assert_eq!(tokens, ["Bearer token-1", "Bearer token-2"]);
}

#[test]
fn a_second_rejection_means_signed_out() {
    let (server, client) = service([Answer::refusal(401, None), Answer::refusal(401, None)]);
    assert_eq!(client.track(&"a".into()), Err(PortError::Unauthorized));
    assert_eq!(server.seen().len(), 2);
}

#[test]
fn without_a_token_nothing_is_sent() {
    let server = TestServer::new([]);
    let client = ApiClient::new(server.url(), Tokens::up_to(0));
    assert_eq!(client.track(&"a".into()), Err(PortError::Unauthorized));
    assert!(server.seen().is_empty());
}

#[test]
fn refusals_become_errors_the_use_cases_can_act_on() {
    let premium_text =
        r#"{"error":{"status":403,"message":"Active Premium subscription required"}}"#;
    for (answer, expected) in [
        (Answer::refusal(403, None), PortError::Forbidden),
        (Answer::refusal(403, Some("RESTRICTION_VIOLATED")), PortError::Forbidden),
        (Answer::refusal(403, Some("PREMIUM_REQUIRED")), PortError::PremiumRequired),
        (Answer::status(403).body(premium_text), PortError::PremiumRequired),
        (Answer::status(403).body("not even JSON"), PortError::Forbidden),
        (Answer::refusal(404, None), PortError::NotFound),
        (Answer::refusal(404, Some("NO_ACTIVE_DEVICE")), PortError::NoActiveDevice),
        (Answer::status(404), PortError::NotFound),
    ] {
        let (_server, client) = service([answer.clone()]);
        assert_eq!(client.pause(), Err(expected), "{answer:?}");
    }
}

#[test]
fn an_unexpected_status_is_reported_without_the_words_of_the_service() {
    let answer = Answer::status(400).body(r#"{"error":{"message":"bad token-1"}}"#);
    let (_server, client) = service([answer]);
    let error = client.track(&"a".into()).unwrap_err();
    assert_eq!(error, PortError::Protocol("GET /tracks/a: status 400".into()));
}

#[test]
fn a_short_rate_limit_is_waited_out_once() {
    let busy = || Answer::refusal(429, None).header("Retry-After", "0");
    let (server, client) = service([busy(), ok()]);
    assert!(client.track(&"a".into()).is_ok());
    assert_eq!(server.seen().len(), 2);

    let (server, client) = service([busy(), busy()]);
    let expected = PortError::RateLimited { retry_after: Duration::ZERO };
    assert_eq!(client.track(&"a".into()), Err(expected));
    assert_eq!(server.seen().len(), 2);
}

#[test]
fn a_long_rate_limit_is_reported_at_once() {
    let (server, client) = service([Answer::refusal(429, None).header("Retry-After", "37")]);
    let expected = PortError::RateLimited { retry_after: Duration::from_secs(37) };
    assert_eq!(client.track(&"a".into()), Err(expected));
    assert_eq!(server.seen().len(), 1);
}

#[test]
fn an_absurd_rate_limit_is_cut_to_a_day() {
    let forever = Answer::refusal(429, None).header("Retry-After", &u64::MAX.to_string());
    let (_server, client) = service([forever]);
    let expected = PortError::RateLimited { retry_after: Duration::from_hours(24) };
    assert_eq!(client.track(&"a".into()), Err(expected));
}

#[test]
fn a_rate_limit_without_a_delay_gets_a_cautious_one() {
    let (_server, client) = service([Answer::refusal(429, None)]);
    let expected = PortError::RateLimited { retry_after: Duration::from_secs(30) };
    assert_eq!(client.track(&"a".into()), Err(expected));
}

#[test]
fn a_server_failure_is_retried_once() {
    let (server, client) = service([Answer::status(503), ok()]);
    assert!(client.track(&"a".into()).is_ok());
    assert_eq!(server.seen().len(), 2);

    let (server, client) = service([Answer::status(503), Answer::status(502)]);
    assert!(is_protocol(&client.track(&"a".into())));
    assert_eq!(server.seen().len(), 2);
}

#[test]
fn a_command_that_would_act_twice_is_not_retried() {
    let (server, client) = service([Answer::status(503), Answer::status(204)]);
    assert!(is_protocol(&client.next()));
    assert_eq!(server.lines(), ["POST /me/player/next"]);
}

#[test]
fn each_remedy_is_still_available_after_another() {
    let answers = [Answer::refusal(401, None), Answer::status(500), ok()];
    let (server, client) = service(answers);
    assert!(client.track(&"a".into()).is_ok());
    assert_eq!(server.seen().len(), 3);
}

#[test]
fn no_connection_means_offline() {
    // Bound, then released: nobody listens there any more.
    let address = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let client = ApiClient::new(format!("http://{address}"), Tokens::up_to(1));
    assert_eq!(client.track(&"a".into()), Err(PortError::Offline));
}

#[test]
fn a_connection_cut_before_the_answer_means_offline() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client =
        ApiClient::new(format!("http://{}", listener.local_addr().unwrap()), Tokens::up_to(1));
    let server = std::thread::spawn(move || drop(listener.accept().unwrap()));
    assert_eq!(client.track(&"a".into()), Err(PortError::Offline));
    server.join().unwrap();
}

#[test]
fn an_answer_that_is_not_the_expected_json_is_a_protocol_error() {
    for body in ["", "<html>", "[]", r#"{"id":7}"#, "{}"] {
        let (_server, client) = service([Answer::status(200).body(body)]);
        let error = client.track(&"a".into()).unwrap_err();
        assert!(matches!(&error, PortError::Protocol(text) if text.starts_with("GET /tracks/a: ")));
    }
}

#[test]
fn an_oversized_answer_is_refused() {
    let of_size = |size: usize| {
        let mut body = json::track("a").to_string().into_bytes();
        body.resize(size, b' ');
        let (_server, client) = service([Answer::status(200).body(body)]);
        client.track(&"a".into())
    };
    let limit = 8 * 1024 * 1024;
    assert!(of_size(limit).is_ok());
    assert!(is_protocol(&of_size(limit + 1)));
}

#[test]
fn redirects_are_not_followed_so_the_token_stays_with_its_host() {
    let elsewhere = TestServer::new([ok()]);
    let (_server, client) =
        service([Answer::status(302).header("Location", format!("{}/tracks/a", elsewhere.url()))]);
    assert!(is_protocol(&client.track(&"a".into())));
    assert!(elsewhere.seen().is_empty());
}

#[test]
fn a_token_never_travels_in_clear_outside_this_machine() {
    let client = ApiClient::new("http://api.test", Tokens::up_to(1));
    assert!(is_protocol(&client.track(&"a".into())));
}

#[test]
fn an_identifier_cannot_change_the_address() {
    let (server, client) = service([ok()]);
    client.track(&"../me?x=1#".into()).unwrap();
    assert_eq!(server.lines(), ["GET /tracks/%2E%2E%2Fme%3Fx%3D1%23?market=from_token"]);
}

#[test]
fn the_token_shows_in_no_text() {
    let answers = [400, 403, 404, 429, 400].map(|status| {
        Answer::status(status).body(r#"{"error":{"message":"token-1","reason":"token-1"}}"#)
    });
    let count = answers.len();
    let (_server, client) = service(answers);
    let errors: Vec<_> = (0..count).map(|_| client.profile().unwrap_err()).collect();
    for text in errors.iter().map(|error| format!("{error} {error:?}")) {
        assert!(!text.contains("token-"), "{text}");
    }
    assert!(!format!("{client:?}").contains("token-"));
}
