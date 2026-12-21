//! Stream locations resolved by the helper, kept by Rust: they stay usable after the helper
//! stops, and concurrent requests for one video share one resolution.

use super::{Failure, Helper, Priority};
use crate::library::KeyedLocks;
use indexmap::IndexMap;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A resolved URL is used until this long before the provider's own expiry.
const MARGIN: Duration = Duration::from_secs(10 * 60);
/// And never longer than this, nor longer than an hour when the provider gives no expiry.
const LONGEST: Duration = Duration::from_secs(6 * 3600);
const UNDATED: Duration = Duration::from_secs(3600);
const DEADLINE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Resolved {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub ext: Option<String>,
}

pub(crate) struct Streams {
    capacity: usize,
    cache: Mutex<IndexMap<String, (Arc<Resolved>, Instant)>>,
    locks: KeyedLocks<String>,
}

impl Streams {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            cache: Mutex::default(),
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
        let answer = helper
            .call(
                account,
                priority,
                "resolve",
                json!({"videoId": video}),
                DEADLINE,
                None,
            )
            .await?;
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
        let lifetime = match answer["expires"].as_u64() {
            Some(expires) => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                Duration::from_secs(expires.saturating_sub(now))
                    .saturating_sub(MARGIN)
                    .min(LONGEST)
            }
            None => UNDATED,
        };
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

    /// Forgets a location the provider refused (e.g. 403 on the first byte).
    pub(crate) fn forget(&self, video: &str) {
        self.cache.lock().unwrap().shift_remove(video);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.cache.lock().unwrap().len()
    }
}
