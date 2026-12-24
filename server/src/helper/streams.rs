//! Stream locations resolved by the helper, kept by Rust: they stay usable after the helper
//! stops, and concurrent requests for one video share one resolution.

use super::{Failure, Helper, Priority};
use crate::library::KeyedLocks;
use indexmap::{IndexMap, IndexSet};
use serde_json::json;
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
/// How long a lasting refusal is believed before the provider is asked again.
const DENIED: Duration = Duration::from_secs(10 * 60);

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

pub(crate) struct Streams {
    capacity: usize,
    cache: Mutex<IndexMap<String, (Arc<Resolved>, Instant)>>,
    /// Videos the provider refused for good (removed, private, blocked here), with when to ask
    /// again: a queue that keeps offering one does not run yt-dlp in a loop.
    denied: Mutex<IndexMap<String, (Failure, Instant)>>,
    /// Videos whose last location was refused: the next one is asked for in another session, since
    /// the provider refuses every location of the same one.
    refusals: Mutex<IndexSet<String>>,
    locks: KeyedLocks<String>,
}

impl Streams {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            cache: Mutex::default(),
            denied: Mutex::default(),
            refusals: Mutex::default(),
            locks: KeyedLocks::default(),
        }
    }

    fn cached(&self, video: &str) -> Option<Arc<Resolved>> {
        let mut cache = self.cache.lock().unwrap();
        match cache.get(video) {
            Some((resolved, until)) if Instant::now() < *until => {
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

    /// The provider's lasting refusal of `video`, while it stands.
    fn refused(&self, video: &str) -> Option<Failure> {
        let mut denied = self.denied.lock().unwrap();
        match denied.get(video) {
            Some((failure, until)) if Instant::now() < *until => Some(failure.clone()),
            Some(_) => {
                denied.shift_remove(video);
                None
            }
            None => None,
        }
    }

    /// Whether a usable location of `video` is kept now.
    pub(crate) fn cached_now(&self, video: &str) -> bool {
        self.cached(video).is_some()
    }

    /// The location of `video`, from the cache or resolved once by the helper.
    pub(crate) async fn resolve(
        &self,
        helper: &Arc<Helper>,
        account: i64,
        priority: Priority,
        video: &str,
    ) -> Result<Arc<Resolved>, Failure> {
        if let Some(found) = self.cached(video) {
            return Ok(found);
        }
        let lock = self.locks.get(video.to_owned());
        let _one = lock.lock().await;
        if let Some(found) = self.cached(video) {
            return Ok(found);
        }
        if let Some(refused) = self.refused(video) {
            return Err(refused);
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
            .inspect_err(|failure| {
                if matches!(
                    failure,
                    Failure::Remote {
                        retryable: false,
                        ..
                    }
                ) {
                    let mut denied = self.denied.lock().unwrap();
                    denied.insert(video.to_owned(), (failure.clone(), Instant::now() + DENIED));
                    while denied.len() > self.capacity {
                        denied.shift_remove_index(0);
                    }
                }
            })?;
        let Some(url) = answer["url"].as_str() else {
            return Err(Failure::Remote {
                kind: "malformed".into(),
                message: "no url".into(),
                retryable: false,
            });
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
            (resolved.clone(), Instant::now() + lifetime),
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
        cache.insert(video.to_owned(), (resolved, Instant::now() + lifetime));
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
