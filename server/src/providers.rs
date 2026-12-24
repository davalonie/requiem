//! The providers of #86 as the server asks them (#88, #89): one broker for every account, its
//! answers kept in `cache.db` and served stale while a provider fails.
//!
//! - **What leaves the server** is a `requiem_providers::Query`: catalogue names and identifiers
//!   only. Requests go through [`crate::http::Clients::catalogue_get`] (the provider's own HTTPS
//!   host, `User-Agent` and `Accept` only, no redirects elsewhere).
//! - **Switches.** `MUSIC_EXTERNAL_PROVIDERS=off` keeps every request inside;
//!   `MUSIC_DISABLED_PROVIDERS` names providers the installation turns off (e.g.
//!   `listenBrainz,musicBrainz`). A person turns theirs off with the account setting
//!   `external_providers` = `false`. Switched off means no request and no cached answer.
//! - **Quotas** are the broker's, shared by every account: a provider that must wait answers
//!   `busy`, and a caller with patience waits for it.
//! - **Cache.** A found or empty answer is written to `provider_answers` with the broker's
//!   freshness and a stale window per kind of data; a failure serves the stale copy.
use crate::Server;
use requiem_providers::{
    Answer, Broker, Capability, HttpRequest, HttpResponse, ProviderId, Query, Resolution, Settings,
    Transport, TransportError, Unavailable, UserChoice,
};
use requiem_store::now_ms;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const USER_AGENT: &str = "Requiem/1.0 (+https://github.com/davalonie/requiem)";
const DAY_MS: i64 = 24 * 3600 * 1000;
/// The account setting a person turns their outgoing requests off with.
pub(crate) const PERSONAL_SWITCH: &str = "external_providers";

/// Who asks, for the files of a provider that wants to know (Wikimedia).
pub(crate) fn agent() -> (String, String) {
    ("User-Agent".into(), USER_AGENT.into())
}

/// What a lookup gives the caller.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Lookup {
    Found(Answer),
    /// The provider answered and knows nothing.
    Empty,
    /// No answer and no stale copy, and why.
    Unavailable(Why),
}

/// Why a lookup got no answer. The greater one explains more of what the person sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Why {
    /// The provider could not be reached, was too slow or answered nonsense.
    Failed,
    /// It asks to wait longer than the caller can.
    Limited,
    /// It refuses this server.
    Denied,
    /// Switched off by the installation or by the person.
    Disabled,
}
impl Why {
    /// Whether asking again soon may help.
    pub(crate) fn passes(self) -> bool {
        matches!(self, Why::Failed | Why::Limited)
    }
}

/// How long an answer may be served once its freshness is over, while its provider fails.
fn stale_window(capability: Capability) -> i64 {
    match capability {
        Capability::ArtistIdentity
        | Capability::ArtistDetails
        | Capability::ArtistRecordings
        | Capability::RecordingDetails => 90 * DAY_MS,
        Capability::RadioRecordings => 2 * DAY_MS,
        // An old calendar misleads.
        Capability::ReleaseCalendar => 14 * DAY_MS,
        _ => 30 * DAY_MS,
    }
}

#[cfg(test)]
pub(crate) type Fake =
    std::sync::Arc<dyn Fn(&HttpRequest) -> Result<HttpResponse, TransportError> + Send + Sync>;

pub(crate) struct Providers {
    /// Held while a provider answers, so only the blocking threads of [`ask_dated`] lock it. An
    /// async task that did would stop its worker, and with every worker stopped nothing would be
    /// left to read the answer.
    broker: Mutex<Broker>,
    /// The broker's settings, fixed at start: read without waiting for a request in flight.
    settings: Settings,
    /// Somebody asked by hand: the next request also tries the providers that refused.
    retry: AtomicBool,
    /// Tests only: answers in place of the network.
    #[cfg(test)]
    pub(crate) fake: Mutex<Option<Fake>>,
    /// As if Wikimedia Commons were off.
    #[cfg(test)]
    pub(crate) no_photos: AtomicBool,
}

impl Providers {
    pub(crate) fn from_env() -> std::io::Result<Self> {
        let mut settings = Settings::new(USER_AGENT);
        if let Some(value) = crate::env::text("MUSIC_EXTERNAL_PROVIDERS") {
            settings.external = match value.trim() {
                "on" => true,
                "off" => false,
                _ => {
                    return Err(std::io::Error::other(
                        "MUSIC_EXTERNAL_PROVIDERS must be on or off",
                    ));
                }
            };
        }
        if let Some(list) = crate::env::text("MUSIC_DISABLED_PROVIDERS") {
            for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                let id: ProviderId = serde_json::from_value(serde_json::json!(name))
                    .map_err(|_| std::io::Error::other(format!("unknown provider {name}")))?;
                if let Some(policy) = settings.providers.get_mut(&id) {
                    policy.enabled = false;
                }
            }
        }
        Ok(Self::new(settings))
    }

    pub(crate) fn new(settings: Settings) -> Self {
        // Nothing to pace without a network; the broker's own tests cover the quotas.
        #[cfg(test)]
        let settings = {
            let mut settings = settings;
            if std::env::var_os("REQUIEM_LIVE_PROVIDERS").is_none() {
                for policy in settings.providers.values_mut() {
                    policy.min_interval_ms = 1;
                }
            }
            settings
        };
        Self {
            broker: Mutex::new(Broker::new(settings.clone())),
            settings,
            retry: AtomicBool::new(false),
            // Tests never reach the network: a test that needs answers sets its own.
            #[cfg(test)]
            fake: Mutex::new(Some(std::sync::Arc::new(|_: &HttpRequest| {
                Err(TransportError::Unreachable)
            }))),
            #[cfg(test)]
            no_photos: AtomicBool::new(false),
        }
    }

    pub(crate) fn external(&self) -> bool {
        self.settings.external
    }

    /// Whether every provider a free photo of an artist needs is on (#51).
    pub(crate) fn photos(&self) -> bool {
        use ProviderId as P;
        let on = |p: P| self.settings.providers.get(&p).is_some_and(|p| p.enabled);
        #[cfg(test)]
        if self.no_photos.load(Ordering::Relaxed) {
            return false;
        }
        self.settings.external
            && [P::MusicBrainz, P::Wikidata, P::WikimediaCommons].map(on) == [true; 3]
    }

    /// A person asks again by hand: a provider that refused this server gets one more request.
    pub(crate) fn retry_denied(&self) {
        self.retry.store(true, Ordering::SeqCst);
    }

    /// Tests only: as after a restart, nothing remembered and no provider waited for.
    #[cfg(test)]
    pub(crate) fn restart(&self) {
        *self.broker.lock().unwrap() = Broker::new(self.settings.clone());
    }

    /// Whether the installation leaves this provider on.
    pub(crate) fn enabled(&self, provider: ProviderId) -> bool {
        self.settings.external
            && self
                .settings
                .providers
                .get(&provider)
                .is_some_and(|p| p.enabled)
    }
}

/// The network as the broker sees it: blocking, on a thread of its own.
struct Network<'a> {
    server: &'a Server,
    runtime: tokio::runtime::Handle,
}
impl Transport for Network<'_> {
    fn send(
        &mut self,
        request: &HttpRequest,
        timeout_ms: u64,
    ) -> Result<HttpResponse, TransportError> {
        #[cfg(test)]
        if let Some(fake) = self.server.providers.fake.lock().unwrap().clone() {
            return fake(request);
        }
        self.runtime.block_on(
            self.server
                .clients
                .catalogue_get(request, Duration::from_millis(timeout_ms)),
        )
    }
}

/// Whether this person lets their requests leave the server.
pub(crate) async fn allowed(s: &Server, account: i64) -> bool {
    if !s.providers.external() {
        return false;
    }
    let read = s.store.facts.read(move |c| {
        Ok(c.query_row(
            "SELECT value FROM account_settings WHERE account_id=? AND key=?",
            params![account, PERSONAL_SWITCH],
            |r| r.get::<_, String>(0),
        )
        .optional()?)
    });
    match read {
        Ok(read) => match read.await {
            Ok(value) => value.as_deref() != Some("false"),
            Err(_) => false,
        },
        Err(_) => false,
    }
}

/// A row of `provider_answers`: the answer (`None` for "nothing found") and whether it is still
/// fresh.
async fn cached(s: &Server, key: &str) -> Option<(Option<Answer>, bool)> {
    let key = key.to_owned();
    let now = now_ms();
    let row = s
        .store
        .cache
        .write(move |c| {
            let row = c
                .query_row(
                    "SELECT value,expires_at_ms,stale_until_ms FROM provider_answers WHERE key=?",
                    [&key],
                    |r| {
                        Ok((
                            r.get::<_, Option<Vec<u8>>>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((_, _, stale)) = &row
                && *stale > now
            {
                c.execute(
                    "UPDATE provider_answers SET used_at_ms=? WHERE key=?",
                    params![now, key],
                )?;
            }
            Ok(row)
        })
        .ok()?
        .await
        .ok()??;
    let (value, expires, stale) = row;
    if stale <= now {
        return None;
    }
    let answer = match value {
        Some(bytes) => Some(serde_json::from_slice::<Answer>(&bytes).ok()?),
        None => None,
    };
    Some((answer, expires > now))
}

async fn remember(
    s: &Server,
    key: String,
    capability: Capability,
    provider: Option<ProviderId>,
    answer: Option<&Answer>,
) {
    let freshness = s.providers.settings.freshness.get(&capability).copied();
    let Some(freshness) = freshness else {
        return;
    };
    let now = now_ms();
    let lasts = if answer.is_some() {
        freshness.found_ms
    } else {
        freshness.empty_ms
    } as i64;
    let value = answer.and_then(|a| serde_json::to_vec(a).ok());
    let provider = provider
        .and_then(|p| serde_json::to_value(p).ok())
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let capability_name = format!("{capability:?}");
    let window = stale_window(capability);
    let write = s.store.cache.write(move |c| {
        let bytes = value.as_ref().map_or(0, Vec::len) as i64;
        c.execute(
            "INSERT INTO provider_answers(key,provider,capability,value,fetched_at_ms,expires_at_ms,
             stale_until_ms,used_at_ms,bytes) VALUES(?,?,?,?,?,?,?,?,?)
             ON CONFLICT(key) DO UPDATE SET provider=excluded.provider,capability=excluded.capability,
             value=excluded.value,fetched_at_ms=excluded.fetched_at_ms,
             expires_at_ms=excluded.expires_at_ms,stale_until_ms=excluded.stale_until_ms,
             used_at_ms=excluded.used_at_ms,bytes=excluded.bytes",
            params![
                key,
                provider,
                capability_name,
                value,
                now,
                now + lasts,
                now + lasts.max(window),
                now,
                bytes
            ],
        )?;
        Ok(())
    });
    if let Ok(write) = write {
        let _ = write.await;
    }
}

/// The store country: catalogues and days differ between them. `MUSIC_STOREFRONT`, two letters (ES).
pub(crate) fn storefront() -> requiem_providers::Storefront {
    let parse = requiem_providers::Storefront::parse;
    crate::env::text("MUSIC_STOREFRONT")
        .and_then(|v| parse(&v))
        .or_else(|| parse("es"))
        .expect("a two-letter default")
}

/// Ask for `query`, waiting at most `patience` for a busy provider. A person's own switch, the
/// installation's and the provider's are honoured before anything is read or sent.
pub(crate) async fn ask(
    s: &std::sync::Arc<Server>,
    account: i64,
    capability: Capability,
    query: Query,
    patience: Duration,
) -> Lookup {
    ask_dated(s, account, capability, query, patience).await.0
}

/// [`ask`], and whether the answer is current: `false` for a failure or for the older answer
/// served in its place, so a caller that keeps what it learns asks again soon.
pub(crate) async fn ask_dated(
    s: &std::sync::Arc<Server>,
    account: i64,
    capability: Capability,
    query: Query,
    patience: Duration,
) -> (Lookup, bool) {
    if !allowed(s, account).await {
        return (Lookup::Unavailable(Why::Disabled), false);
    }
    let key = query.cache_key(capability);
    let stored = cached(s, &key).await;
    if let Some((answer, true)) = &stored {
        return (answer.clone().map_or(Lookup::Empty, Lookup::Found), true);
    }
    let deadline = tokio::time::Instant::now() + patience;
    let why = loop {
        let resolved = {
            let server = s.clone();
            let query = query.clone();
            let runtime = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(move || {
                let mut network = Network {
                    server: &server,
                    runtime,
                };
                let providers = &server.providers;
                let mut broker = providers.broker.lock().unwrap_or_else(|e| e.into_inner());
                if providers.retry.swap(false, Ordering::SeqCst) {
                    broker.retry_denied();
                }
                broker.resolve(
                    capability,
                    &query,
                    &UserChoice {
                        external: true,
                        disabled: BTreeSet::new(),
                    },
                    now_ms() as u64,
                    &mut network,
                )
            })
            .await
        };
        let Ok(resolved) = resolved else {
            break Why::Failed;
        };
        match resolved.resolution {
            Resolution::Found { answer, provider } => {
                if !resolved.from_cache {
                    remember(s, key, capability, Some(provider), Some(&answer)).await;
                }
                return (Lookup::Found(answer), true);
            }
            Resolution::Empty => {
                if !resolved.from_cache {
                    remember(s, key, capability, None, None).await;
                }
                return (Lookup::Empty, true);
            }
            Resolution::Unavailable(
                reason @ (Unavailable::Busy { retry_at_ms }
                | Unavailable::Unreachable { retry_at_ms }),
            ) => {
                let wait = Duration::from_millis(retry_at_ms.saturating_sub(now_ms() as u64));
                if tokio::time::Instant::now() + wait > deadline {
                    break match reason {
                        Unavailable::Busy { .. } => Why::Limited,
                        _ => Why::Failed,
                    };
                }
                tokio::time::sleep(wait).await;
            }
            Resolution::Unavailable(Unavailable::Disabled) => {
                return (Lookup::Unavailable(Why::Disabled), false);
            }
            Resolution::Unavailable(Unavailable::Denied) => break Why::Denied,
            _ => break Why::Failed,
        }
    };
    // Failed or still busy: an older answer is better than none while the provider is down.
    let older = match stored {
        Some((Some(answer), _)) => Lookup::Found(answer),
        Some((None, _)) => Lookup::Empty,
        None => Lookup::Unavailable(why),
    };
    (older, false)
}
