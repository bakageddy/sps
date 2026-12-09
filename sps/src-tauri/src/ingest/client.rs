//! The only way sps talks to a Glowroot collector.
//!
//! There is deliberately no `Deref` to `reqwest::Client`: every request goes
//! through [`GlowrootClient::get_json`] or [`GlowrootClient::post_json`], so
//! retry, Glowroot's error decoding and cancellation cannot be skipped by
//! accident. Nothing here holds state across an `.await` except locals, so
//! dropping a request future at any point is safe.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::RETRY_AFTER;
use reqwest::{ClientBuilder, Request, Response, Url};
use serde::{Serialize, de::DeserializeOwned};
use tokio_util::sync::CancellationToken;
use tracing::warn;

use super::cancel::cancellable;
use super::error::{Error, Result};
use super::pace::Pacer;

/// Query for endpoints that take no parameters.
pub const NO_QUERY: [(&str, &str); 0] = [];

/// How a failed request is repeated. Delays double from `base_delay` up to
/// `max_delay`, each randomised between half and the whole of its ceiling so
/// workers throttled together do not retry together.
#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl RetryPolicy {
    /// Try once. For requests that must not be repeated, like a login.
    pub const NONE: Self = Self {
        max_attempts: 1,
        base_delay: Duration::ZERO,
        max_delay: Duration::ZERO,
    };

    /// The pause after `attempt` failed attempts (1 = after the first).
    pub fn delay(&self, attempt: u32) -> Duration {
        let doublings = attempt.saturating_sub(1).min(16);
        let ceiling = self
            .base_delay
            .saturating_mul(1 << doublings)
            .min(self.max_delay);
        let floor = ceiling / 2;
        floor + (ceiling - floor).mul_f64(fastrand::f64())
    }
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            base_delay: Duration::from_millis(500),
            max_delay: Duration::from_secs(10),
        }
    }
}

/// A connection to one collector: cookie jar, connection pool and base URL.
/// Cheap to clone; every clone shares the pool and the session cookie.
#[derive(Debug, Clone)]
pub struct GlowrootClient {
    http: reqwest::Client,
    base: Url,
    retry: RetryPolicy,
    /// a run's shared pacing; None for one-off requests like the agent list
    pacer: Option<Arc<Pacer>>,
}

impl GlowrootClient {
    /// Glowroot's UI server speaks HTTP/1.1 only, so concurrency is the number
    /// of connections; keep enough idle ones for the largest worker count.
    const POOL_PER_HOST: usize = 32;

    pub fn new(url: Url) -> Result<Self> {
        let base = normalise(url)?;
        let http = ClientBuilder::new()
            .cookie_store(true)
            .http1_only()
            .pool_max_idle_per_host(Self::POOL_PER_HOST)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self {
            http,
            base,
            retry: RetryPolicy::default(),
            pacer: None,
        })
    }

    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// A clone whose requests all go through `pacer`, still sharing the
    /// connection pool and the session cookie.
    pub fn with_pacer(mut self, pacer: Arc<Pacer>) -> Self {
        self.pacer = Some(pacer);
        self
    }

    /// The collector's address, always with a trailing slash.
    pub fn base_url(&self) -> &Url {
        &self.base
    }

    /// Relative to the base, so a context path like `/glowroot` survives.
    fn endpoint(&self, path: &str) -> Result<Url> {
        Ok(self.base.join(path.trim_start_matches('/'))?)
    }

    /// GET `path` with `query`, retrying transient failures.
    pub async fn get_json<T, Q>(
        &self,
        path: &str,
        query: &Q,
        cancel: &CancellationToken,
    ) -> Result<T>
    where
        T: DeserializeOwned,
        Q: Serialize + ?Sized,
    {
        let request = self.http.get(self.endpoint(path)?).query(query).build()?;
        self.send(request, self.retry, cancel, decode_json::<T>)
            .await
    }

    /// GET `path` and return the body as it came, for answers too deep for
    /// `serde_json` to parse (it stops at 128 levels), like call-tree profiles.
    pub async fn get_text<Q>(
        &self,
        path: &str,
        query: &Q,
        cancel: &CancellationToken,
    ) -> Result<String>
    where
        Q: Serialize + ?Sized,
    {
        let request = self.http.get(self.endpoint(path)?).query(query).build()?;
        self.send(request, self.retry, cancel, decode_text).await
    }

    /// POST `body` as JSON to `path`. Never retried: repeating a login would
    /// count as another wrong password.
    pub async fn post_json<T, B>(
        &self,
        path: &str,
        body: &B,
        cancel: &CancellationToken,
    ) -> Result<T>
    where
        T: DeserializeOwned,
        B: Serialize + ?Sized,
    {
        let request = self.http.post(self.endpoint(path)?).json(body).build()?;
        self.send(request, RetryPolicy::NONE, cancel, decode_json::<T>)
            .await
    }

    async fn send<T, D, Body>(
        &self,
        request: Request,
        policy: RetryPolicy,
        cancel: &CancellationToken,
        decode: D,
    ) -> Result<T>
    where
        D: Fn(Response) -> Body + Copy,
        Body: Future<Output = reqwest::Result<T>>,
    {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let this = request.try_clone().ok_or(Error::RequestClone)?;
            let pass = match &self.pacer {
                Some(pacer) => Some(cancellable(cancel, pacer.acquire()).await?),
                None => None,
            };
            let outcome = self.attempt(this, cancel, decode).await;
            drop(pass);
            if let Some(pacer) = &self.pacer {
                match &outcome {
                    Ok(_) => pacer.succeeded(),
                    Err(error) if error.is_overload() => pacer.overloaded(error.retry_after()),
                    Err(_) => {}
                }
            }
            let error = match outcome {
                Ok(value) => return Ok(value),
                Err(error) => error,
            };

            if !error.is_retryable() {
                return Err(error);
            }
            if attempt >= policy.max_attempts {
                return Err(if policy.max_attempts > 1 {
                    Error::RetriesExhausted {
                        attempts: attempt,
                        last: Box::new(error),
                    }
                } else {
                    error
                });
            }

            warn!("collector request failed (attempt {attempt}): {error}");
            cancellable(cancel, tokio::time::sleep(policy.delay(attempt))).await?;
        }
    }

    /// One request, from sending to the last byte of the body, so a timeout
    /// while reading the body retries like one while connecting.
    async fn attempt<T, D, Body>(
        &self,
        request: Request,
        cancel: &CancellationToken,
        decode: D,
    ) -> Result<T>
    where
        D: Fn(Response) -> Body,
        Body: Future<Output = reqwest::Result<T>>,
    {
        let response = cancellable(cancel, self.http.execute(request)).await??;
        let status = response.status();
        if status.is_success() {
            return Ok(cancellable(cancel, decode(response)).await??);
        }
        let retry_after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let body = cancellable(cancel, response.text())
            .await?
            .unwrap_or_default();
        Err(Error::from_response(status, body).with_retry_after(retry_after.as_deref()))
    }
}

async fn decode_json<T: DeserializeOwned>(response: Response) -> reqwest::Result<T> {
    response.json().await
}

async fn decode_text(response: Response) -> reqwest::Result<String> {
    response.text().await
}

/// http or https, no query or fragment, and a path that ends in `/` so that
/// joining relative paths keeps any context path.
fn normalise(mut url: Url) -> Result<Url> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Error::Scheme(url.scheme().to_owned()));
    }
    url.set_query(None);
    url.set_fragment(None);
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const THROTTLED: &str = r#"{"message":"com.datastax.oss.driver.api.core.RequestThrottlingException: busy","stackTrace":""}"#;
    const NPE: &str = r#"{"message":"java.lang.NullPointerException: Unexpected attribute: limit","stackTrace":""}"#;

    fn quick() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 3,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
        }
    }

    /// Answers each connection with the next canned `(status, body)` and then
    /// closes it, so the client opens a fresh connection per attempt.
    fn serve(responses: Vec<(u16, &'static str)>) -> (Url, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = hits.clone();
        std::thread::spawn(move || {
            for (status, body) in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut head = [0u8; 4096];
                let _ = stream.read(&mut head);
                seen.fetch_add(1, Ordering::SeqCst);
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        (url, hits)
    }

    /// Accepts one connection and never answers.
    fn serve_silent() -> Url {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        std::thread::spawn(move || {
            let _held = listener.accept();
            std::thread::sleep(Duration::from_secs(30));
        });
        url
    }

    /// Answers every request on a connection until the client closes it, like
    /// Glowroot's keep-alive server, and counts the connections accepted.
    fn serve_keep_alive(body: &'static str) -> (Url, Arc<AtomicUsize>) {
        let (url, accepted, _) = serve_keep_alive_tracking(body);
        (url, accepted)
    }

    /// The same, also tracking how many connections are still open.
    fn serve_keep_alive_tracking(body: &'static str) -> (Url, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let open = Arc::new(AtomicUsize::new(0));
        let (seen, gauge) = (accepted.clone(), open.clone());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                seen.fetch_add(1, Ordering::SeqCst);
                gauge.fetch_add(1, Ordering::SeqCst);
                let gauge = gauge.clone();
                std::thread::spawn(move || {
                    let _closed = Closed(gauge);
                    let mut head = [0u8; 4096];
                    while matches!(stream.read(&mut head), Ok(read) if read > 0) {
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        if stream.write_all(reply.as_bytes()).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        (url, accepted, open)
    }

    /// Counts a connection as closed when its server thread ends.
    struct Closed(Arc<AtomicUsize>);

    impl Drop for Closed {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Every connect builds a new client; replacing one must not leave its
    /// idle connections open.
    #[tokio::test]
    async fn dropping_a_client_closes_its_connections() {
        let (url, accepted, open) = serve_keep_alive_tracking("42");
        let cancel = CancellationToken::new();
        for _ in 0..20 {
            let client = GlowrootClient::new(url.clone()).unwrap();
            let callers =
                (0..4).map(|_| client.get_json::<u64, _>("backend/x", &NO_QUERY, &cancel));
            futures_util::future::try_join_all(callers).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let (accepted, open) = (accepted.load(Ordering::SeqCst), open.load(Ordering::SeqCst));
        assert_eq!(
            open, 0,
            "20 clients opened {accepted} connections and left {open} open"
        );
    }

    #[tokio::test]
    async fn connections_are_reused_across_requests() {
        const CALLERS: usize = 8;
        const EACH: usize = 25;
        let (url, accepted) = serve_keep_alive("42");
        let client = GlowrootClient::new(url).unwrap();
        let cancel = CancellationToken::new();

        let callers = (0..CALLERS).map(|_| {
            let (client, cancel) = (client.clone(), cancel.clone());
            async move {
                for _ in 0..EACH {
                    let n: u64 = client
                        .get_json("backend/x", &NO_QUERY, &cancel)
                        .await
                        .unwrap();
                    assert_eq!(n, 42);
                }
            }
        });
        futures_util::future::join_all(callers).await;

        let opened = accepted.load(Ordering::SeqCst);
        assert!(
            opened <= CALLERS + 1,
            "{} requests opened {opened} connections, expected about {CALLERS}",
            CALLERS * EACH
        );
    }

    #[tokio::test]
    async fn retries_a_throttled_500_until_it_succeeds() {
        let (url, hits) = serve(vec![(500, THROTTLED), (500, THROTTLED), (200, "42")]);
        let client = GlowrootClient::new(url).unwrap().with_retry(quick());
        let count: u64 = client
            .get_json("backend/x", &[("a", "b")], &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(count, 42);
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn text_comes_back_untouched_even_when_too_deep_to_parse() {
        let deep = format!("{}1{}", "[".repeat(500), "]".repeat(500));
        let body: &'static str = Box::leak(deep.clone().into_boxed_str());
        let (url, _) = serve(vec![(200, body)]);
        let client = GlowrootClient::new(url).unwrap().with_retry(quick());
        let text = client
            .get_text("backend/x", &NO_QUERY, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(text, deep);
    }

    #[tokio::test]
    async fn gives_up_and_says_how_often_it_tried() {
        let (url, hits) = serve(vec![(500, THROTTLED); 3]);
        let client = GlowrootClient::new(url).unwrap().with_retry(quick());
        let error = client
            .get_json::<u64, _>("backend/x", &NO_QUERY, &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(error, Error::RetriesExhausted { attempts: 3, .. }));
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_missing_part_is_one_request_and_is_not_found() {
        let (url, hits) = serve(vec![(404, "gone")]);
        let client = GlowrootClient::new(url).unwrap().with_retry(quick());
        let error = client
            .get_json::<u64, _>("backend/x", &NO_QUERY, &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(error.is_not_found());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_application_error_is_not_retried() {
        let (url, hits) = serve(vec![(500, NPE)]);
        let client = GlowrootClient::new(url).unwrap().with_retry(quick());
        let error = client
            .get_json::<u64, _>("backend/x", &NO_QUERY, &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Glowroot(_)));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cancelling_during_a_request_returns_promptly() {
        let client = GlowrootClient::new(serve_silent()).unwrap();
        let token = CancellationToken::new();
        let trigger = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            trigger.cancel();
        });
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            client.get_json::<u64, _>("backend/x", &NO_QUERY, &token),
        )
        .await
        .expect("cancellation did not interrupt the request");
        assert!(outcome.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn cancelling_during_the_backoff_returns_promptly() {
        let (url, hits) = serve(vec![(500, THROTTLED)]);
        let slow = RetryPolicy {
            max_attempts: 3,
            base_delay: Duration::from_secs(30),
            max_delay: Duration::from_secs(30),
        };
        let client = GlowrootClient::new(url).unwrap().with_retry(slow);
        let token = CancellationToken::new();
        let trigger = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            trigger.cancel();
        });
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            client.get_json::<u64, _>("backend/x", &NO_QUERY, &token),
        )
        .await
        .expect("cancellation did not interrupt the backoff");
        assert!(outcome.unwrap_err().is_cancelled());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_delay_stays_between_half_and_all_of_its_ceiling() {
        let policy = RetryPolicy::default();
        for attempt in 1..=12 {
            let ceiling = (policy.base_delay * (1 << (attempt - 1).min(16))).min(policy.max_delay);
            let delay = policy.delay(attempt);
            assert!(
                delay >= ceiling / 2 && delay <= ceiling,
                "attempt {attempt}: {delay:?}"
            );
        }
    }

    #[test]
    fn a_context_path_survives_joining() {
        let client =
            GlowrootClient::new(Url::parse("http://host:4000/glowroot?x=1#y").unwrap()).unwrap();
        assert_eq!(
            client.endpoint("/backend/layout").unwrap().as_str(),
            "http://host:4000/glowroot/backend/layout"
        );
        let root = GlowrootClient::new(Url::parse("http://host:4000").unwrap()).unwrap();
        assert_eq!(
            root.endpoint("backend/layout").unwrap().as_str(),
            "http://host:4000/backend/layout"
        );
    }

    #[test]
    fn only_http_and_https_are_accepted() {
        let error = GlowrootClient::new(Url::parse("ftp://host").unwrap()).unwrap_err();
        assert!(matches!(error, Error::Scheme(_)));
    }
}
