//! Stream locations resolved by the helper, kept by Rust: they stay usable after the helper
//! stops, and concurrent requests for one video share one resolution.

use super::{Cause, Clock, Failure, Helper, Priority};
use crate::library::KeyedLocks;
use indexmap::{IndexMap, IndexSet};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A resolved URL is used until this long before the provider's own expiry (0.X
/// `StreamInfoCache`): at least a minute, at most three hours, and half an hour when the provider
/// states no expiry.
const MARGIN: u64 = 10 * 60;
const SHORTEST: u64 = 60;
const LONGEST: u64 = 3 * 3600;
const UNDATED: Duration = Duration::from_secs(30 * 60);
const DEADLINE: Duration = Duration::from_secs(30);
/// How long a song that cannot be had is believed gone before the provider is asked again.
const GONE: Duration = Duration::from_secs(10 * 60);
/// The same for a failure nobody has a name for: it may be anything.
const UNKNOWN: Duration = Duration::from_secs(60);
/// No new extraction in this long after the provider asked for fewer requests.
pub(crate) const PAUSE: Duration = Duration::from_secs(60);

/// How long a location is used: from the expiry the helper read, or the URL's own `expire`.
fn lifetime(url: &str, expires: Option<u64>) -> Duration {
    let expires = expires.or_else(|| {
        reqwest::Url::parse(url)
            .ok()?
            .query_pairs()
            .find(|(k, _)| k == "expire")?
            .1
            .parse()
            .ok()
    });
    let Some(expires) = expires else {
        return UNDATED;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let left = expires.saturating_sub(now).saturating_sub(MARGIN);
    Duration::from_secs(left.clamp(SHORTEST, LONGEST))
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Resolved {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub ext: Option<String>,
}

/// Who answered that a song cannot be had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum From {
    /// The provider, or the helper, just now.
    Extraction,
    /// The same extraction, asked for by somebody else who was first.
    Shared,
    /// An earlier answer that still stands.
    Remembered,
    /// Nobody was asked: the provider wants fewer requests.
    Paused,
}

/// Why there is no location.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Refusal {
    pub failure: Failure,
    pub from: From,
    /// When the provider limits requests, how long until it is asked again.
    pub wait: Option<Duration>,
}

/// What was last answered about a video.
struct Known {
    failure: Failure,
    /// Its place among the questions: whoever asked before it gets this same answer.
    turn: u64,
    /// Whoever asks later does too, until then.
    until: Instant,
}

pub(crate) struct Streams {
    capacity: usize,
    clock: Arc<dyn Clock>,
    cache: Mutex<IndexMap<String, (Arc<Resolved>, Instant)>>,
    /// Failures of the last videos. A queue that keeps offering one that is gone does not run
    /// yt-dlp in a loop; a passing one is only for those who were already waiting.
    failures: Mutex<IndexMap<String, Known>>,
    turns: AtomicU64,
    /// The provider asked for fewer requests: no new extraction until then.
    paused: Mutex<Option<Instant>>,
    /// Videos whose last location was refused: the next one is asked for in another session, since
    /// the provider refuses every location of the same one.
    refusals: Mutex<IndexSet<String>>,
    locks: KeyedLocks<String>,
}

impl Streams {
    pub(crate) fn new(capacity: usize, clock: Arc<dyn Clock>) -> Self {
        Self {
            capacity,
            clock,
            cache: Mutex::default(),
            failures: Mutex::default(),
            turns: AtomicU64::new(0),
            paused: Mutex::default(),
            refusals: Mutex::default(),
            locks: KeyedLocks::default(),
        }
    }

    fn cached(&self, video: &str) -> Option<Arc<Resolved>> {
        let mut cache = self.cache.lock().unwrap();
        match cache.get(video) {
            Some((resolved, until)) if self.clock.now() < *until => {
                let resolved = resolved.clone();
                // Most recently used last: the first entry is the one to evict.
                let index = cache.get_index_of(video).unwrap();
                let last = cache.len() - 1;
                cache.move_index(index, last);
                Some(resolved)
            }
            Some(_) => {
                cache.shift_remove(video);
                None
            }
            None => None,
        }
    }

    fn turn(&self) -> u64 {
        self.turns.fetch_add(1, Ordering::SeqCst)
    }

    /// The answer there already is about `video` for whoever asked at `turn`.
    fn known(&self, video: &str, turn: u64) -> Option<Refusal> {
        let mut failures = self.failures.lock().unwrap();
        let known = failures.get(video)?;
        let from = if turn < known.turn {
            From::Shared
        } else if self.clock.now() < known.until {
            From::Remembered
        } else {
            failures.shift_remove(video);
            return None;
        };
        let failure = known.failure.clone();
        let wait =
            (failure.cause() == Cause::Limited).then(|| self.pause_left().unwrap_or_default());
        Some(Refusal {
            failure,
            from,
            wait,
        })
    }

    /// Whether `video` is known to be impossible to play now, without asking anybody.
    pub(crate) fn gone(&self, video: &str) -> bool {
        self.known(video, u64::MAX).is_some()
    }

    /// The provider asked for fewer requests: no extraction for a while, of any song.
    pub(crate) fn limited(&self) {
        let mut paused = self.paused.lock().unwrap();
        let until = self.clock.now() + PAUSE;
        if paused.is_none_or(|t| self.clock.now() >= t) {
            eprintln!(
                "WARNING: requiem.preview the provider limits requests: no extraction for {} s",
                PAUSE.as_secs()
            );
        }
        *paused = Some(until);
    }

    /// How long until songs are extracted again, when they are not now.
    pub(crate) fn pause_left(&self) -> Option<Duration> {
        let left = self
            .paused
            .lock()
            .unwrap()
            .as_ref()?
            .saturating_duration_since(self.clock.now());
        (!left.is_zero()).then_some(left)
    }

    #[cfg(test)]
    pub(crate) fn forget_pause(&self) {
        *self.paused.lock().unwrap() = None;
    }

    fn failed(&self, video: &str, failure: Failure) -> Refusal {
        let cause = failure.cause();
        if cause == Cause::Limited {
            self.limited();
        }
        let stands = match cause {
            Cause::Unavailable => GONE,
            Cause::Unknown => UNKNOWN,
            _ => Duration::ZERO,
        };
        let known = Known {
            failure: failure.clone(),
            turn: self.turn(),
            until: self.clock.now() + stands,
        };
        let mut failures = self.failures.lock().unwrap();
        failures.shift_remove(video);
        failures.insert(video.to_owned(), known);
        while failures.len() > self.capacity {
            failures.shift_remove_index(0);
        }
        Refusal {
            failure,
            from: From::Extraction,
            wait: self.pause_left().filter(|_| cause == Cause::Limited),
        }
    }

    /// Whether a usable location of `video` is kept now.
    pub(crate) fn cached_now(&self, video: &str) -> bool {
        self.cached(video).is_some()
    }

    /// The location of `video`, from the cache or resolved once by the helper. Those who ask while it
    /// is being resolved get the same answer, also when it is that it cannot be had.
    pub(crate) async fn resolve(
        &self,
        helper: &Arc<Helper>,
        account: i64,
        priority: Priority,
        video: &str,
    ) -> Result<Arc<Resolved>, Refusal> {
        let turn = self.turn();
        if let Some(found) = self.cached(video) {
            return Ok(found);
        }
        let lock = self.locks.get(video.to_owned());
        let _one = lock.lock().await;
        if let Some(found) = self.cached(video) {
            return Ok(found);
        }
        if let Some(refusal) = self.known(video, turn) {
            return Err(refusal);
        }
        if let Some(left) = self.pause_left() {
            return Err(Refusal {
                failure: Failure::Remote {
                    kind: "limited".into(),
                    message: "waiting for the provider".into(),
                    retryable: true,
                    said: None,
                },
                from: From::Paused,
                wait: Some(left),
            });
        }
        let again = self.refusals.lock().unwrap().shift_remove(video);
        let answer = helper
            .call(
                account,
                priority,
                "resolve",
                json!({"videoId": video, "refused": again}),
                DEADLINE,
                None,
            )
            .await
            .map_err(|failure| self.failed(video, failure))?;
        let Some(url) = answer["url"].as_str() else {
            return Err(self.failed(
                video,
                Failure::Remote {
                    kind: "malformed".into(),
                    message: "no url".into(),
                    retryable: false,
                    said: None,
                },
            ));
        };
        let headers = answer["headers"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
            .collect();
        let resolved = Arc::new(Resolved {
            url: url.to_owned(),
            headers,
            ext: answer["ext"].as_str().map(str::to_owned),
        });
        let lifetime = lifetime(&resolved.url, answer["expires"].as_u64());
        let mut cache = self.cache.lock().unwrap();
        cache.insert(
            video.to_owned(),
            (resolved.clone(), self.clock.now() + lifetime),
        );
        while cache.len() > self.capacity {
            cache.shift_remove_index(0);
        }
        Ok(resolved)
    }

    /// The provider moved `video` to another of its servers: that location is kept instead.
    pub(crate) fn replace(&self, video: &str, url: String, headers: Vec<(String, String)>) {
        let lifetime = lifetime(&url, None);
        let resolved = Arc::new(Resolved {
            url,
            headers,
            ext: None,
        });
        let mut cache = self.cache.lock().unwrap();
        cache.shift_remove(video);
        cache.insert(video.to_owned(), (resolved, self.clock.now() + lifetime));
        while cache.len() > self.capacity {
            cache.shift_remove_index(0);
        }
    }

    /// Forgets a location the provider refused (e.g. 403 on the first byte).
    pub(crate) fn forget(&self, video: &str) {
        self.cache.lock().unwrap().shift_remove(video);
        let mut refusals = self.refusals.lock().unwrap();
        refusals.insert(video.to_owned());
        while refusals.len() > self.capacity {
            refusals.shift_remove_index(0);
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.cache.lock().unwrap().len()
    }
}
