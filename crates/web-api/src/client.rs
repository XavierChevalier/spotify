use std::{
    fmt::{self, Display},
    iter,
    sync::Arc,
    thread,
};

use serde_json::{Value, json};
use sillon_application::ports::{AccessTokens, PortError, PortResult, Secret};
use ureq::{
    Agent,
    http::{HeaderValue, Method, Request as HttpRequest, header},
};
use zeroize::Zeroizing;

use crate::{
    http::{self, Answer, escape},
    parse::{self, Listing},
    retry::Retries,
};

/// Address of the service, for [`ApiClient::new`].
pub const API_URL: &str = "https://api.spotify.com/v1";

/// Largest page every listing accepts.
pub(crate) const PAGE_SIZE: usize = 50;

/// Several times the largest playlist: only stops a service that announces pages without end.
const LONGEST_LISTING: usize = 50_000;

/// A call to the service, ready to be sent as many times as needed.
#[derive(Clone)]
pub(crate) struct Request {
    method: Method,
    path: String,
    query: String,
    body: Option<Value>,
    repeatable: bool,
}

impl Request {
    pub fn get<const N: usize>(path: [&str; N]) -> Self {
        Self::new(Method::GET, path, None, true)
    }

    pub fn put<const N: usize>(path: [&str; N]) -> Self {
        Self::new(Method::PUT, path, Some(json!({})), true)
    }

    pub fn delete<const N: usize>(path: [&str; N]) -> Self {
        Self::new(Method::DELETE, path, Some(json!({})), true)
    }

    /// The service adds or moves something each time it gets one.
    pub fn post<const N: usize>(path: [&str; N]) -> Self {
        Self::new(Method::POST, path, Some(json!({})), false)
    }

    /// Writes carry an empty object when they have nothing to say: the service insists on a body.
    fn new<const N: usize>(
        method: Method,
        segments: [&str; N],
        body: Option<Value>,
        repeatable: bool,
    ) -> Self {
        let mut path = String::new();
        for segment in segments {
            path.push('/');
            path.extend(escape(segment));
        }
        Self { method, path, query: String::new(), body, repeatable }
    }

    #[must_use]
    pub fn query(mut self, name: &str, value: impl Display) -> Self {
        self.query.push(if self.query.is_empty() { '?' } else { '&' });
        self.query.push_str(name);
        self.query.push('=');
        self.query.extend(escape(&value.to_string()));
        self
    }

    /// Asks which tracks this account can play: the service only says it for a given market.
    #[must_use]
    pub fn for_my_market(self) -> Self {
        self.query("market", "from_token")
    }

    #[must_use]
    pub fn json(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }

    /// Says that sending this twice does more than sending it once, whatever its method.
    #[must_use]
    pub fn not_repeatable(mut self) -> Self {
        self.repeatable = false;
        self
    }
}

/// Method and path, for error texts. The query stays out: it can hold what the user typed.
impl Display for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.method, self.path)
    }
}

/// The Web API, called on behalf of the signed-in user.
///
/// Implements the `Catalog`, `RemoteLibrary`, `PlaylistEditor`, `History` and `RemotePlayer`
/// ports. Every call blocks, for thirty seconds at most per exchange.
pub struct ApiClient {
    agent: Agent,
    base_url: String,
    tokens: Arc<dyn AccessTokens>,
}

impl fmt::Debug for ApiClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiClient").field("base_url", &self.base_url).finish_non_exhaustive()
    }
}

impl ApiClient {
    /// `base_url` is [`API_URL`], except in tests.
    pub fn new(base_url: impl Into<String>, tokens: Arc<dyn AccessTokens>) -> Self {
        let base_url = base_url.into();
        Self { agent: http::agent(&base_url), base_url, tokens }
    }

    /// Sends a request and gives the body of the answer to `parse`.
    pub(crate) fn read<T>(
        &self,
        request: &Request,
        parse: impl FnOnce(&[u8]) -> PortResult<T>,
    ) -> PortResult<T> {
        parse(&self.send(request)?).map_err(|error| match error {
            PortError::Protocol(text) => PortError::Protocol(format!("{request}: {text}")),
            other => other,
        })
    }

    /// Sends a request and returns the body of the answer, empty when there is nothing to say.
    pub(crate) fn send(&self, request: &Request) -> PortResult<Vec<u8>> {
        let mut retries = Retries::default();
        loop {
            let token = self.tokens.access_token()?;
            let answer = self.exchange(request, &token)?;
            if answer.is_success() {
                return Ok(answer.body);
            }
            if answer.status == 401 {
                self.tokens.reject(&token);
            }
            match retries.after(answer.status, answer.retry_after, request.repeatable) {
                Some(wait) => {
                    log::debug!("{request}: status {}, trying again", answer.status);
                    thread::sleep(wait);
                }
                None => return Err(refusal(request, &answer)),
            }
        }
    }

    fn exchange(&self, request: &Request, token: &Secret) -> PortResult<Answer> {
        let bearer = Zeroizing::new(format!("Bearer {}", token.expose()));
        let mut bearer = HeaderValue::from_str(&bearer)
            .map_err(|_| PortError::Protocol("unusable access token".into()))?;
        bearer.set_sensitive(true);
        let mut builder = HttpRequest::builder()
            .method(request.method.clone())
            .uri(format!("{}{}{}", self.base_url, request.path, request.query))
            .header(header::AUTHORIZATION, bearer);
        let mut body = String::new();
        if let Some(json) = &request.body {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            body = json.to_string();
        }
        let request = builder
            .body(body.as_bytes())
            .map_err(|_| PortError::Protocol(format!("{request}: unusable request")))?;
        http::exchange(&self.agent, request)
    }

    // --- Listings --------------------------------------------------------------------------

    /// One page of a listing, from the entry at `offset`.
    pub(crate) fn page<T>(
        &self,
        listing: &Request,
        offset: usize,
        parse: impl FnOnce(&[u8]) -> PortResult<Listing<T>>,
    ) -> PortResult<Listing<T>> {
        let request = listing.clone().query("limit", PAGE_SIZE).query("offset", offset);
        self.read(&request, parse)
    }

    /// The pages of a listing until its end, read as they are asked for. `first` is the page the
    /// parent resource came with, if any.
    pub(crate) fn pages<'a, T: 'a>(
        &'a self,
        first: Option<Listing<T>>,
        listing: Request,
        parse: impl Fn(&[u8]) -> PortResult<Listing<T>> + 'a,
    ) -> impl Iterator<Item = PortResult<Vec<Option<T>>>> + 'a {
        let mut first = first;
        let mut next = Some(0);
        iter::from_fn(move || {
            let offset = next.take()?;
            let page = first.take().map_or_else(|| self.page(&listing, offset, &parse), Ok);
            Some(page.map(|page| {
                next = page.next_offset(offset).filter(|offset| *offset < LONGEST_LISTING);
                page.entries
            }))
        })
    }

    /// Everything Sillon can use in a listing.
    pub(crate) fn whole<T>(
        &self,
        first: Option<Listing<T>>,
        listing: Request,
        parse: impl Fn(&[u8]) -> PortResult<Listing<T>>,
    ) -> PortResult<Vec<T>> {
        let mut items = Vec::new();
        for page in self.pages(first, listing, parse) {
            items.extend(page?.into_iter().flatten());
        }
        Ok(items)
    }
}

/// The words of the service stay out of the error: they may quote what was sent.
fn refusal(request: &Request, answer: &Answer) -> PortError {
    let refusal = parse::refusal(&answer.body);
    match answer.status {
        401 => PortError::Unauthorized,
        403 if refusal.needs_premium() => PortError::PremiumRequired,
        403 => PortError::Forbidden,
        404 if refusal.reason.as_deref() == Some("NO_ACTIVE_DEVICE") => PortError::NoActiveDevice,
        404 => PortError::NotFound,
        429 => PortError::RateLimited { retry_after: answer.retry_after },
        status => PortError::Protocol(format!("{request}: status {status}")),
    }
}
