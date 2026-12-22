//! MusicBrainz web service 2: identity, details, an artist's recordings and release groups.
//! <https://musicbrainz.org/doc/MusicBrainz_API>. One request per second per client; a busy server
//! answers 503 with `Retry-After`.

use serde_json::Value;

use super::{Adapter, Malformed, mbid, names, text, wikidata_from_links};
use crate::contract::{
    Answer, ArtistCandidate, ArtistDetails, Capability, ProviderId, Query, ReleaseGroupInfo,
    ReleaseTrack,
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
                    "/ws/2/release-group?artist={}&inc=artist-credits&limit=100&fmt=json",
                    id.as_str()
                )
            }
            // Its editions with their songs: the first one that lists them is used.
            (Capability::ReleaseTracks, Query::ReleaseGroup(id)) => {
                format!(
                    "/ws/2/release?release-group={}&inc=recordings+artist-credits&limit=5&fmt=json",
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
                            credit: credit(&g["artist-credit"]),
                        })
                    })
                    .collect();
                let total = body["release-group-count"]
                    .as_u64()
                    .unwrap_or(items.len() as u64);
                Ok((!items.is_empty()).then_some(Answer::ReleaseGroups { items, total }))
            }
            Capability::ReleaseTracks => {
                let editions = body["releases"].as_array().ok_or(Malformed)?;
                let tracks = editions.iter().map(edition_tracks).find(|t| !t.is_empty());
                Ok(tracks.map(Answer::Tracks))
            }
            _ => Err(Malformed),
        }
    }
}

/// `[{"name": "Kensi", "joinphrase": " & "}, {"name": "Nach"}]` → `Kensi & Nach`.
fn credit(parts: &Value) -> Option<String> {
    let printed: String = parts
        .as_array()?
        .iter()
        .map(|p| {
            let name = p["name"].as_str().or(p["artist"]["name"].as_str());
            format!(
                "{}{}",
                name.unwrap_or(""),
                p["joinphrase"].as_str().unwrap_or("")
            )
        })
        .collect();
    let printed = printed.trim();
    (!printed.is_empty()).then(|| printed.to_owned())
}

fn edition_tracks(edition: &Value) -> Vec<ReleaseTrack> {
    let whole = credit(&edition["artist-credit"]).unwrap_or_default();
    let mut found = Vec::new();
    for (disc, medium) in edition["media"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        for (position, t) in medium["tracks"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let Some(title) = text(&t["title"]).or_else(|| text(&t["recording"]["title"])) else {
                continue;
            };
            found.push(ReleaseTrack {
                title,
                credit: credit(&t["artist-credit"]).unwrap_or_else(|| whole.clone()),
                disc: disc as u32 + 1,
                position: position as u32 + 1,
                length_ms: t["length"].as_u64().or(t["recording"]["length"].as_u64()),
                date: None,
                release: None,
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::Mbid;
    use serde_json::json;

    #[test]
    fn a_release_group_gives_the_songs_of_its_first_edition_that_lists_them() {
        let group = Mbid::parse("11111111-1111-4111-8111-111111111111").unwrap();
        let query = Query::ReleaseGroup(group);
        assert_eq!(
            MusicBrainz.path(Capability::ReleaseTracks, &query).unwrap(),
            "/ws/2/release?release-group=11111111-1111-4111-8111-111111111111&inc=recordings+artist-credits&limit=5&fmt=json"
        );
        let body = json!({"releases": [
            {"title": "Sin pistas", "media": []},
            {"artist-credit": [{"name": "Kensi", "joinphrase": " & "}, {"name": "Nach"}], "media": [
                {"tracks": [{"title": "Uno", "length": 180000}, {"recording": {"title": "Dos", "length": 200000}}]},
                {"tracks": [{"title": "Tres", "artist-credit": [{"name": "Nach"}]}, {"length": 1}]}]}
        ]});
        let Ok(Some(Answer::Tracks(tracks))) =
            MusicBrainz.parse(Capability::ReleaseTracks, &query, &body)
        else {
            panic!("tracks expected")
        };
        let seen: Vec<_> = tracks
            .iter()
            .map(|t| {
                (
                    t.title.as_str(),
                    t.credit.as_str(),
                    t.disc,
                    t.position,
                    t.length_ms,
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("Uno", "Kensi & Nach", 1, 1, Some(180000)),
                ("Dos", "Kensi & Nach", 1, 2, Some(200000)),
                ("Tres", "Nach", 2, 1, None)
            ]
        );
        assert_eq!(
            MusicBrainz.parse(Capability::ReleaseTracks, &query, &json!({"releases": []})),
            Ok(None)
        );
    }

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
