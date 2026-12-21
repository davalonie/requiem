//! MusicBrainz web service 2: identity, details, an artist's recordings and release groups.
//! <https://musicbrainz.org/doc/MusicBrainz_API>. One request per second per client; a busy server
//! answers 503 with `Retry-After`.

use serde_json::Value;

use super::{Adapter, Malformed, mbid, names, text, wikidata_from_links};
use crate::contract::{
    Answer, ArtistCandidate, ArtistDetails, Capability, ProviderId, Query, ReleaseGroupInfo,
};
use crate::http::encode;

pub struct MusicBrainz;

/// A Lucene phrase: quotes and backslashes escaped.
fn phrase(name: &str) -> String {
    let escaped: String = name
        .chars()
        .flat_map(|c| {
            if matches!(c, '"' | '\\') {
                vec!['\\', c]
            } else {
                vec![c]
            }
        })
        .collect();
    format!("\"{escaped}\"")
}

impl Adapter for MusicBrainz {
    fn id(&self) -> ProviderId {
        ProviderId::MusicBrainz
    }

    fn path(&self, capability: Capability, query: &Query) -> Option<String> {
        Some(match (capability, query) {
            (Capability::ArtistIdentity, Query::ArtistName(name)) if !name.trim().is_empty() => {
                format!(
                    "/ws/2/artist/?query={}&fmt=json&limit=10",
                    encode(&format!("artist:{}", phrase(name.trim())))
                )
            }
            (Capability::ArtistDetails, Query::Artist(id)) => {
                format!(
                    "/ws/2/artist/{}?inc=url-rels+tags+genres&fmt=json",
                    id.as_str()
                )
            }
            (Capability::ArtistRecordings, Query::Artist(id)) => {
                format!("/ws/2/recording?artist={}&limit=100&fmt=json", id.as_str())
            }
            (Capability::ReleaseCalendar, Query::Artist(id)) => {
                format!(
                    "/ws/2/release-group?artist={}&limit=100&fmt=json",
                    id.as_str()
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
        match capability {
            Capability::ArtistIdentity => {
                let list = body["artists"].as_array().ok_or(Malformed)?;
                let found: Vec<ArtistCandidate> = list
                    .iter()
                    .filter_map(|a| {
                        Some(ArtistCandidate {
                            mbid: mbid(&a["id"])?,
                            name: text(&a["name"])?,
                            score: a["score"].as_u64().unwrap_or(0).min(100) as u8,
                            country: text(&a["country"]),
                            kind: text(&a["type"]),
                            disambiguation: text(&a["disambiguation"]),
                            tags: names(&a["tags"], "name"),
                        })
                    })
                    .collect();
                Ok((!found.is_empty()).then_some(Answer::Artists(found)))
            }
            Capability::ArtistDetails => {
                let (Some(id), Some(name)) = (mbid(&body["id"]), text(&body["name"])) else {
                    return Err(Malformed);
                };
                let links = body["relations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r["url"]["resource"].as_str());
                Ok(Some(Answer::ArtistDetails(ArtistDetails {
                    mbid: id,
                    name,
                    country: text(&body["country"]),
                    area: text(&body["area"]["name"]),
                    disambiguation: text(&body["disambiguation"]),
                    genres: names(&body["genres"], "name"),
                    tags: names(&body["tags"], "name"),
                    wikidata: wikidata_from_links(links),
                })))
            }
            Capability::ArtistRecordings => {
                let list = body["recordings"].as_array().ok_or(Malformed)?;
                let titles: Vec<String> = list.iter().filter_map(|r| text(&r["title"])).collect();
                let total = body["recording-count"]
                    .as_u64()
                    .unwrap_or(titles.len() as u64);
                Ok((!titles.is_empty()).then_some(Answer::RecordingTitles { titles, total }))
            }
            Capability::ReleaseCalendar => {
                let list = body["release-groups"].as_array().ok_or(Malformed)?;
                let items: Vec<ReleaseGroupInfo> = list
                    .iter()
                    .filter_map(|g| {
                        Some(ReleaseGroupInfo {
                            mbid: mbid(&g["id"])?,
                            title: text(&g["title"])?,
                            primary_type: text(&g["primary-type"]),
                            secondary_types: g["secondary-types"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(text)
                                .collect(),
                            first_release_date: text(&g["first-release-date"]),
                        })
                    })
                    .collect();
                let total = body["release-group-count"]
                    .as_u64()
                    .unwrap_or(items.len() as u64);
                Ok((!items.is_empty()).then_some(Answer::ReleaseGroups { items, total }))
            }
            _ => Err(Malformed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_query_quotes_the_name() {
        let path = MusicBrainz
            .path(
                Capability::ArtistIdentity,
                &Query::ArtistName("Say \"hi\"".into()),
            )
            .unwrap();
        assert_eq!(
            path,
            "/ws/2/artist/?query=artist%3A%22Say%20%5C%22hi%5C%22%22&fmt=json&limit=10"
        );
        assert!(
            MusicBrainz
                .path(Capability::ArtistIdentity, &Query::ArtistName("  ".into()))
                .is_none()
        );
    }
}
