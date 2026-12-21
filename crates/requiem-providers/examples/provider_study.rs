//! Measures the free providers of #86 with the real network, through the same broker the server will use.
//!
//! ```sh
//! cargo run -p requiem-providers --example provider_study -- runtime/provider-study/rust.json
//! ```
//!
//! Sends only artist names and catalogue identifiers, with a generic User-Agent. Writes every answer,
//! every request (provider, capability, outcome, milliseconds) and nothing else. Availability on
//! YouTube Music and the comparison with it are done afterwards by `tools/lab/provider_study.py`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use requiem_providers::*;
use serde_json::{Value, json};

const USER_AGENT: &str = "provider-study/0.1";

/// The #54 sample, Hard GZ, a low-coverage artist of the same scene and a well-known homonym.
const SEEDS: [(&str, &str); 8] = [
    ("C. Tangana", "sample54"),
    ("Recycled J", "sample54"),
    ("Natos y Waor", "sample54"),
    ("Nach", "sample54"),
    ("Delaossa", "sample54"),
    ("Hard GZ", "added"),
    ("Kase.O", "lowCoverage"),
    ("Nirvana", "homonym"),
];
const RADIO_RUNS: [RadioMode; 4] = [
    RadioMode::Medium,
    RadioMode::Medium,
    RadioMode::Medium,
    RadioMode::Hard,
];
const EXACT_CANDIDATES: usize = 3;
const COVERS_PER_ARTIST: usize = 5;

struct Net {
    agent: ureq::Agent,
    capability: Capability,
    calls: Vec<Value>,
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

struct Study {
    broker: Broker,
    net: Net,
    clock: Instant,
    user: UserChoice,
}

impl Study {
    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    /// Resolve, waiting out quotas and busy answers, and retrying timeouts and dropped connections
    /// after 15, 30 and 60 s. Denials and malformed answers are final.
    fn ask(&mut self, capability: Capability, query: Query) -> Resolved {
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

fn norm(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            c => c,
        })
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn outcome(resolved: &Resolved) -> Value {
    serde_json::to_value(&resolved.resolution)
        .map(|mut v| {
            if let Some(o) = v.as_object_mut() {
                o.remove("answer");
            }
            v
        })
        .unwrap_or(Value::Null)
}

fn image_for(study: &mut Study, wikidata: &WikidataId) -> Value {
    let file = study.ask(
        Capability::ArtistImage,
        Query::WikidataImage(wikidata.clone()),
    );
    let Some(Answer::ImageFile(name)) = file.answer().cloned() else {
        return json!({"wikidata": wikidata, "file": null, "outcome": outcome(&file)});
    };
    let image = study.ask(Capability::ArtistImage, Query::CommonsFile(name.clone()));
    json!({"wikidata": wikidata, "file": name, "image": image.answer(), "outcome": outcome(&image)})
}

fn study_seed(study: &mut Study, name: &str, group: &str) -> Value {
    eprintln!("· {name}");
    let search = study.ask(Capability::ArtistIdentity, Query::ArtistName(name.into()));
    let candidates = match search.answer() {
        Some(Answer::Artists(list)) => list.clone(),
        _ => vec![],
    };
    let exact: Vec<ArtistCandidate> = candidates
        .iter()
        .filter(|c| norm(&c.name) == norm(name))
        .cloned()
        .collect();
    let mut checked = Vec::new();
    for candidate in exact.iter().take(EXACT_CANDIDATES) {
        let details = study.ask(
            Capability::ArtistDetails,
            Query::Artist(candidate.mbid.clone()),
        );
        let titles = study.ask(
            Capability::ArtistRecordings,
            Query::Artist(candidate.mbid.clone()),
        );
        checked.push(json!({"candidate": candidate, "details": details.answer(), "recordings": titles.answer()}));
    }
    // Rule under test: the best-scored exact-name match. The study script checks it against the library proxy.
    let Some(chosen) = exact.first().cloned() else {
        return json!({"name": name, "group": group, "identity": {"search": outcome(&search), "candidates": candidates, "exact": checked}});
    };
    let details = match checked.first().map(|c| c["details"].clone()) {
        Some(v) if !v.is_null() => serde_json::from_value::<Answer>(v).ok(),
        _ => None,
    };
    let seed = chosen.mbid.clone();

    let mut radio_runs = Vec::new();
    let mut recordings: BTreeSet<Mbid> = BTreeSet::new();
    for (run, mode) in RADIO_RUNS.iter().enumerate() {
        let r = study.ask(
            Capability::RadioRecordings,
            Query::Radio {
                artist: seed.clone(),
                mode: *mode,
            },
        );
        let list = match r.answer() {
            Some(Answer::Radio(list)) => list.clone(),
            _ => vec![],
        };
        recordings.extend(list.iter().map(|x| x.recording.clone()));
        radio_runs.push(
            json!({"run": run + 1, "mode": mode, "outcome": outcome(&r), "recordings": list}),
        );
    }
    let similar = study.ask(Capability::SimilarArtists, Query::Artist(seed.clone()));

    let mut info: Vec<RecordingInfo> = Vec::new();
    let ids: Vec<Mbid> = recordings.into_iter().collect();
    for batch in ids.chunks(adapters::RECORDINGS_PER_REQUEST) {
        if let Some(Answer::Recordings(list)) = study
            .ask(
                Capability::RecordingDetails,
                Query::Recordings(batch.to_vec()),
            )
            .answer()
        {
            info.extend(list.iter().cloned());
        }
    }

    let groups = study.ask(Capability::ReleaseCalendar, Query::Artist(seed.clone()));
    let mut covers = Vec::new();
    if let Some(Answer::ReleaseGroups { items, .. }) = groups.answer() {
        let mut latest: Vec<&ReleaseGroupInfo> = items
            .iter()
            .filter(|g| {
                matches!(g.primary_type.as_deref(), Some("Album" | "Single" | "EP"))
                    && g.first_release_date.is_some()
            })
            .collect();
        latest.sort_by(|a, b| b.first_release_date.cmp(&a.first_release_date));
        for group in latest.into_iter().take(COVERS_PER_ARTIST) {
            let cover = study.ask(
                Capability::CoverArt,
                Query::ReleaseGroup(group.mbid.clone()),
            );
            covers
                .push(json!({"group": group, "cover": cover.answer(), "outcome": outcome(&cover)}));
        }
    }

    // Photos: the seed, and every artist LB Radio proposed.
    let mut wikidata: BTreeMap<String, Option<WikidataId>> = BTreeMap::new();
    if let Some(Answer::ArtistDetails(d)) = &details {
        wikidata.insert(d.mbid.as_str().to_owned(), d.wikidata.clone());
    }
    for rec in &info {
        for a in &rec.artists {
            wikidata
                .entry(a.mbid.as_str().to_owned())
                .or_insert_with(|| a.wikidata.clone());
        }
    }
    let radio_artists: BTreeSet<String> = radio_runs
        .iter()
        .flat_map(|r| r["recordings"].as_array().cloned().unwrap_or_default())
        .filter_map(|r| r["artist"].as_str().map(str::to_owned))
        .collect();
    let mut images = BTreeMap::new();
    for artist in radio_artists
        .iter()
        .chain(std::iter::once(&seed.as_str().to_owned()))
    {
        let entry = match wikidata.get(artist).cloned().flatten() {
            Some(q) => image_for(study, &q),
            None => json!({"wikidata": null}),
        };
        images.insert(artist.clone(), entry);
    }

    json!({
        "name": name, "group": group,
        "identity": {"search": outcome(&search), "candidates": candidates, "exact": checked, "chosen": chosen},
        "radio": radio_runs, "similar": similar.answer(), "similarOutcome": outcome(&similar),
        "recordings": info, "releaseGroups": groups.answer(), "releaseGroupsOutcome": outcome(&groups),
        "covers": covers, "images": images,
    })
}

/// `provider_study <report.json> [seed …]`: with seed names, study only those and merge them into an
/// existing report (to repeat the seeds a provider outage left without answers).
fn main() {
    let mut args = std::env::args().skip(1);
    let out = args
        .next()
        .unwrap_or_else(|| "runtime/provider-study/rust.json".into());
    let only: Vec<String> = args.collect();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut settings = Settings::new(USER_AGENT);
    // Repeated LB Radio runs measure its stability: they must reach the provider, not the cache.
    settings.freshness.insert(
        Capability::RadioRecordings,
        Freshness {
            found_ms: 0,
            empty_ms: 0,
        },
    );
    let mut study = Study {
        broker: Broker::new(settings),
        net: Net {
            agent,
            capability: Capability::ArtistIdentity,
            calls: Vec::new(),
        },
        clock: Instant::now(),
        user: UserChoice::default(),
    };
    let started = study.now();
    let wanted = SEEDS
        .iter()
        .filter(|(name, _)| only.is_empty() || only.iter().any(|o| o == name));
    let seeds: Vec<Value> = wanted
        .map(|(name, group)| study_seed(&mut study, name, group))
        .collect();
    let mut report = json!({
        "userAgent": USER_AGENT,
        "elapsedMs": study.now() - started,
        "settings": study.broker.settings(),
        "seeds": seeds,
        "calls": study.net.calls,
    });
    if !only.is_empty()
        && let Ok(text) = std::fs::read_to_string(&out)
    {
        let mut previous: Value = serde_json::from_str(&text).expect("previous report");
        let fresh = report["seeds"].as_array().cloned().unwrap_or_default();
        let list = previous["seeds"].as_array_mut().expect("seeds");
        for seed in fresh {
            match list.iter_mut().find(|s| s["name"] == seed["name"]) {
                Some(old) => *old = seed,
                None => list.push(seed),
            }
        }
        // Calls of every run are kept: failures are part of the measurement.
        let calls = report["calls"].as_array().cloned().unwrap_or_default();
        previous["calls"]
            .as_array_mut()
            .expect("calls")
            .extend(calls);
        previous["elapsedMs"] = json!(
            previous["elapsedMs"].as_u64().unwrap_or(0) + report["elapsedMs"].as_u64().unwrap_or(0)
        );
        report = previous;
    }
    if let Some(dir) = std::path::Path::new(&out).parent() {
        std::fs::create_dir_all(dir).expect("output folder");
    }
    std::fs::write(&out, serde_json::to_string_pretty(&report).unwrap()).expect("write report");
    eprintln!(
        "{} requests in {} s → {out}",
        study.net.calls.len(),
        (study.now() - started) / 1000
    );
}
