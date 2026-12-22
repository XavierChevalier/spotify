//! Receives the redirect at the end of an authorization, from the platform (`sillon://`) or from
//! the browser itself (a page of this machine).

use std::{
    fmt,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use sillon_application::ports::{
    AuthorizationScope, PortError, PortResult, RedirectListener, Secret,
};
use zeroize::Zeroizing;

use crate::oauth::ACCOUNT_REDIRECT_URI;

/// Port and path of [`IN_APP_REDIRECT_URI`](crate::IN_APP_REDIRECT_URI).
const PORT: u16 = 8898;
const PATH: &str = "/login";

/// Time the user has to sign in.
const PATIENCE: Duration = Duration::from_mins(10);

/// How often the server looks for a visitor. Unnoticeable, and no work worth mentioning.
const POLL: Duration = Duration::from_millis(50);

/// A visitor on the same machine has no reason to be slow.
const VISIT_TIMEOUT: Duration = Duration::from_secs(1);
const LONGEST_REQUEST: usize = 8 * 1024;

type OnRedirect = Box<dyn FnOnce(Secret) + Send>;

/// Waits for one redirect at a time.
pub struct Redirects {
    port: u16,
    patience: Duration,
    waiting: Mutex<Option<Waiting>>,
}

enum Waiting {
    /// For [`Redirects::deliver`].
    Platform(OnRedirect),
    Browser(LocalServer),
}

struct LocalServer {
    address: SocketAddr,
    /// Never used to send: the server stops when it is dropped.
    keep_open: Sender<()>,
    /// Disconnected once the port is free again.
    closed: Receiver<()>,
}

impl Default for Redirects {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Redirects {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Redirects").field("port", &self.port).finish_non_exhaustive()
    }
}

impl Redirects {
    pub fn new() -> Self {
        Self::with(PORT, PATIENCE)
    }

    /// Another port (0: any free one) and another time limit, for tests.
    pub fn with(port: u16, patience: Duration) -> Self {
        Self { port, patience, waiting: Mutex::new(None) }
    }

    /// Address of the local server while it waits for the browser.
    pub fn local_address(&self) -> Option<SocketAddr> {
        match &*self.waiting.lock() {
            Some(Waiting::Browser(server)) => server.is_open().then_some(server.address),
            _ => None,
        }
    }

    /// Called by the platform with every `sillon://` address it opens. Returns whether this one
    /// ended an authorization; any other is ignored, since any application can send one.
    pub fn deliver(&self, url: Secret) -> bool {
        let query = url.expose().strip_prefix(ACCOUNT_REDIRECT_URI).and_then(|rest| {
            // The service writes `sillon://callback/?code=…` for the address without a slash.
            query_of(rest.strip_prefix('/').unwrap_or(rest))
        });
        if !query.is_some_and(ends_authorization) {
            return false;
        }
        let mut waiting = self.waiting.lock();
        match waiting.take() {
            Some(Waiting::Platform(on_redirect)) => {
                // The callback may well start another authorization.
                drop(waiting);
                on_redirect(url);
                true
            }
            other => {
                *waiting = other;
                false
            }
        }
    }
}

impl RedirectListener for Redirects {
    fn listen(&self, scope: &AuthorizationScope, on_redirect: OnRedirect) -> PortResult<()> {
        self.cancel();
        let waiting = match scope {
            AuthorizationScope::Account { .. } => Waiting::Platform(on_redirect),
            AuthorizationScope::InAppPlayback => {
                let server = LocalServer::start(self.port, self.patience, on_redirect);
                Waiting::Browser(server.map_err(|error| {
                    PortError::Protocol(format!("local port {}: {error}", self.port))
                })?)
            }
        };
        *self.waiting.lock() = Some(waiting);
        Ok(())
    }

    fn cancel(&self) {
        let waiting = self.waiting.lock().take();
        if let Some(Waiting::Browser(LocalServer { keep_open, closed, .. })) = waiting {
            drop(keep_open);
            // Always ends with an error: the server only drops its side. The port is free then.
            let _ = closed.recv();
        }
    }
}

/// Whether a query is the end of an authorization, granted or not. `state` is left for the caller
/// to compare.
fn ends_authorization(query: &str) -> bool {
    let has = |name| {
        query.split('&').filter_map(|pair| pair.split_once('=')).any(|(other, _)| other == name)
    };
    has("state") && (has("code") || has("error"))
}

fn query_of(rest: &str) -> Option<&str> {
    rest.strip_prefix('?')
}

impl LocalServer {
    fn is_open(&self) -> bool {
        self.closed.try_recv() == Err(TryRecvError::Empty)
    }

    fn start(port: u16, patience: Duration, on_redirect: OnRedirect) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        // Waiting on the channel instead of on the socket makes the wait cancellable.
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let (keep_open, stop) = mpsc::channel();
        let (open, closed) = mpsc::channel();
        thread::Builder::new().name("redirect".into()).spawn(move || {
            let redirect = wait(&listener, address, &stop, patience);
            // In this order, and before the callback: it may cancel or listen again.
            drop(listener);
            drop(open);
            if let Some(url) = redirect {
                on_redirect(url);
            }
        })?;
        Ok(Self { address, keep_open, closed })
    }
}

/// Serves visitors until one brings the redirect, the time is up or `stop` is disconnected.
fn wait(
    listener: &TcpListener,
    address: SocketAddr,
    stop: &Receiver<()>,
    patience: Duration,
) -> Option<Secret> {
    let end = Instant::now() + patience;
    loop {
        let pause = if let Ok((visitor, _)) = listener.accept() {
            match serve(visitor, address) {
                Ok(None) => {}
                Ok(redirect) => return redirect,
                Err(error) => log::debug!("redirect server: {error}"),
            }
            // Others may be waiting already.
            Duration::ZERO
        } else {
            POLL
        };
        if stop.recv_timeout(pause) != Err(RecvTimeoutError::Timeout) || Instant::now() >= end {
            return None;
        }
    }
}

/// Answers one visitor. Returns the address it came with when it is the redirect, and nothing for
/// the icons and early connections browsers send on their own.
fn serve(mut visitor: TcpStream, address: SocketAddr) -> std::io::Result<Option<Secret>> {
    visitor.set_nonblocking(false)?;
    visitor.set_write_timeout(Some(VISIT_TIMEOUT))?;
    let request = read_request(&mut visitor)?;
    let target = std::str::from_utf8(&request).ok().and_then(target_of);
    let query = target.and_then(|target| target.strip_prefix(PATH)).and_then(query_of);
    if !query.is_some_and(ends_authorization) {
        visitor.write_all(NOT_FOUND.as_bytes())?;
        return Ok(None);
    }
    let redirect = target.map(|target| Secret::new(format!("http://{address}{target}")));
    // The redirect counts even if the browser is gone before it reads the page.
    if let Err(error) = write!(visitor, "{HEAD}Content-Length: {}\r\n\r\n{PAGE}", PAGE.len()) {
        log::debug!("redirect server: {error}");
    }
    Ok(redirect)
}

/// The head of the request: it has no body. The time counts for the whole visit, not for each read:
/// otherwise a visitor who sends one byte at a time would keep everyone else out.
fn read_request(visitor: &mut TcpStream) -> std::io::Result<Zeroizing<Vec<u8>>> {
    let mut request = Zeroizing::new(Vec::with_capacity(LONGEST_REQUEST));
    let mut chunk = Zeroizing::new([0; 1024]);
    let end = Instant::now() + VISIT_TIMEOUT;
    while !request.ends_with(b"\r\n\r\n") && request.len() + chunk.len() <= LONGEST_REQUEST {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        visitor.set_read_timeout(Some(left))?;
        match visitor.read(&mut *chunk)? {
            0 => break,
            count => request.extend_from_slice(&chunk[..count]),
        }
    }
    Ok(request)
}

/// `/login?code=…` in `GET /login?code=… HTTP/1.1`.
fn target_of(request: &str) -> Option<&str> {
    let (target, version) = request.lines().next()?.strip_prefix("GET ")?.split_once(' ')?;
    version.starts_with("HTTP/1.").then_some(target)
}

const NOT_FOUND: &str = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

const HEAD: &str = "HTTP/1.1 200 OK\r\n\
    Content-Type: text/html; charset=utf-8\r\n\
    Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
    Referrer-Policy: no-referrer\r\n\
    Cache-Control: no-store\r\n\
    Connection: close\r\n";

/// True whether the user accepted or refused: Sillon tells them what happened.
const PAGE: &str = include_str!("redirect.html");
