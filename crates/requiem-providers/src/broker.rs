//! Chooses which provider answers a capability: priority, opt-out per installation and per person,
//! shared quotas, cache, and the meaning of every failure. One broker serves the whole server, so
//! quotas are shared by every account.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::adapters::{self, Adapter, Malformed};
use crate::contract::{Answer, Capability, Outcome, ProviderId, Query};
use crate::http::{HttpRequest, HttpResponse, Transport, TransportError};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPolicy {
    /// Installation-wide switch (the administrator's choice).
    pub enabled: bool,
    pub timeout_ms: u64,
    /// Minimum gap between two requests to this provider, for every account together.
    pub min_interval_ms: u64,
    /// Pause after a connection failure without `Retry-After`.
    pub backoff_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Freshness {
    pub found_ms: u64,
    /// "Nothing found" is remembered for less time: catalogues grow.
    pub empty_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Off: no request leaves the server and nothing cached is served.
    pub external: bool,
    pub user_agent: String,
    pub providers: BTreeMap<ProviderId, ProviderPolicy>,
    pub priority: BTreeMap<Capability, Vec<ProviderId>>,
    pub freshness: BTreeMap<Capability, Freshness>,
    pub cache_entries: usize,
}

const MINUTE: u64 = 60_000;
const DAY: u64 = 24 * 60 * MINUTE;

impl Settings {
    /// Defaults measured for #86: MusicBrainz asks for one request per second and answers 503 when busy;
    /// ListenBrainz allows 30 requests per window and says so in its headers; Apple asks for about 20 calls
    /// per minute to the iTunes Search API.
    pub fn new(user_agent: impl Into<String>) -> Self {
        use Capability as C;
        use ProviderId as P;
        let policy = |timeout_ms, min_interval_ms| ProviderPolicy {
            enabled: true,
            timeout_ms,
            min_interval_ms,
            backoff_ms: 30_000,
        };
        let providers = BTreeMap::from([
            (P::MusicBrainz, policy(10_000, 1_100)),
            (P::ListenBrainz, policy(15_000, 250)),
            (P::ListenBrainzLabs, policy(15_000, 250)),
            (P::CoverArtArchive, policy(10_000, 0)),
            // At 100 ms, 11 % of the answers were 429 (22-12-2026).
            (P::Wikidata, policy(10_000, 1_000)),
            (P::WikimediaCommons, policy(10_000, 1_000)),
            (P::ItunesSearch, policy(10_000, 3_100)),
        ]);
        let priority = BTreeMap::from([
            (C::ArtistIdentity, vec![P::MusicBrainz]),
            (C::ArtistDetails, vec![P::MusicBrainz]),
            (C::ArtistRecordings, vec![P::MusicBrainz]),
            (C::SimilarArtists, vec![P::ListenBrainzLabs]),
            (C::RadioRecordings, vec![P::ListenBrainz]),
            (C::GenreRecordings, vec![P::ListenBrainz]),
            (C::RecordingDetails, vec![P::ListenBrainz]),
            (C::StoreArtists, vec![P::ItunesSearch]),
            (C::ReleaseCalendar, vec![P::ItunesSearch, P::MusicBrainz]),
            (C::ReleaseTracks, vec![P::ItunesSearch, P::MusicBrainz]),
            (C::SongReleases, vec![P::ItunesSearch]),
            (C::CoverArt, vec![P::CoverArtArchive]),
            (C::ArtistImage, vec![P::Wikidata, P::WikimediaCommons]),
        ]);
        let fresh = |days, empty_days| Freshness {
            found_ms: days * DAY,
            empty_ms: empty_days * DAY,
        };
        let freshness = BTreeMap::from([
            (C::ArtistIdentity, fresh(30, 7)),
            (C::ArtistDetails, fresh(30, 7)),
            (C::ArtistRecordings, fresh(30, 7)),
            (C::SimilarArtists, fresh(7, 1)),
            (
                C::RadioRecordings,
                Freshness {
                    found_ms: 6 * 60 * MINUTE,
                    empty_ms: DAY,
                },
            ),
            (C::GenreRecordings, fresh(1, 1)),
            (C::RecordingDetails, fresh(30, 7)),
            (C::StoreArtists, fresh(30, 7)),
            (
                C::ReleaseCalendar,
                Freshness {
                    found_ms: DAY,
                    empty_ms: DAY,
                },
            ),
            (C::ReleaseTracks, fresh(30, 1)),
            (C::SongReleases, fresh(30, 7)),
            (C::CoverArt, fresh(30, 7)),
            (C::ArtistImage, fresh(30, 7)),
        ]);
        Self {
            external: true,
            user_agent: user_agent.into(),
            providers,
            priority,
            freshness,
            cache_entries: 20_000,
        }
    }
}

/// One person's choice. Off: their requests never leave the server; the local library still works.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserChoice {
    pub external: bool,
    pub disabled: BTreeSet<ProviderId>,
}

impl Default for UserChoice {
    fn default() -> Self {
        Self {
            external: true,
            disabled: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "reason")]
pub enum Unavailable {
    /// Switched off by the installation or by the person.
    Disabled,
    /// No provider serves this capability and query.
    NoProvider,
    /// Every provider is rate-limited or busy: try again at `retryAtMs`, not before.
    Busy { retry_at_ms: u64 },
    /// No provider could be reached: try again at `retryAtMs`, not before.
    Unreachable { retry_at_ms: u64 },
    /// Every provider refuses this server (401, 403, 451): asking again soon does not help.
    Denied,
    /// Every provider failed (timeout, unexpected answer).
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "result")]
pub enum Resolution {
    Found {
        answer: Answer,
        provider: ProviderId,
    },
    Empty,
    Unavailable(Unavailable),
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    pub provider: ProviderId,
    /// `None`: skipped, no request sent: its quota, or it refused this server not long ago.
    pub outcome: Option<Outcome>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolved {
    pub resolution: Resolution,
    pub from_cache: bool,
    pub attempts: Vec<Attempt>,
}

impl Resolved {
    pub fn answer(&self) -> Option<&Answer> {
        match &self.resolution {
            Resolution::Found { answer, .. } => Some(answer),
            _ => None,
        }
    }
}

struct Cached {
    expires_ms: u64,
    /// `None`: every provider answered "nothing".
    value: Option<(Answer, ProviderId)>,
}

/// A provider that refused this server. It is left alone for an hour, twice as long each time it
/// refuses again, up to a day.
struct Denial {
    until_ms: u64,
    held_ms: u64,
}
const DENIED_FIRST: u64 = 60 * MINUTE;

pub struct Broker {
    settings: Settings,
    adapters: Vec<Box<dyn Adapter>>,
    cache: HashMap<String, Cached>,
    next_at_ms: HashMap<ProviderId, u64>,
    denied: HashMap<ProviderId, Denial>,
    /// Providers whose last request found no way to them.
    lost: BTreeSet<ProviderId>,
}

impl Broker {
    pub fn new(settings: Settings) -> Self {
        Self::with_adapters(settings, adapters::all())
    }

    pub fn with_adapters(settings: Settings, adapters: Vec<Box<dyn Adapter>>) -> Self {
        Self {
            settings,
            adapters,
            cache: HashMap::new(),
            next_at_ms: HashMap::new(),
            denied: HashMap::new(),
            lost: BTreeSet::new(),
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Entries held in the cache, expired ones included until the next eviction.
    pub fn cached(&self) -> usize {
        self.cache.len()
    }

    /// When a provider may next be asked.
    pub fn next_at_ms(&self, provider: ProviderId) -> u64 {
        self.next_at_ms.get(&provider).copied().unwrap_or(0)
    }

    /// Somebody asks again by hand: a provider that refused this server gets another request.
    pub fn retry_denied(&mut self) {
        for denial in self.denied.values_mut() {
            denial.until_ms = 0;
        }
    }

    pub fn resolve(
        &mut self,
        capability: Capability,
        query: &Query,
        user: &UserChoice,
        now_ms: u64,
        transport: &mut dyn Transport,
    ) -> Resolved {
        let done = |resolution, from_cache, attempts| Resolved {
            resolution,
            from_cache,
            attempts,
        };
        if !self.settings.external || !user.external {
            return done(
                Resolution::Unavailable(Unavailable::Disabled),
                false,
                vec![],
            );
        }
        let order = self
            .settings
            .priority
            .get(&capability)
            .cloned()
            .unwrap_or_default();
        let served: Vec<(ProviderId, String)> = order
            .iter()
            .filter_map(|p| {
                let adapter = self.adapters.iter().find(|a| a.id() == *p)?;
                Some((*p, adapter.path(capability, query)?))
            })
            .collect();
        if served.is_empty() {
            return done(
                Resolution::Unavailable(Unavailable::NoProvider),
                false,
                vec![],
            );
        }
        let allowed: Vec<(ProviderId, String)> = served
            .into_iter()
            .filter(|(p, _)| {
                self.settings.providers.get(p).is_some_and(|x| x.enabled)
                    && !user.disabled.contains(p)
            })
            .collect();
        if allowed.is_empty() {
            return done(
                Resolution::Unavailable(Unavailable::Disabled),
                false,
                vec![],
            );
        }

        let key = query.cache_key(capability);
        if let Some(hit) = self.cache.get(&key).filter(|c| c.expires_ms > now_ms) {
            match &hit.value {
                Some((answer, provider)) if allowed.iter().any(|(p, _)| p == provider) => {
                    let resolution = Resolution::Found {
                        answer: answer.clone(),
                        provider: *provider,
                    };
                    return done(resolution, true, vec![]);
                }
                None => return done(Resolution::Empty, true, vec![]),
                Some(_) => {}
            }
        }

        let mut attempts = Vec::new();
        let mut empty = 0;
        let mut denied = 0;
        let mut waiting = Vec::new();
        for (provider, path) in &allowed {
            let provider = *provider;
            let policy = self.settings.providers[&provider].clone();
            if self
                .denied
                .get(&provider)
                .is_some_and(|d| d.until_ms > now_ms)
            {
                denied += 1;
                attempts.push(Attempt {
                    provider,
                    outcome: None,
                });
                continue;
            }
            let next = self.next_at(provider);
            if next > now_ms {
                waiting.push(next);
                attempts.push(Attempt {
                    provider,
                    outcome: None,
                });
                continue;
            }
            self.next_at_ms
                .insert(provider, now_ms + policy.min_interval_ms);
            let request = HttpRequest {
                provider,
                url: format!("https://{}{path}", provider.host()),
                headers: vec![
                    ("User-Agent".into(), self.settings.user_agent.clone()),
                    ("Accept".into(), "application/json".into()),
                ],
            };
            let outcome = match transport.send(&request, policy.timeout_ms) {
                Err(TransportError::Cancelled) => {
                    attempts.push(Attempt {
                        provider,
                        outcome: Some(Outcome::Cancelled),
                    });
                    return done(Resolution::Cancelled, false, attempts);
                }
                Err(TransportError::TimedOut) => Outcome::TimedOut,
                Err(TransportError::Unreachable) => {
                    self.lost.insert(provider);
                    self.defer(provider, now_ms + policy.backoff_ms);
                    Outcome::Transient {
                        status: None,
                        retry_after_ms: None,
                    }
                }
                Ok(response) => {
                    self.lost.remove(&provider);
                    self.classify(provider, capability, query, &response, now_ms)
                }
            };
            if let Outcome::Transient { .. } = outcome {
                waiting.push(self.next_at(provider));
            }
            attempts.push(Attempt {
                provider,
                outcome: Some(outcome.clone()),
            });
            match outcome {
                Outcome::Found { answer } => {
                    self.remember(key, capability, now_ms, Some((answer.clone(), provider)));
                    return done(Resolution::Found { answer, provider }, false, attempts);
                }
                Outcome::Empty => empty += 1,
                Outcome::Denied { .. } => denied += 1,
                _ => {}
            }
        }
        let lost = allowed.iter().all(|(p, _)| self.lost.contains(p));
        let resolution = if empty == allowed.len() {
            self.remember(key, capability, now_ms, None);
            Resolution::Empty
        } else if empty > 0 {
            Resolution::Empty // Not cached: another provider could not be asked.
        } else if denied == allowed.len() {
            Resolution::Unavailable(Unavailable::Denied)
        } else if waiting.len() + denied == allowed.len() {
            let retry_at_ms = waiting.into_iter().min().unwrap_or(now_ms);
            Resolution::Unavailable(if lost {
                Unavailable::Unreachable { retry_at_ms }
            } else {
                Unavailable::Busy { retry_at_ms }
            })
        } else {
            Resolution::Unavailable(Unavailable::Failed)
        };
        done(resolution, false, attempts)
    }

    fn next_at(&self, provider: ProviderId) -> u64 {
        self.next_at_ms(provider)
    }

    fn defer(&mut self, provider: ProviderId, until_ms: u64) {
        let next = self.next_at_ms.entry(provider).or_insert(0);
        *next = (*next).max(until_ms);
    }

    /// What a refusal, or an answer after one, says of the provider. 451 is about one item, and so
    /// may be any refusal of Cover Art Archive, whose covers are separate archive.org items.
    fn note_denial(&mut self, provider: ProviderId, status: u16, now_ms: u64) {
        match status {
            401 | 403 if provider != ProviderId::CoverArtArchive => {
                let held_ms = self
                    .denied
                    .get(&provider)
                    .map_or(DENIED_FIRST, |d| (d.held_ms * 2).min(DAY));
                let until_ms = now_ms + held_ms;
                self.denied.insert(provider, Denial { until_ms, held_ms });
            }
            200..=299 | 404 | 410 => {
                self.denied.remove(&provider);
            }
            _ => {}
        }
    }

    fn classify(
        &mut self,
        provider: ProviderId,
        capability: Capability,
        query: &Query,
        response: &HttpResponse,
        now_ms: u64,
    ) -> Outcome {
        if provider == ProviderId::ItunesSearch && response.status == 403 {
            // Apple answers this to whoever goes over its calls per minute.
            self.defer(provider, now_ms + MINUTE);
            return Outcome::Transient {
                status: Some(403),
                retry_after_ms: None,
            };
        }
        self.note_denial(provider, response.status, now_ms);
        // ListenBrainz announces an exhausted window before refusing.
        let reset_ms = response
            .header("x-ratelimit-reset-in")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|s| s * 1000);
        if response
            .header("x-ratelimit-remaining")
            .and_then(|v| v.trim().parse::<u64>().ok())
            == Some(0)
            && let Some(reset) = reset_ms
        {
            self.defer(provider, now_ms + reset);
        }
        let retry_after_ms = response
            .header("retry-after")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|s| s * 1000)
            .or(reset_ms);
        match response.status {
            200..=299 => {
                let adapter = self
                    .adapters
                    .iter()
                    .find(|a| a.id() == provider)
                    .expect("adapter was selected");
                let Ok(body) = serde_json::from_slice::<Value>(&response.body) else {
                    return Outcome::Malformed;
                };
                match adapter.parse(capability, query, &body) {
                    Ok(Some(answer)) => Outcome::Found { answer },
                    Ok(None) => Outcome::Empty,
                    Err(Malformed) => Outcome::Malformed,
                }
            }
            404 | 410 => Outcome::Empty,
            401 | 403 | 451 => Outcome::Denied {
                status: response.status,
            },
            408 | 425 | 429 | 500..=599 => {
                let policy = &self.settings.providers[&provider];
                let wait = retry_after_ms
                    .unwrap_or(policy.backoff_ms)
                    .max(policy.min_interval_ms);
                self.defer(provider, now_ms + wait);
                Outcome::Transient {
                    status: Some(response.status),
                    retry_after_ms,
                }
            }
            status => Outcome::Failed { status },
        }
    }

    fn remember(
        &mut self,
        key: String,
        capability: Capability,
        now_ms: u64,
        value: Option<(Answer, ProviderId)>,
    ) {
        let fresh = self
            .settings
            .freshness
            .get(&capability)
            .copied()
            .unwrap_or(Freshness {
                found_ms: DAY,
                empty_ms: DAY,
            });
        let ttl = if value.is_some() {
            fresh.found_ms
        } else {
            fresh.empty_ms
        };
        if self.cache.len() >= self.settings.cache_entries {
            self.cache.retain(|_, c| c.expires_ms > now_ms);
            if self.cache.len() >= self.settings.cache_entries
                && let Some(oldest) = self
                    .cache
                    .iter()
                    .min_by_key(|(_, c)| c.expires_ms)
                    .map(|(k, _)| k.clone())
            {
                self.cache.remove(&oldest);
            }
        }
        self.cache.insert(
            key,
            Cached {
                expires_ms: now_ms + ttl,
                value,
            },
        );
    }
}
