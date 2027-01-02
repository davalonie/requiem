//! The album edition of a single (#85): a song YouTube Music files under its own title is tagged
//! with the album that carries it when the iTunes Search API knows exactly one. 0.X asked the same
//! (`services/recording_album.py`); here the question goes through the provider broker, with its
//! pace, its cache and the installation's and the person's switches.
use super::{App, artists, tag};
use crate::providers::{self, Lookup};
use requiem_engine::text::people;
use requiem_providers::{Answer, Capability, Query, ReleaseTrack, StoreReleaseKind};
use std::{collections::BTreeMap, time::Duration};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Three downloads at once share one request every 3.1 s, so a busy store still answers in time.
/// Without an answer the song keeps its own title as the album.
const PATIENCE: Duration = Duration::from_secs(15);

#[derive(Debug, PartialEq)]
pub(super) struct Edition {
    pub(super) album: String,
    pub(super) album_artist: String,
    pub(super) track: u32,
    pub(super) disc: u32,
    pub(super) date: Option<String>,
}

/// Case, accents and spacing apart; punctuation counts.
fn folded(text: &str) -> String {
    let plain: String = text.nfkd().filter(|c| !is_combining_mark(*c)).collect();
    let words = plain.to_lowercase();
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The whole credit in its order, however it is joined: «A, B & C» is «A, B, C».
fn credit(text: &str) -> Vec<String> {
    let joined = folded(text).replace(" & ", ",");
    joined.split(',').map(|n| n.trim().to_owned()).collect()
}

/// Whether an album is only the song itself, or nothing.
pub(super) fn is_single(album: &str, title: &str) -> bool {
    let album = folded(album);
    let name = album.strip_suffix("single").map_or(album.as_str(), |a| {
        a.trim_end()
            .strip_suffix(['-', '–'])
            .map_or(album.as_str(), str::trim_end)
    });
    name.is_empty() || name == folded(tag::DEFAULT_ALBUM) || name == folded(title)
}

/// The only release with this very recording: same title, same credit and a length within two
/// seconds. Another remix, guest or a second album leaves it in doubt, and a doubt changes nothing.
fn only(tracks: Vec<ReleaseTrack>, title: &str, artist: &str, seconds: f64) -> Option<Edition> {
    let (title, artist) = (folded(title), credit(artist));
    let mut found: BTreeMap<u64, Edition> = BTreeMap::new();
    for t in tracks {
        let Some(release) = t.release else { continue };
        let length = t.length_ms.unwrap_or(0) as f64 / 1000.0;
        if release.kind != StoreReleaseKind::Single
            && release.track_count.unwrap_or(0) >= 2
            && folded(&t.title) == title
            && credit(&t.credit) == artist
            && (length - seconds).abs() <= 2.0
        {
            let edition = Edition {
                album: release.title,
                album_artist: release.credit,
                track: t.position,
                disc: t.disc,
                date: t.date,
            };
            found.insert(release.id, edition);
        }
    }
    match found.len() {
        1 => found.into_values().next(),
        _ => None,
    }
}

pub(super) async fn find(
    s: &App,
    account: i64,
    title: &str,
    artist: &str,
    performers: &[String],
    seconds: Option<f64>,
) -> Option<Edition> {
    let seconds = seconds.filter(|d| *d > 0.0)?;
    let query = Query::StoreSong {
        title: title.to_owned(),
        artist: artist.to_owned(),
        storefront: providers::storefront(),
    };
    let mut edition =
        match providers::ask(s, account, Capability::SongReleases, query, PATIENCE).await {
            Lookup::Found(Answer::Tracks(tracks)) => only(tracks, title, artist, seconds)?,
            _ => return None,
        };
    let one = artists::credited_as_one(s).await;
    if !one.contains(&artists::plain(&edition.album_artist)) {
        edition.album_artist = as_the_song(edition.album_artist, artist, performers);
    }
    Some(edition)
}

/// iTunes joins the people of an album with «&» and YouTube Music with commas, and Navidrome takes
/// each text for another artist with another album (#97). When the song credits them all, they are
/// written as the song writes them. They keep the order of the release, the same for its every song.
fn as_the_song(album_artist: String, artist: &str, performers: &[String]) -> String {
    let listed: Vec<String> = match performers {
        [] => artist.split(',').map(|n| n.trim().to_owned()).collect(),
        _ => performers.to_vec(),
    };
    people(&album_artist, &listed).map_or(album_artist, |names| names.join(", "))
}

#[cfg(test)]
mod unit {
    use super::*;
    use requiem_providers::TrackRelease;

    fn row(id: u64, album: &str, count: u32) -> ReleaseTrack {
        ReleaseTrack {
            title: "Qué Más Da".into(),
            credit: "Nikone, Hard GZ & Lupita's Friends".into(),
            disc: 1,
            position: 7,
            length_ms: Some(269_000),
            date: Some("2022-03-24".into()),
            release: Some(TrackRelease {
                id,
                title: album.into(),
                kind: match count {
                    1 => StoreReleaseKind::Single,
                    _ => StoreReleaseKind::Album,
                },
                credit: "Hard GZ & Nikone".into(),
                track_count: Some(count),
            }),
        }
    }

    // The cases of 0.X (`tests/test_track_details.py`).
    #[test]
    fn an_edition_needs_the_same_recording_and_only_one_release() {
        let find = |rows: Vec<ReleaseTrack>| {
            only(
                rows,
                "Qué Más Da",
                "Nikone, Hard GZ, Lupita's Friends",
                269.03,
            )
        };
        let album = row(1, "Mar y Tierra", 12);
        let found = find(vec![row(9, "Qué Más Da", 1), album.clone()]).unwrap();
        assert_eq!((found.album.as_str(), found.track), ("Mar y Tierra", 7));
        assert_eq!(found.album_artist, "Hard GZ & Nikone");
        assert_eq!(found.date.as_deref(), Some("2022-03-24"));
        assert_eq!(find(vec![album.clone(), row(2, "Otra edición", 14)]), None);
        for change in [
            |t: &mut ReleaseTrack| t.title = "Qué Más Da (directo)".into(),
            |t: &mut ReleaseTrack| t.credit = "Nikone".into(),
            |t: &mut ReleaseTrack| t.length_ms = Some(275_000),
            |t: &mut ReleaseTrack| t.release = None,
        ] {
            let mut other = album.clone();
            change(&mut other);
            assert_eq!(find(vec![other]), None);
        }
    }

    /// #97: every song of a joint album gets the same album artist, with or without guests.
    #[test]
    fn the_album_artist_is_written_as_the_song_writes_it() {
        let written = |release: &str, artist: &str, performers: &[&str]| {
            let performers: Vec<String> = performers.iter().map(|n| n.to_string()).collect();
            as_the_song(release.to_owned(), artist, &performers)
        };
        let joint = "Mar Azul & El Viento";
        let guests = ["Mar Azul", "El Viento", "Faro"];
        for (artist, performers) in [
            ("Mar Azul, El Viento", &guests[..2]),
            ("Mar Azul, El Viento", &[]),
            ("Mar Azul, El Viento, Faro", &guests[..]),
            ("El Viento, Mar Azul", &["El Viento", "Mar Azul"]),
        ] {
            assert_eq!(written(joint, artist, performers), "Mar Azul, El Viento");
        }
        // Other people, or a duo the song credits by its name.
        assert_eq!(written(joint, "Mar Azul", &[]), joint);
        assert_eq!(
            written("Sol & Sal", "Sol & Sal, Faro", &["Sol & Sal", "Faro"]),
            "Sol & Sal"
        );
        assert_eq!(
            written("Tyler, The Creator", "Tyler, The Creator", &[]),
            "Tyler, The Creator"
        );
        assert_eq!(
            written("Varios artistas", "Mar Azul", &[]),
            "Varios artistas"
        );
    }

    #[test]
    fn a_single_is_filed_under_its_own_title_or_nothing() {
        for album in [
            "",
            "Singles",
            "Que mas da",
            "Qué Más Da - Single",
            "QUÉ MÁS DA – single",
        ] {
            assert!(is_single(album, "Qué Más Da"), "{album}");
        }
        for album in ["Mar y Tierra", "Qué Más Da (Remixes)", "Every single"] {
            assert!(!is_single(album, "Qué Más Da"), "{album}");
        }
        assert!(is_single("Single", "Single"));
    }
}
