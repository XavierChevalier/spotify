use std::{
    collections::VecDeque,
    fmt,
    sync::{Arc, Mutex},
    thread::JoinHandle,
};

use percent_encoding::percent_decode_str;
use serde_json::{Value, json};
use tiny_http::{Header, Response, Server};

/// One scripted answer.
#[derive(Clone, Debug)]
pub struct Answer {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Answer {
    pub fn status(status: u16) -> Self {
        Self { status, headers: Vec::new(), body: Vec::new() }
    }

    pub fn json(value: &Value) -> Self {
        Self::status(200).body(value.to_string())
    }

    /// The shape of every refusal of the Web API. `reason` is only used by the player.
    pub fn refusal(status: u16, reason: Option<&str>) -> Self {
        let mut error = json!({ "status": status, "message": "Invented message" });
        if let Some(reason) = reason {
            error["reason"] = reason.into();
        }
        Self::status(status).body(json!({ "error": error }).to_string())
    }

    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

/// One request as the service received it.
#[derive(Clone, PartialEq, Eq)]
pub struct Seen {
    pub method: String,
    /// Still percent-encoded, without the query.
    pub path: String,
    /// Decoded, in order.
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl fmt::Debug for Seen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} {:?} {}", self.method, self.path, self.query, self.body)
    }
}

impl Seen {
    /// `"GET /albums/a?limit=50&offset=0"`, with the query decoded.
    pub fn line(&self) -> String {
        let query: Vec<_> =
            self.query.iter().map(|(name, value)| format!("{name}={value}")).collect();
        let mark = if query.is_empty() { "" } else { "?" };
        format!("{} {}{mark}{}", self.method, self.path, query.join("&"))
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        let found = self.headers.iter().find(|(other, _)| other.eq_ignore_ascii_case(name));
        found.map(|(_, value)| value.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).expect("the request has a JSON body")
    }

    /// The fields of a form-encoded body.
    pub fn form(&self) -> Vec<(String, String)> {
        pairs(&self.body)
    }

    fn receive(request: &mut tiny_http::Request) -> Self {
        let mut body = String::new();
        request.as_reader().read_to_string(&mut body).expect("a readable request");
        let (path, query) = request.url().split_once('?').unwrap_or((request.url(), ""));
        Self {
            method: request.method().to_string(),
            path: path.to_owned(),
            query: pairs(query),
            headers: request
                .headers()
                .iter()
                .map(|header| (header.field.to_string(), header.value.to_string()))
                .collect(),
            body,
        }
    }
}

fn pairs(text: &str) -> Vec<(String, String)> {
    let decode = |part: &str| percent_decode_str(part).decode_utf8().unwrap().into_owned();
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
        .map(|(name, value)| (decode(name), decode(value)))
        .collect()
}

/// A real HTTP server on a random local port. Gives its answers in order, then status 599.
pub struct TestServer {
    server: Arc<Server>,
    seen: Arc<Mutex<Vec<Seen>>>,
    thread: Option<JoinHandle<()>>,
}

impl TestServer {
    pub fn new(answers: impl IntoIterator<Item = Answer>) -> Self {
        let server = Arc::new(Server::http("127.0.0.1:0").expect("a free local port"));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut answers: VecDeque<_> = answers.into_iter().collect();
        let thread = std::thread::spawn({
            let (server, seen) = (Arc::clone(&server), Arc::clone(&seen));
            move || {
                for mut request in server.incoming_requests() {
                    seen.lock().unwrap().push(Seen::receive(&mut request));
                    let answer = answers.pop_front().unwrap_or_else(|| Answer::status(599));
                    let mut response =
                        Response::from_data(answer.body).with_status_code(answer.status);
                    for (name, value) in answer.headers {
                        response.add_header(Header::from_bytes(name, value).unwrap());
                    }
                    // A client that gave up (body too large) is not the server's problem.
                    let _ = request.respond(response);
                }
            }
        });
        Self { server, seen, thread: Some(thread) }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.server.server_addr())
    }

    /// Requests received so far.
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    /// [`Seen::line`] of every request.
    pub fn lines(&self) -> Vec<String> {
        self.seen().iter().map(Seen::line).collect()
    }

    /// The only request received.
    pub fn only(&self) -> Seen {
        let seen = self.seen();
        assert_eq!(seen.len(), 1, "one request expected: {seen:?}");
        seen[0].clone()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
