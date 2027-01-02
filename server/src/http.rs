//! Server-owned HTTP pools. Only the configured library origin accepts private requests.
//! A public catalogue call never forwards client headers, credentials, or redirects to another service.
use requiem_providers::{HttpRequest, HttpResponse, TransportError};
use reqwest::{Client, Url, redirect::Policy};
use std::{sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

const MAX_METADATA: usize = 2 * 1024 * 1024;
/// How long a library call may wait for one of the eight connections. A page of covers queues
/// here instead of failing; the request's own deadline still bounds the wait.
const LIBRARY_WAIT: Duration = Duration::from_secs(10);
/// Library audio responses open at once, across accounts: a song playing, the next one being
/// kept and a few seeks each, for a household.
const AUDIO_SLOTS: usize = 24;

#[derive(Clone)]
pub struct Clients {
    library: Client,
    origin: Url,
    public: Client,
    /// Audio of administrator-authorised sources (#78): their own pool, no redirects.
    sources: Client,
    source_slots: Arc<Semaphore>,
    /// Audio from the library (#83): its own pool and slots, so a song paced over minutes never
    /// holds one of the eight connections covers and lists wait for.
    audio: Client,
    audio_slots: Arc<Semaphore>,
    /// External audio (#83): provider media servers and authorised sources. Redirects come
    /// back to the caller, which follows only those it accepts.
    media: Client,
    library_slots: Arc<Semaphore>,
    public_slots: Arc<Semaphore>,
    stop: CancellationToken,
}

fn pool(public: bool) -> std::io::Result<Client> {
    Client::builder()
        .https_only(public)
        .no_proxy()
        .redirect(Policy::none())
        .pool_idle_timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(2)
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| std::io::Error::other("HTTP client unavailable"))
}

fn unreachable<T>(_: T) -> TransportError {
    TransportError::Unreachable
}

impl Clients {
    pub fn new(library_url: &str, stop: CancellationToken) -> std::io::Result<Self> {
        let origin = Url::parse(library_url)
            .ok()
            .filter(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
            })
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid NAVIDROME_URL")
            })?;
        Ok(Self {
            library: pool(false)?,
            origin,
            public: pool(true)?,
            sources: Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .pool_idle_timeout(Duration::from_secs(30))
                .pool_max_idle_per_host(1)
                .connect_timeout(Duration::from_secs(5))
                .read_timeout(Duration::from_secs(15))
                .build()
                .map_err(|_| std::io::Error::other("HTTP client unavailable"))?,
            source_slots: Arc::new(Semaphore::new(2)),
            audio: Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .pool_idle_timeout(Duration::from_secs(30))
                .pool_max_idle_per_host(4)
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(Duration::from_secs(30))
                .build()
                .map_err(|_| std::io::Error::other("HTTP client unavailable"))?,
            audio_slots: Arc::new(Semaphore::new(AUDIO_SLOTS)),
            media: Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .pool_idle_timeout(Duration::from_secs(30))
                .pool_max_idle_per_host(4)
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(Duration::from_secs(60))
                .build()
                .map_err(|_| std::io::Error::other("HTTP client unavailable"))?,
            library_slots: Arc::new(Semaphore::new(8)),
            public_slots: Arc::new(Semaphore::new(4)),
            stop,
        })
    }

    /// Small responses only. Playback (#83) owns its own streaming limits.
    pub async fn library_get(
        &self,
        path: &str,
        timeout: Duration,
    ) -> Result<HttpResponse, TransportError> {
        let url = self.origin.join(path).map_err(unreachable)?;
        if self.origin.origin() != url.origin()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(TransportError::Unreachable);
        }
        let _slot = self.library_slot().await?;
        self.execute(self.library.get(url), timeout).await
    }

    async fn library_slot(&self) -> Result<OwnedSemaphorePermit, TransportError> {
        tokio::select! {
            biased;
            ()=self.stop.cancelled()=>Err(TransportError::Cancelled),
            slot=tokio::time::timeout(LIBRARY_WAIT, self.library_slots.clone().acquire_owned())=>
                slot.map_err(|_|TransportError::TimedOut)?.map_err(unreachable),
        }
    }

    fn library_url(&self, path: &str) -> Url {
        let mut url = self.origin.clone();
        let base = url.path().trim_end_matches('/').to_owned();
        let (path, query) = path
            .split_once('?')
            .map_or((path, None), |(p, q)| (p, Some(q)));
        url.set_path(&format!("{base}/{path}"));
        url.set_query(query);
        url
    }

    /// A Subsonic GET whose body the caller reads, for the library proxy (#78). The connection slot
    /// travels with the response, so a streamed cover keeps it until its last byte.
    pub(crate) async fn library_open(
        &self,
        verb: &str,
        query: &[(String, String)],
        headers: reqwest::header::HeaderMap,
    ) -> Result<(reqwest::Response, OwnedSemaphorePermit), TransportError> {
        let mut url = self.library_url(&format!("rest/{verb}"));
        url.query_pairs_mut().extend_pairs(query);
        let slot = self.library_slot().await?;
        let send = self.library.get(url).headers(headers).send();
        let response = tokio::select! {
            biased;
            ()=self.stop.cancelled()=>return Err(TransportError::Cancelled),
            r=send=>r.map_err(|e| if e.is_timeout() {TransportError::TimedOut} else {TransportError::Unreachable})?,
        };
        // 304 Not Modified answers a cover revalidation; only a real redirect is refused.
        if response.status().is_redirection()
            && response.status() != reqwest::StatusCode::NOT_MODIFIED
        {
            return Err(TransportError::Unreachable);
        }
        Ok((response, slot))
    }

    /// Library audio (`rest/stream`) whose body the caller relays. Its slot travels with the
    /// response. Redirects are refused: the bytes come from the configured library only.
    pub(crate) async fn audio_open(
        &self,
        query: &[(&str, &str)],
        range: Option<&str>,
    ) -> Result<(reqwest::Response, OwnedSemaphorePermit), TransportError> {
        let mut url = self.library_url("rest/stream");
        url.query_pairs_mut().extend_pairs(query);
        let slot = tokio::select! {
            biased;
            ()=self.stop.cancelled()=>return Err(TransportError::Cancelled),
            slot=tokio::time::timeout(LIBRARY_WAIT, self.audio_slots.clone().acquire_owned())=>
                slot.map_err(|_|TransportError::TimedOut)?.map_err(unreachable)?,
        };
        let mut request = self.audio.get(url);
        if let Some(range) = range {
            request = request.header(reqwest::header::RANGE, range);
        }
        let response = tokio::select! {
            biased;
            ()=self.stop.cancelled()=>return Err(TransportError::Cancelled),
            r=request.send()=>r.map_err(|e| if e.is_timeout() {TransportError::TimedOut} else {TransportError::Unreachable})?,
        };
        if response.status().is_redirection() {
            return Err(TransportError::Unreachable);
        }
        Ok((response, slot))
    }

    /// External audio, with only the headers given (never cookies or credentials of Requiem's
    /// own). A redirect is returned as it is: the caller decides whether to follow it.
    pub(crate) async fn media_get(
        &self,
        url: Url,
        headers: &[(String, String)],
        range: Option<&str>,
    ) -> Result<reqwest::Response, TransportError> {
        let mut request = self.media.get(url);
        for (k, v) in headers {
            request = request.header(k.as_str(), v.as_str());
        }
        if let Some(range) = range {
            request = request.header(reqwest::header::RANGE, range);
        }
        tokio::select! {
            biased;
            ()=self.stop.cancelled()=>Err(TransportError::Cancelled),
            r=request.send()=>r.map_err(|e| if e.is_timeout() {TransportError::TimedOut} else {TransportError::Unreachable}),
        }
    }

    /// An authorised source's audio. The catalogue checked the URL; the caller bounds the body.
    pub(crate) async fn source_get(&self, url: Url) -> Result<reqwest::Response, TransportError> {
        let _slot = self
            .source_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(unreachable)?;
        let response = tokio::select! {
            biased;
            ()=self.stop.cancelled()=>return Err(TransportError::Cancelled),
            r=self.sources.get(url).send()=>r.map_err(|_| TransportError::Unreachable)?,
        };
        if response.status().is_redirection() {
            return Err(TransportError::Unreachable);
        }
        Ok(response)
    }

    /// Cancelled with the server: a streamed body stops at shutdown.
    pub(crate) fn stopping(&self) -> CancellationToken {
        self.stop.clone()
    }

    pub async fn catalogue_get(
        &self,
        request: &HttpRequest,
        timeout: Duration,
    ) -> Result<HttpResponse, TransportError> {
        let url = Url::parse(&request.url).map_err(unreachable)?;
        if url.scheme() != "https"
            || url.host_str() != Some(request.provider.host())
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(TransportError::Unreachable);
        }
        let _slot = self
            .public_slots
            .clone()
            .try_acquire_owned()
            .map_err(unreachable)?;
        let mut call = self.public.get(url);
        for (name, value) in &request.headers {
            if !name.eq_ignore_ascii_case("user-agent") && !name.eq_ignore_ascii_case("accept") {
                return Err(TransportError::Unreachable);
            }
            call = call.header(name, value);
        }
        self.execute(call, timeout).await
    }

    /// The list of published versions, for whoever administers.
    #[cfg(not(test))]
    pub(crate) async fn releases(
        &self,
        url: &str,
        timeout: Duration,
    ) -> Result<HttpResponse, TransportError> {
        let _slot = self.public_slots.acquire().await.map_err(unreachable)?;
        let (agent, requiem) = crate::providers::agent();
        let call = self.public.get(url).header(agent, requiem);
        let call = call.header("Accept", "application/vnd.github+json");
        self.execute(call, timeout).await
    }

    pub(crate) async fn library_request(
        &self,
        method: reqwest::Method,
        path: &str,
        headers: reqwest::header::HeaderMap,
        body: Option<Vec<u8>>,
    ) -> Result<HttpResponse, TransportError> {
        let url = self.library_url(path);
        let _slot = self.library_slot().await?;
        let mut call = self.library.request(method, url).headers(headers);
        if let Some(body) = body {
            call = call.body(body);
        }
        self.execute(call, Duration::from_secs(10)).await
    }

    pub(crate) async fn identity_request(
        &self,
        request: openidconnect::HttpRequest,
    ) -> std::io::Result<openidconnect::HttpResponse> {
        let unavailable = || std::io::Error::other("identity service unavailable");
        let _slot = self.public_slots.try_acquire().map_err(|_| unavailable())?;
        let (parts, body) = request.into_parts();
        let call = self
            .library
            .request(parts.method, parts.uri.to_string())
            .headers(parts.headers)
            .body(body);
        let result = self
            .execute(call, Duration::from_secs(10))
            .await
            .map_err(|_| unavailable())?;
        let mut builder = openidconnect::http::Response::builder().status(result.status);
        for (k, v) in result.headers {
            builder = builder.header(k, v);
        }
        builder.body(result.body).map_err(|_| unavailable())
    }

    async fn execute(
        &self,
        call: reqwest::RequestBuilder,
        timeout: Duration,
    ) -> Result<HttpResponse, TransportError> {
        let send = async {
            let classify = |err: reqwest::Error| {
                if err.is_timeout() {
                    TransportError::TimedOut
                } else {
                    TransportError::Unreachable
                }
            };
            let mut response = call.send().await.map_err(classify)?;
            if response.status().is_redirection()
                || response
                    .content_length()
                    .is_some_and(|n| n > MAX_METADATA as u64)
            {
                return Err(TransportError::Unreachable);
            }
            let mut body = Vec::new();
            while let Some(bytes) = response.chunk().await.map_err(classify)? {
                if bytes.len() > MAX_METADATA - body.len() {
                    return Err(TransportError::Unreachable);
                }
                body.extend_from_slice(&bytes);
            }
            let headers = response
                .headers()
                .iter()
                .filter_map(|(name, val)| {
                    let key = name.as_str();
                    if !matches!(key, "retry-after" | "content-type" | "cache-control")
                        && !key.starts_with("x-ratelimit-")
                    {
                        return None;
                    }
                    Some((key.into(), val.to_str().ok()?.into()))
                })
                .collect();
            Ok(HttpResponse {
                status: response.status().as_u16(),
                headers,
                body,
            })
        };
        tokio::select! {
            biased;
            ()=self.stop.cancelled()=>Err(TransportError::Cancelled),
            result=tokio::time::timeout(timeout.min(Duration::from_secs(15)),send)=>result.map_err(|_|TransportError::TimedOut)?,
        }
    }
}
