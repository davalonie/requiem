//! The blocking transport and the patient resolver shared by the study examples.

use std::time::{Duration, Instant};

use requiem_providers::*;
use serde_json::{Value, json};

pub const USER_AGENT: &str = "provider-study/0.1";

/// Redirects are followed by hand, only to the provider's own hosts; the broker sets the User-Agent.
pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into()
}

pub struct Net {
    pub agent: ureq::Agent,
    pub capability: Capability,
    pub calls: Vec<Value>,
}

fn host_of(url: &str) -> &str {
    url.split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .unwrap_or("")
}

impl Transport for Net {
    fn send(
        &mut self,
        request: &HttpRequest,
        timeout_ms: u64,
    ) -> Result<HttpResponse, TransportError> {
        let started = Instant::now();
        let mut url = request.url.clone();
        let mut result = Err(TransportError::Unreachable);
        for _ in 0..4 {
            let mut call = self
                .agent
                .get(&url)
                .config()
                .timeout_global(Some(Duration::from_millis(timeout_ms)))
                .build();
            for (k, v) in &request.headers {
                call = call.header(k.as_str(), v.as_str());
            }
            result = match call.call() {
                Ok(mut response) => {
                    let status = response.status().as_u16();
                    let headers: Vec<(String, String)> = response
                        .headers()
                        .iter()
                        .filter_map(|(k, v)| {
                            Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned()))
                        })
                        .collect();
                    if (300..400).contains(&status) {
                        let location = headers
                            .iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case("location"))
                            .map(|(_, v)| v.clone());
                        match location {
                            Some(next)
                                if next.starts_with("https://")
                                    && request.provider.allows(host_of(&next)) =>
                            {
                                url = next;
                                continue;
                            }
                            _ => Err(TransportError::Unreachable),
                        }
                    } else {
                        let body = response
                            .body_mut()
                            .with_config()
                            .limit(20 * 1024 * 1024)
                            .read_to_vec();
                        body.map(|body| HttpResponse {
                            status,
                            headers,
                            body,
                        })
                        .map_err(|e| match e {
                            ureq::Error::Timeout(_) => TransportError::TimedOut,
                            _ => TransportError::Unreachable,
                        })
                    }
                }
                Err(ureq::Error::Timeout(_)) => Err(TransportError::TimedOut),
                Err(_) => Err(TransportError::Unreachable),
            };
            break;
        }
        let outcome = match &result {
            Ok(r) => json!(r.status),
            Err(e) => json!(format!("{e:?}")),
        };
        self.calls.push(json!({
            "provider": request.provider, "capability": self.capability, "status": outcome,
            "ms": started.elapsed().as_millis() as u64, "bytes": result.as_ref().map(|r| r.body.len()).unwrap_or(0),
        }));
        result
    }
}

pub struct Study {
    pub broker: Broker,
    pub net: Net,
    pub clock: Instant,
    pub user: UserChoice,
}

impl Study {
    pub fn now(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    /// Resolve, waiting out quotas and busy answers, and retrying timeouts and dropped connections
    /// after 15, 30 and 60 s. Denials and malformed answers are final.
    pub fn ask(&mut self, capability: Capability, query: Query) -> Resolved {
        self.net.capability = capability;
        let mut last = None;
        let mut retries = 0;
        for _ in 0..12 {
            let now = self.now();
            let resolved = self
                .broker
                .resolve(capability, &query, &self.user, now, &mut self.net);
            match resolved.resolution {
                Resolution::Unavailable(Unavailable::Busy { retry_at_ms }) => {
                    std::thread::sleep(Duration::from_millis(retry_at_ms.saturating_sub(now) + 10));
                }
                Resolution::Unavailable(Unavailable::Failed)
                    if retries < 3
                        && resolved.attempts.iter().all(|a| {
                            matches!(
                                a.outcome,
                                Some(Outcome::TimedOut | Outcome::Transient { .. })
                            )
                        }) =>
                {
                    std::thread::sleep(Duration::from_secs(15 << retries));
                    retries += 1;
                }
                _ => return resolved,
            }
            last = Some(resolved);
        }
        last.expect("at least one attempt")
    }
}
