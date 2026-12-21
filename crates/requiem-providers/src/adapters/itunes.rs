//! iTunes Search API, for release dates (#89). <https://performance-partners.apple.com/search-api>.
//!
//! No key. Apple asks for about 20 calls per minute and for caching in large sites; the broker keeps one
//! request every 3.1 s for the whole installation and caches answers for every account. `lookup` returns at
//! most 200 collections with no offset and in no date order, so the limit is always sent and a full page is
//! reported as truncated.
//!
//! Only metadata is read: names, dates, kinds, track counts and copyright years. Artwork, previews and store
//! links are Apple's "Promo Content", whose terms (store badge, attribution, streaming only) are a separate
//! question: nothing here reads them.

use serde_json::Value;

use super::{Adapter, Malformed, text};
use crate::contract::{
    Answer, Capability, ProviderId, Query, StoreArtist, StoreRelease, StoreReleaseKind,
};
use crate::http::encode;

/// Most collections `lookup` returns; the documented maximum of `limit`.
pub const LOOKUP_LIMIT: usize = 200;
const ARTIST_CANDIDATES: usize = 25;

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
            _ => Err(Malformed),
        }
    }
}

fn release(c: &Value) -> Option<StoreRelease> {
    let name = text(&c["collectionName"])?;
    let (title, kind) = match name.rsplit_once(" - ") {
        Some((t, "Single")) => (t.trim().to_owned(), StoreReleaseKind::Single),
        Some((t, "EP")) => (t.trim().to_owned(), StoreReleaseKind::Ep),
        _ => (name, StoreReleaseKind::Album),
    };
    Some(StoreRelease {
        id: c["collectionId"].as_u64()?,
        title,
        kind,
        date: day(c["releaseDate"].as_str()?)?,
        track_count: c["trackCount"].as_u64().and_then(|n| u32::try_from(n).ok()),
        credit: text(&c["artistName"])?,
        credit_id: c["artistId"].as_u64(),
        copyright_year: c["copyright"].as_str().and_then(copyright_year),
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
        assert!(Storefront::parse("es1").is_none() && Storefront::parse("e").is_none());
    }
}
