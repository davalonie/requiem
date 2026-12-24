//! ListenBrainz without an account: LB Radio by artist MBID, recording metadata, and the labs similarity
//! dataset. <https://listenbrainz.readthedocs.io/en/latest/users/api/>. The API reports its quota in
//! `X-RateLimit-*` headers.

use serde_json::Value;

use super::{Adapter, Malformed, mbid, text, wikidata_from_links};
use crate::contract::{
    Answer, Capability, CreditedArtist, GenreRecording, ProviderId, Query, RadioRecording,
    RecordingInfo, SimilarArtist,
};
use crate::http::encode;

pub struct ListenBrainz;
pub struct ListenBrainzLabs;

/// The most recordings asked about in one metadata request.
pub const RECORDINGS_PER_REQUEST: usize = 50;

/// The dataset ListenBrainz uses for its own similar-artist pages.
const SIMILARITY: &str =
    "session_based_days_7500_session_300_contribution_5_threshold_10_limit_100_filter_True_skip_30";

impl Adapter for ListenBrainz {
    fn id(&self) -> ProviderId {
        ProviderId::ListenBrainz
    }

    fn path(&self, capability: Capability, query: &Query) -> Option<String> {
        Some(match (capability, query) {
            // The parameters of the #54 sample, so that both measurements compare.
            (Capability::RadioRecordings, Query::Radio { artist, mode }) => format!(
                "/1/lb-radio/artist/{}?mode={}&max_similar_artists=10&max_recordings_per_artist=5&pop_begin=0&pop_end=100",
                artist.as_str(),
                mode.as_str()
            ),
            // The less popular third is mostly recordings nobody can play.
            (Capability::GenreRecordings, Query::Genre(genre)) => format!(
                "/1/lb-radio/tags?tag={}&operator=and&pop_begin=33&pop_end=100&count=100",
                encode(genre.as_str())
            ),
            (Capability::RecordingDetails, Query::Recordings(ids))
                if !ids.is_empty() && ids.len() <= RECORDINGS_PER_REQUEST =>
            {
                let ids: Vec<&str> = ids.iter().map(|m| m.as_str()).collect();
                format!(
                    "/1/metadata/recording/?recording_mbids={}&inc=artist%20tag%20release",
                    ids.join(",")
                )
            }
            _ => return None,
        })
    }

    fn parse(
        &self,
        capability: Capability,
        _query: &Query,
        body: &Value,
    ) -> Result<Option<Answer>, Malformed> {
        if capability == Capability::GenreRecordings {
            let found: Vec<GenreRecording> = body
                .as_array()
                .ok_or(Malformed)?
                .iter()
                .filter_map(|r| {
                    Some(GenreRecording {
                        recording: mbid(&r["recording_mbid"])?,
                        popularity: r["percent"].as_f64().unwrap_or(0.0).clamp(0.0, 100.0),
                    })
                })
                .collect();
            return Ok((!found.is_empty()).then_some(Answer::GenreRecordings(found)));
        }
        let map = body.as_object().ok_or(Malformed)?;
        match capability {
            Capability::RadioRecordings => {
                let mut found = Vec::new();
                for list in map.values() {
                    for r in list.as_array().ok_or(Malformed)? {
                        let (Some(recording), Some(artist)) =
                            (mbid(&r["recording_mbid"]), mbid(&r["similar_artist_mbid"]))
                        else {
                            continue;
                        };
                        found.push(RadioRecording {
                            recording,
                            artist,
                            artist_name: text(&r["similar_artist_name"]).unwrap_or_default(),
                            listens: r["total_listen_count"].as_u64().unwrap_or(0),
                        });
                    }
                }
                Ok((!found.is_empty()).then_some(Answer::Radio(found)))
            }
            Capability::RecordingDetails => {
                let mut found = Vec::new();
                for (key, r) in map {
                    let Some(id) = mbid(&Value::String(key.clone())) else {
                        continue;
                    };
                    let Some(title) = text(&r["recording"]["name"]) else {
                        continue;
                    };
                    let artists = r["artist"]["artists"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|a| {
                            let links = a["rels"]
                                .as_object()
                                .into_iter()
                                .flatten()
                                .filter_map(|(_, v)| v.as_str());
                            Some(CreditedArtist {
                                mbid: mbid(&a["artist_mbid"])?,
                                name: text(&a["name"])?,
                                area: text(&a["area"]),
                                wikidata: wikidata_from_links(links),
                            })
                        })
                        .collect();
                    let mut tags: Vec<(i64, String)> = r["tag"]["artist"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|t| Some((t["count"].as_i64().unwrap_or(0), text(&t["tag"])?)))
                        .collect();
                    tags.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                    tags.dedup_by(|a, b| a.1 == b.1);
                    found.push(RecordingInfo {
                        mbid: id,
                        title,
                        credit: text(&r["artist"]["name"]).unwrap_or_default(),
                        artists,
                        length_ms: r["recording"]["length"].as_u64(),
                        first_release_date: text(&r["recording"]["first_release_date"]),
                        release: text(&r["release"]["name"]),
                        release_group: mbid(&r["release"]["release_group_mbid"]),
                        has_cover: r["release"]["caa_id"].as_u64().is_some(),
                        artist_tags: tags.into_iter().map(|(_, t)| t).collect(),
                    });
                }
                found.sort_by(|a, b| a.mbid.cmp(&b.mbid));
                Ok((!found.is_empty()).then_some(Answer::Recordings(found)))
            }
            _ => Err(Malformed),
        }
    }
}

impl Adapter for ListenBrainzLabs {
    fn id(&self) -> ProviderId {
        ProviderId::ListenBrainzLabs
    }

    fn path(&self, capability: Capability, query: &Query) -> Option<String> {
        match (capability, query) {
            (Capability::SimilarArtists, Query::Artist(id)) => Some(format!(
                "/similar-artists/json?artist_mbids={}&algorithm={SIMILARITY}",
                id.as_str()
            )),
            _ => None,
        }
    }

    fn parse(
        &self,
        _capability: Capability,
        query: &Query,
        body: &Value,
    ) -> Result<Option<Answer>, Malformed> {
        let list = body.as_array().ok_or(Malformed)?;
        let seed = match query {
            Query::Artist(id) => Some(id),
            _ => None,
        };
        let found: Vec<SimilarArtist> = list
            .iter()
            .filter_map(|a| {
                let id = mbid(&a["artist_mbid"])?;
                (Some(&id) != seed).then_some(())?;
                Some(SimilarArtist {
                    mbid: id,
                    name: text(&a["name"])?,
                    score: a["score"].as_f64().unwrap_or(0.0),
                    comment: text(&a["comment"]),
                })
            })
            .collect();
        Ok((!found.is_empty()).then_some(Answer::Similar(found)))
    }
}
