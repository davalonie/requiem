//! iTunes Search API, for release dates (#89). <https://performance-partners.apple.com/search-api>.
//!
//! No key. Apple asks for about 20 calls per minute and for caching in large sites; the broker keeps one
//! request every 3.1 s for the whole installation and caches answers for every account. `lookup` returns at
//! most 200 collections with no offset and in no date order, so the limit is always sent and a full page is
//! reported as truncated.
//!
//! The day of a collection is one day early in about one of ten (measured on 22-12-2026: 6 of 57, all released on
//! a Tuesday or a Friday); its songs carry the right one, so the calendar also reads the profile's latest songs.
//!
//! Only metadata is read: names, dates, kinds, track counts, lengths and copyright lines. Artwork, previews and store
//! links are Apple's "Promo Content", whose terms (store badge, attribution, streaming only) are a separate
//! question: nothing here reads them.

use serde_json::Value;

use super::{Adapter, Malformed, text};
use crate::contract::{
    Answer, Capability, ProviderId, Query, ReleaseTrack, StoreArtist, StoreRelease,
    StoreReleaseKind, TrackRelease,
};
use crate::http::encode;

/// Most collections `lookup` returns; the documented maximum of `limit`.
pub const LOOKUP_LIMIT: usize = 200;
const ARTIST_CANDIDATES: usize = 25;
const SONG_CANDIDATES: usize = 25;

pub struct ItunesSearch;

impl Adapter for ItunesSearch {
    fn id(&self) -> ProviderId {
        ProviderId::ItunesSearch
    }

    fn path(&self, capability: Capability, query: &Query) -> Option<String> {
        match (capability, query) {
            (Capability::StoreArtists, Query::StoreArtistName { name, storefront })
                if !name.trim().is_empty() =>
            {
                Some(format!(
                    "/search?term={}&entity=musicArtist&attribute=artistTerm&country={}&limit={ARTIST_CANDIDATES}",
                    encode(name.trim()),
                    storefront.as_str()
                ))
            }
            (Capability::ReleaseCalendar, Query::StoreArtist { id, storefront }) => Some(format!(
                "/lookup?id={id}&entity=album&limit={LOOKUP_LIMIT}&country={}",
                storefront.as_str()
            )),
            // Recent songs first: the tracks and days of the latest releases, and the ones a full page left out.
            (Capability::ReleaseCalendar, Query::StoreSongs { id, storefront }) => Some(format!(
                "/lookup?id={id}&entity=song&sort=recent&limit={LOOKUP_LIMIT}&country={}",
                storefront.as_str()
            )),
            (Capability::ReleaseTracks, Query::StoreCollection { id, storefront }) => {
                Some(format!(
                    "/lookup?id={id}&entity=song&limit={LOOKUP_LIMIT}&country={}",
                    storefront.as_str()
                ))
            }
            (
                Capability::SongReleases,
                Query::StoreSong {
                    title,
                    artist,
                    storefront,
                },
            ) if !title.trim().is_empty() && !artist.trim().is_empty() => Some(format!(
                "/search?term={}&entity=song&country={}&limit={SONG_CANDIDATES}",
                encode(&format!("{} {}", title.trim(), artist.trim())),
                storefront.as_str()
            )),
            _ => None,
        }
    }

    fn parse(
        &self,
        capability: Capability,
        query: &Query,
        body: &Value,
    ) -> Result<Option<Answer>, Malformed> {
        let results = body["results"].as_array().ok_or(Malformed)?;
        match (capability, query) {
            (Capability::StoreArtists, _) => {
                let artists: Vec<StoreArtist> = results
                    .iter()
                    .filter(|r| r["wrapperType"] == "artist")
                    .filter_map(|r| {
                        Some(StoreArtist {
                            id: r["artistId"].as_u64()?,
                            name: text(&r["artistName"])?,
                            genre: text(&r["primaryGenreName"]),
                        })
                    })
                    .collect();
                Ok((!artists.is_empty()).then_some(Answer::StoreArtists(artists)))
            }
            (Capability::ReleaseCalendar, Query::StoreArtist { .. }) => {
                let collections: Vec<&Value> = results
                    .iter()
                    .filter(|r| r["wrapperType"] == "collection")
                    .collect();
                let truncated = collections.len() >= LOOKUP_LIMIT;
                let items: Vec<StoreRelease> =
                    collections.into_iter().filter_map(release).collect();
                Ok((!items.is_empty()).then_some(Answer::StoreReleases { items, truncated }))
            }
            (Capability::ReleaseCalendar, Query::StoreSongs { .. })
            | (Capability::ReleaseTracks, Query::StoreCollection { .. })
            | (Capability::SongReleases, Query::StoreSong { .. }) => {
                let mut tracks: Vec<ReleaseTrack> = results
                    .iter()
                    .filter(|r| r["wrapperType"] == "track" && r["kind"] == "song")
                    .filter_map(track)
                    .collect();
                if capability == Capability::ReleaseTracks {
                    tracks.sort_by_key(|t| (t.disc, t.position));
                }
                Ok((!tracks.is_empty()).then_some(Answer::Tracks(tracks)))
            }
            _ => Err(Malformed),
        }
    }
}

/// `MADRIZ - Single` → (`MADRIZ`, single).
fn named(name: String) -> (String, StoreReleaseKind) {
    match name.rsplit_once(" - ") {
        Some((t, "Single")) => (t.trim().to_owned(), StoreReleaseKind::Single),
        Some((t, "EP")) => (t.trim().to_owned(), StoreReleaseKind::Ep),
        _ => (name, StoreReleaseKind::Album),
    }
}

fn track(t: &Value) -> Option<ReleaseTrack> {
    let small = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok());
    let credit = text(&t["artistName"])?;
    let (title, kind) = named(text(&t["collectionName"])?);
    Some(ReleaseTrack {
        title: text(&t["trackName"])?,
        disc: small(&t["discNumber"]).unwrap_or(1),
        position: small(&t["trackNumber"]).unwrap_or(1),
        length_ms: t["trackTimeMillis"].as_u64(),
        date: t["releaseDate"].as_str().and_then(day),
        release: Some(TrackRelease {
            id: t["collectionId"].as_u64()?,
            title,
            kind,
            // Only written when it is not the song's own artist: a compilation, a partner's album.
            credit: text(&t["collectionArtistName"]).unwrap_or_else(|| credit.clone()),
            track_count: small(&t["trackCount"]),
        }),
        credit,
    })
}

fn release(c: &Value) -> Option<StoreRelease> {
    let (title, kind) = named(text(&c["collectionName"])?);
    Some(StoreRelease {
        id: c["collectionId"].as_u64()?,
        title,
        kind,
        date: day(c["releaseDate"].as_str()?)?,
        track_count: c["trackCount"].as_u64().and_then(|n| u32::try_from(n).ok()),
        credit: text(&c["artistName"])?,
        credit_id: c["artistId"].as_u64(),
        copyright_year: c["copyright"].as_str().and_then(copyright_year),
        copyright_holder: c["copyright"].as_str().and_then(copyright_holder),
    })
}

/// `2026-12-11T08:00:00Z` → `2026-12-11`. Apple stamps a release at midnight in Cupertino (07:00 or 08:00
/// UTC) or at 00:00 UTC, so the date part is the day of release in every case measured.
fn day(stamp: &str) -> Option<String> {
    let date = stamp.get(..10)?;
    let b = date.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    let ok = digits(0..4) && b[4] == b'-' && digits(5..7) && b[7] == b'-' && digits(8..10);
    let (month, dom) = (&date[5..7], &date[8..10]);
    (ok && ("01"..="12").contains(&month) && ("01"..="31").contains(&dom)).then(|| date.to_owned())
}

/// `Distribuido por Warner, ℗ 2023 Taste The Floor Records` → `Taste The Floor Records`: the ℗ part when there is
/// one, without its year.
fn copyright_holder(text: &str) -> Option<String> {
    let line = ["℗", "(P)", "©"]
        .iter()
        .find_map(|mark| text.rfind(mark).map(|at| &text[at + mark.len()..]))
        .unwrap_or(text)
        .trim();
    let year = line.len() >= 4 && line.as_bytes()[..4].iter().all(u8::is_ascii_digit);
    let holder = if year { line[4..].trim() } else { line };
    (!holder.is_empty()).then(|| holder.to_owned())
}

fn copyright_year(text: &str) -> Option<u16> {
    let start = text.find(['℗', '©']).or_else(|| text.find("(P)"))?;
    let rest = text[start..].trim_start_matches(['℗', '©', '(', 'P', ')', ' ']);
    let year: String = rest.chars().take(4).collect();
    (year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()))
        .then(|| year.parse().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::Storefront;
    use serde_json::json;

    fn es() -> Storefront {
        Storefront::parse("ES").unwrap()
    }

    #[test]
    fn paths_send_the_name_the_storefront_and_the_largest_page() {
        let name = Query::StoreArtistName {
            name: " Natos y Waor ".into(),
            storefront: es(),
        };
        assert_eq!(
            ItunesSearch.path(Capability::StoreArtists, &name).unwrap(),
            "/search?term=Natos%20y%20Waor&entity=musicArtist&attribute=artistTerm&country=es&limit=25"
        );
        let artist = Query::StoreArtist {
            id: 1029880803,
            storefront: es(),
        };
        assert_eq!(
            ItunesSearch
                .path(Capability::ReleaseCalendar, &artist)
                .unwrap(),
            "/lookup?id=1029880803&entity=album&limit=200&country=es"
        );
        assert_eq!(ItunesSearch.path(Capability::ArtistIdentity, &name), None);
        let blank = Query::StoreArtistName {
            name: "  ".into(),
            storefront: es(),
        };
        assert_eq!(ItunesSearch.path(Capability::StoreArtists, &blank), None);
    }

    #[test]
    fn the_releases_of_a_song_are_searched_by_title_and_artist() {
        let song = |title: &str, artist: &str| Query::StoreSong {
            title: title.into(),
            artist: artist.into(),
            storefront: es(),
        };
        let path = |query: &Query| ItunesSearch.path(Capability::SongReleases, query);
        let asked = path(&song("Amor & Odio", "Natos y Waor")).unwrap();
        assert!(
            asked.starts_with("/search?term=") && asked.contains("%26"),
            "{asked}"
        );
        assert!(
            asked.contains("&entity=song&") && asked.contains("&country=es"),
            "{asked}"
        );
        assert_eq!(path(&song(" ", "Nach")), None);
    }

    #[test]
    fn collections_keep_metadata_and_drop_media() {
        let body = json!({"resultCount": 3, "results": [
            {"wrapperType": "artist", "artistId": 1029880803, "artistName": "Recycled J"},
            {"wrapperType": "collection", "collectionId": 1, "collectionName": "MADRIZ - Single",
             "artistName": "Recycled J", "artistId": 1029880803, "releaseDate": "2026-01-15T08:00:00Z",
             "trackCount": 1, "copyright": "℗ 2026 Sony Music", "artworkUrl100": "https://is1.example/a.jpg",
             "collectionViewUrl": "https://music.apple.com/x", "previewUrl": "https://audio.example/p.m4a"},
            {"wrapperType": "collection", "collectionId": 2, "collectionName": "Hijos de la Ruina, Vol. 4",
             "artistName": "Recycled J & Natos y Waor", "releaseDate": "2026-01-16T00:00:00Z",
             "copyright": "(P) 2026 Hijos"},
            {"wrapperType": "collection", "collectionId": 3, "collectionName": "Sin fecha"}
        ]});
        let query = Query::StoreArtist {
            id: 1029880803,
            storefront: es(),
        };
        let Some(Answer::StoreReleases { items, truncated }) = ItunesSearch
            .parse(Capability::ReleaseCalendar, &query, &body)
            .unwrap()
        else {
            panic!("releases expected")
        };
        assert!(!truncated);
        assert_eq!(
            items.len(),
            2,
            "a collection without a date is not a release"
        );
        assert_eq!(items[0].title, "MADRIZ");
        assert_eq!(items[0].kind, StoreReleaseKind::Single);
        assert_eq!(items[0].date, "2026-01-15");
        assert_eq!(items[0].copyright_year, Some(2026));
        assert_eq!(items[0].copyright_holder.as_deref(), Some("Sony Music"));
        assert_eq!(items[1].credit, "Recycled J & Natos y Waor");
        assert_eq!(items[1].credit_id, None);
        assert_eq!(items[1].copyright_year, Some(2026));
        let text = serde_json::to_string(&items).unwrap();
        for media in [
            "artwork",
            "preview",
            "is1.example",
            "music.apple.com",
            "audio.example",
        ] {
            assert!(!text.contains(media), "{media} must not be kept");
        }
    }

    #[test]
    fn a_full_page_is_truncated_and_an_empty_one_is_nothing_found() {
        let page: Vec<Value> = (0..LOOKUP_LIMIT as u64)
            .map(|i| json!({"wrapperType": "collection", "collectionId": i, "collectionName": format!("R{i}"),
                            "artistName": "A", "releaseDate": "2020-01-01T08:00:00Z"}))
            .collect();
        let query = Query::StoreArtist {
            id: 1,
            storefront: es(),
        };
        let parse = |body| ItunesSearch.parse(Capability::ReleaseCalendar, &query, &body);
        assert!(matches!(
            parse(json!({"results": page})),
            Ok(Some(Answer::StoreReleases {
                truncated: true,
                ..
            }))
        ));
        assert_eq!(parse(json!({"resultCount": 0, "results": []})), Ok(None));
        assert_eq!(
            parse(json!({"errorMessage": "Invalid value"})),
            Err(Malformed)
        );
    }

    #[test]
    fn songs_carry_their_release_and_drop_media() {
        // Shapes read from the service on 22-12-2026.
        let body = json!({"results": [
            {"wrapperType": "artist", "artistId": 1029880803, "artistName": "Recycled J"},
            {"wrapperType": "track", "kind": "song", "collectionId": 1, "collectionName": "Música para Limpiar",
             "collectionArtistName": "Varios Artistas", "artistName": "Recycled J & Delaossa", "trackName": "Raíces",
             "discNumber": 1, "trackNumber": 22, "trackCount": 29, "trackTimeMillis": 228125,
             "releaseDate": "2020-10-29T12:00:00Z", "previewUrl": "https://audio.example/p.m4a"},
            {"wrapperType": "track", "kind": "song", "collectionId": 2, "collectionName": "MI VIDA - Single",
             "artistName": "Natos y Waor, Recycled J, Morad & Hijos de la Ruina", "trackName": "MI VIDA",
             "discNumber": 1, "trackNumber": 1, "trackCount": 1, "trackTimeMillis": 228000,
             "releaseDate": "2026-11-13T12:00:00Z", "artworkUrl100": "https://is1.example/a.jpg"},
            {"wrapperType": "track", "kind": "music-video", "trackName": "Vídeo"}
        ]});
        let query = Query::StoreSongs {
            id: 1029880803,
            storefront: es(),
        };
        assert_eq!(
            ItunesSearch
                .path(Capability::ReleaseCalendar, &query)
                .unwrap(),
            "/lookup?id=1029880803&entity=song&sort=recent&limit=200&country=es"
        );
        let Ok(Some(Answer::Tracks(songs))) =
            ItunesSearch.parse(Capability::ReleaseCalendar, &query, &body)
        else {
            panic!("songs expected")
        };
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].release.as_ref().unwrap().credit, "Varios Artistas");
        let mine = songs[1].release.as_ref().unwrap();
        assert_eq!(
            (mine.title.as_str(), mine.kind),
            ("MI VIDA", StoreReleaseKind::Single)
        );
        assert_eq!(
            mine.credit,
            "Natos y Waor, Recycled J, Morad & Hijos de la Ruina"
        );
        assert_eq!(songs[1].date.as_deref(), Some("2026-11-13"));
        let text = serde_json::to_string(&songs).unwrap();
        assert!(!text.contains("example"), "no media address is kept");
    }

    #[test]
    fn a_collection_lists_its_songs_in_order() {
        let song = |disc: u32, n: u32| {
            json!({"wrapperType": "track", "kind": "song", "collectionId": 9,
            "collectionName": "Disco", "artistName": "A", "trackName": format!("{disc}.{n}"),
            "discNumber": disc, "trackNumber": n})
        };
        let body =
            json!({"results": [{"wrapperType": "collection"}, song(2, 1), song(1, 2), song(1, 1)]});
        let query = Query::StoreCollection {
            id: 9,
            storefront: es(),
        };
        assert_eq!(
            ItunesSearch
                .path(Capability::ReleaseTracks, &query)
                .unwrap(),
            "/lookup?id=9&entity=song&limit=200&country=es"
        );
        let Ok(Some(Answer::Tracks(songs))) =
            ItunesSearch.parse(Capability::ReleaseTracks, &query, &body)
        else {
            panic!("songs expected")
        };
        let order: Vec<_> = songs.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(order, ["1.1", "1.2", "2.1"]);
    }

    #[test]
    fn homonym_profiles_are_all_returned_for_the_caller_to_confirm() {
        let body = json!({"results": [
            {"wrapperType": "artist", "artistId": 1029880803, "artistName": "Recycled J", "primaryGenreName": "Hip-Hop/Rap"},
            {"wrapperType": "artist", "artistId": 1126360173, "artistName": "RecycledJ"},
            {"wrapperType": "artist", "artistName": "Sin id"}
        ]});
        let query = Query::StoreArtistName {
            name: "Recycled J".into(),
            storefront: es(),
        };
        let Some(Answer::StoreArtists(found)) = ItunesSearch
            .parse(Capability::StoreArtists, &query, &body)
            .unwrap()
        else {
            panic!("artists expected")
        };
        assert_eq!(
            found.iter().map(|a| a.id).collect::<Vec<_>>(),
            [1029880803, 1126360173]
        );
        assert_eq!(found[0].genre.as_deref(), Some("Hip-Hop/Rap"));
    }

    #[test]
    fn dates_and_copyright_years_are_validated() {
        assert_eq!(day("2026-12-11T08:00:00Z").as_deref(), Some("2026-12-11"));
        assert_eq!(day("2026-13-01T08:00:00Z"), None);
        assert_eq!(day("2026"), None);
        assert_eq!(day("2026-1-01T00"), None);
        assert_eq!(copyright_year("℗ 1991 Geffen Records"), Some(1991));
        assert_eq!(copyright_year("© 2011 UMG"), Some(2011));
        assert_eq!(copyright_year("(P) 2026 Hijos de la Ruina"), Some(2026));
        assert_eq!(copyright_year("Hijos de la Ruina"), None);
        let holder = |t| copyright_holder(t);
        assert_eq!(
            holder("Distribuido en exclusiva por Warner Music Spain, S.L., ℗ 2023 Taste The Floor Records").as_deref(),
            Some("Taste The Floor Records")
        );
        assert_eq!(holder("(P) 2025 Nåch").as_deref(), Some("Nåch"));
        assert_eq!(
            holder("Distribuido en exclusiva por Sony").as_deref(),
            Some("Distribuido en exclusiva por Sony")
        );
        assert_eq!(holder("℗ 2026"), None);
        assert_eq!(holder("℗ñ"), Some("ñ".into()));
        assert!(Storefront::parse("es1").is_none() && Storefront::parse("e").is_none());
    }
}
