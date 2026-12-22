use std::{
    io::{Read, Write},
    net::TcpStream,
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

use sillon_application::ports::{AuthorizationScope, PortError, RedirectListener, Secret};
use sillon_web_api::Redirects;

/// Never reached: long enough for the slowest machine.
const LONG: Duration = Duration::from_hours(1);

fn account() -> AuthorizationScope {
    AuthorizationScope::Account { client_id: String::new() }
}

/// Only reached by a test that fails.
const GUARD: Duration = Duration::from_secs(20);

/// Starts waiting. The receiver gets the redirect, or is disconnected when the wait is over.
fn listen(redirects: &Redirects, scope: &AuthorizationScope) -> Receiver<Secret> {
    let (sender, receiver) = mpsc::channel();
    redirects.listen(scope, Box::new(move |url| sender.send(url).unwrap())).unwrap();
    receiver
}

fn received(receiver: &Receiver<Secret>) -> String {
    receiver.recv_timeout(GUARD).unwrap().expose().to_owned()
}

fn is_over(receiver: &Receiver<Secret>) -> bool {
    receiver.recv_timeout(GUARD) == Err(RecvTimeoutError::Disconnected)
}

fn listen_in_app(redirects: &Redirects) -> (Receiver<Secret>, String) {
    let receiver = listen(redirects, &AuthorizationScope::InAppPlayback);
    (receiver, redirects.local_address().unwrap().to_string())
}

/// What a browser gets for a request to `address`.
fn visit(address: &str, request: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

fn get(address: &str, target: &str) -> String {
    visit(address, &format!("GET {target} HTTP/1.1\r\nHost: {address}\r\nAccept: */*\r\n\r\n"))
}

// --- From the browser ----------------------------------------------------------------------

#[test]
fn the_browser_brings_the_redirect_and_is_told_to_go_back() {
    let redirects = Redirects::with(0, LONG);
    let (receiver, address) = listen_in_app(&redirects);
    assert!(redirects.local_address().unwrap().ip().is_loopback());

    let page = get(&address, "/login?code=c%2F1&state=s");
    assert!(page.starts_with("HTTP/1.1 200 OK\r\n") && page.contains("go back to Sillon"));
    assert!(!page.contains("c%2F1"));
    let (head, body) = page.split_once("\r\n\r\n").unwrap();
    assert!(head.ends_with(&format!("Content-Length: {}", body.len())), "{head}");
    assert_eq!(received(&receiver), format!("http://{address}/login?code=c%2F1&state=s"));
}

#[test]
fn a_visitor_who_never_finishes_does_not_keep_the_browser_waiting() {
    let redirects = Redirects::with(0, LONG);
    let (receiver, address) = listen_in_app(&redirects);
    let mut slow = TcpStream::connect(&address).unwrap();
    let talker = thread::spawn(move || {
        // Always something to read, never the end. Stops when the server hangs up.
        while slow.write_all(b"x").is_ok() {
            thread::sleep(Duration::from_millis(50));
        }
    });

    get(&address, "/login?code=c&state=s");
    assert!(received(&receiver).ends_with("code=c&state=s"));
    talker.join().unwrap();
}

#[test]
fn a_refusal_of_the_user_is_a_redirect_too() {
    let redirects = Redirects::with(0, LONG);
    let (receiver, address) = listen_in_app(&redirects);
    get(&address, "/login?error=access_denied&state=s");
    assert!(received(&receiver).ends_with("/login?error=access_denied&state=s"));
}

#[test]
fn stray_requests_do_not_end_the_wait() {
    let redirects = Redirects::with(0, LONG);
    let (receiver, address) = listen_in_app(&redirects);
    for target in [
        "/favicon.ico",
        "/",
        "/login",
        "/login?",
        "/login?code=c",
        "/login?state=s",
        "/login?barcode=c&state=s",
        "/login/more?code=c&state=s",
        "/other?code=c&state=s",
    ] {
        assert!(get(&address, target).starts_with("HTTP/1.1 404 "), "{target}");
    }
    for request in [
        "POST /login?code=c&state=s HTTP/1.1\r\n\r\n",
        "GET /login?code=c&state=s\r\n\r\n",
        "\r\n\r\n",
    ] {
        assert!(visit(&address, request).starts_with("HTTP/1.1 404 "), "{request:?}");
    }
    // Browsers open connections in advance and may never use them.
    drop(TcpStream::connect(&address).unwrap());
    assert!(receiver.try_recv().is_err());

    get(&address, "/login?code=c&state=s");
    received(&receiver);
}

#[test]
fn an_endless_request_is_cut() {
    let redirects = Redirects::with(0, LONG);
    let (receiver, address) = listen_in_app(&redirects);
    let mut stream = TcpStream::connect(&address).unwrap();
    // The server stops reading at 8 kB: what it does not read may fail to be written.
    let _ = stream.write_all(&vec![b'x'; 64 * 1024]);
    get(&address, "/login?code=c&state=s");
    received(&receiver);
}

#[test]
fn only_one_redirect_is_accepted() {
    let redirects = Redirects::with(0, LONG);
    let (receiver, address) = listen_in_app(&redirects);
    get(&address, "/login?code=c&state=s");
    received(&receiver);
    // The port is closed before the redirect is handed over.
    assert_eq!(redirects.local_address(), None);
}

#[test]
fn the_wait_ends_when_the_time_is_up() {
    let redirects = Redirects::with(0, Duration::ZERO);
    let (receiver, _) = listen_in_app(&redirects);
    assert!(is_over(&receiver));
}

#[test]
fn cancelling_closes_the_port_at_once() {
    let redirects = Redirects::with(0, LONG);
    let (receiver, address) = listen_in_app(&redirects);
    redirects.cancel();
    assert!(TcpStream::connect(&address).is_err());
    assert!(is_over(&receiver));
    assert_eq!(redirects.local_address(), None);
    redirects.cancel();
}

#[test]
fn a_later_wait_takes_the_same_port_over() {
    let free = Redirects::with(0, LONG);
    let (_, address) = listen_in_app(&free);
    free.cancel();
    let port = address.rsplit_once(':').unwrap().1.parse().unwrap();

    let redirects = Redirects::with(port, LONG);
    let (first, _) = listen_in_app(&redirects);
    let (second, _) = listen_in_app(&redirects);
    assert!(is_over(&first));
    get(&address, "/login?code=c&state=s");
    received(&second);
}

#[test]
fn a_busy_port_is_an_error() {
    let busy = Redirects::with(0, LONG);
    listen_in_app(&busy);
    let port = busy.local_address().unwrap().port();
    let result = Redirects::with(port, LONG)
        .listen(&AuthorizationScope::InAppPlayback, Box::new(|_| unreachable!()));
    assert!(matches!(result, Err(PortError::Protocol(_))));
}

#[test]
fn the_callback_may_cancel_or_listen_again() {
    let redirects = Arc::new(Redirects::with(0, LONG));
    let (done, finished) = mpsc::channel();
    let again = Arc::clone(&redirects);
    let on_redirect = Box::new(move |_| {
        again.cancel();
        again.listen(&AuthorizationScope::InAppPlayback, Box::new(|_| {})).unwrap();
        done.send(()).unwrap();
    });
    redirects.listen(&AuthorizationScope::InAppPlayback, on_redirect).unwrap();
    get(&redirects.local_address().unwrap().to_string(), "/login?code=c&state=s");
    finished.recv_timeout(GUARD).unwrap();
    assert!(redirects.local_address().is_some());
}

// --- From the platform ---------------------------------------------------------------------

#[test]
fn the_platform_delivers_the_redirect_of_the_account() {
    let redirects = Redirects::with(0, LONG);
    let receiver = listen(&redirects, &account());
    assert_eq!(redirects.local_address(), None);
    assert!(redirects.deliver(Secret::new("sillon://callback?code=c&state=s")));
    assert_eq!(received(&receiver), "sillon://callback?code=c&state=s");
    // Once.
    assert!(!redirects.deliver(Secret::new("sillon://callback?code=c&state=s")));
}

#[test]
fn addresses_that_are_not_the_redirect_are_ignored() {
    let redirects = Redirects::with(0, LONG);
    let receiver = listen(&redirects, &account());
    for url in [
        "",
        "sillon://callback",
        "sillon://callback?code=c",
        "sillon://callback?state=s",
        "sillon://callback.test?code=c&state=s",
        "sillon://callback/other?code=c&state=s",
        "sillon://callback//?code=c&state=s",
        "sillon://other?code=c&state=s",
        "https://callback?code=c&state=s",
    ] {
        assert!(!redirects.deliver(Secret::new(url)), "{url}");
    }
    assert!(redirects.deliver(Secret::new("sillon://callback?error=access_denied&state=s")));
    received(&receiver);
}

#[test]
fn the_platform_delivers_nothing_when_nobody_waits_for_it() {
    let url = || Secret::new("sillon://callback?code=c&state=s");
    let redirects = Redirects::with(0, LONG);
    assert!(!redirects.deliver(url()));

    let receiver = listen(&redirects, &account());
    redirects.cancel();
    assert!(!redirects.deliver(url()));
    assert!(is_over(&receiver));

    let (receiver, address) = listen_in_app(&redirects);
    assert!(!redirects.deliver(url()));
    // The browser is still waited for.
    get(&address, "/login?code=c&state=s");
    received(&receiver);
}

#[test]
fn the_account_redirect_is_recognized_with_or_without_a_slash() {
    for url in [
        "sillon://callback?code=c&state=s",
        "sillon://callback/?code=c&state=s",
        "sillon://callback/?error=access_denied&state=s",
        "sillon://callback/?state=s&code=c#",
    ] {
        let redirects = Redirects::with(0, LONG);
        let receiver = listen(&redirects, &account());
        assert!(redirects.deliver(Secret::new(url)), "{url} was ignored");
        assert_eq!(received(&receiver), url);
    }
}
