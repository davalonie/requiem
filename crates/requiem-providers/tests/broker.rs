//! The provider contract of #86 against a simulated transport: no network.

use std::collections::BTreeSet;

use requiem_providers::adapters::{self, Adapter, Malformed};
use requiem_providers::*;
use serde_json::{Value, json};

const UA: &str = "provider-study/0.1";
const C_TANGANA: &str = "46d3689c-23e6-46f7-8ad6-c12f13ac9dea";
const OMAR_APOLLO: &str = "0b966a38-5ad9-43c1-b86b-c07079523165";
const REC_1: &str = "ef877e62-feaf-45df-ad10-da395e4c330d";
const REC_2: &str = "243cd68f-147a-44af-b4d6-b73663d39970";
const GROUP: &str = "0dc7dbc8-4064-4509-ab57-ca053b8c2aa3";

type Reply = Result<HttpResponse, TransportError>;

/// Answers with a function of the request and keeps every request it was given.
struct Fake<F: FnMut(&HttpRequest) -> Reply> {
    reply: F,
    log: Vec<HttpRequest>,
}

impl<F: FnMut(&HttpRequest) -> Reply> Transport for Fake<F> {
    fn send(&mut self, request: &HttpRequest, _timeout_ms: u64) -> Reply {
        self.log.push(request.clone());
        (self.reply)(request)
    }
}

fn fake<F: FnMut(&HttpRequest) -> Reply>(reply: F) -> Fake<F> {
    Fake {
        reply,
        log: Vec::new(),
    }
}

fn status(code: u16) -> Reply {
    Ok(HttpResponse {
        status: code,
        headers: vec![],
        body: b"{}".to_vec(),
    })
}

fn json_reply(body: Value) -> Reply {
    Ok(HttpResponse {
        status: 200,
        headers: vec![],
        body: body.to_string().into_bytes(),
    })
}

fn with_headers(reply: Reply, headers: &[(&str, &str)]) -> Reply {
    reply.map(|mut r| {
        r.headers = headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        r
    })
}

fn mbid(s: &str) -> Mbid {
    Mbid::parse(s).unwrap()
}

/// The shapes observed on 21-12-2026 (`docs/multiplatform/providers.md`), trimmed.
fn canned(request: &HttpRequest) -> Reply {
    let url = request.url.as_str();
    let body = if url.contains("/ws/2/artist/?query=") {
        json!({"artists": [
            {"id": C_TANGANA, "name": "C. Tangana", "score": 100, "country": "ES", "type": "Person",
             "tags": [{"count": 1, "name": "hip hop"}, {"count": 3, "name": "spanish"}]}
        ]})
    } else if url.contains("/ws/2/artist/") {
        json!({"id": C_TANGANA, "name": "C. Tangana", "country": "ES", "area": {"name": "Spain"},
               "genres": [{"count": 2, "name": "hip hop"}], "tags": [],
               "relations": [{"type": "wikidata", "url": {"resource": "https://www.wikidata.org/wiki/Q24960702"}}]})
    } else if url.contains("/ws/2/recording?") {
        json!({"recording-count": 210, "recordings": [{"title": "Tú me dejaste de querer"}, {"title": ""}]})
    } else if url.contains("/ws/2/release-group?") {
        json!({"release-group-count": 1, "release-groups": [
            {"id": GROUP, "title": "El Madrileño", "primary-type": "Album", "secondary-types": [], "first-release-date": "2021-02-26"}]})
    } else if url.contains("/1/lb-radio/tags?") {
        json!([{"percent": 95.9, "recording_mbid": REC_1, "source": "artist", "tag_count": 8},
               {"percent": 60, "recording_mbid": "not-an-mbid"},
               {"recording_mbid": REC_2, "source": "recording", "tag_count": 1}])
    } else if url.contains("/1/lb-radio/") {
        json!({OMAR_APOLLO: [
            {"recording_mbid": REC_1, "similar_artist_mbid": OMAR_APOLLO, "similar_artist_name": "Omar Apollo", "total_listen_count": 2500},
            {"recording_mbid": "not-an-mbid", "similar_artist_mbid": OMAR_APOLLO, "similar_artist_name": "Omar Apollo", "total_listen_count": 1}]})
    } else if url.contains("/1/metadata/recording/") {
        json!({REC_1: {
            "recording": {"name": "Tyrant (Remix)", "length": 204289, "first_release_date": "2017-07-06"},
            "artist": {"name": "Kali Uchis feat. Daniel Caesar", "artists": [
                {"artist_mbid": OMAR_APOLLO, "name": "Kali Uchis", "area": "United States",
                 "rels": {"wikidata": "https://www.wikidata.org/wiki/Q19004484"}}]},
            "release": {"name": "Tyrant (remix)", "release_group_mbid": GROUP, "caa_id": 35995022905u64},
            "tag": {"artist": [{"tag": "r&b", "count": 2}, {"tag": "pop", "count": 5}]}}})
    } else if url.contains("/similar-artists/") {
        json!([{"artist_mbid": C_TANGANA, "name": "C. Tangana", "score": 999},
               {"artist_mbid": OMAR_APOLLO, "name": "ROSALÍA", "comment": "Spanish singer", "score": 350}])
    } else if url.contains("coverartarchive.org/release-group/") {
        json!({"images": [{"front": false, "image": "https://x/back.jpg"},
                          {"front": true, "image": "https://x/front.jpg", "thumbnails": {"500": "https://x/front-500.jpg"}}]})
    } else if url.contains("wbgetclaims") {
        json!({"claims": {"P18": [{"mainsnak": {"datavalue": {"value": "Goyas 2025 - C Tangana (cropped).jpg"}}}]}})
    } else if url.contains("commons.wikimedia.org") {
        json!({"query": {"pages": {"1": {"imageinfo": [{
            "thumburl": "https://upload.wikimedia.org/thumb/500px.jpg", "descriptionurl": "https://commons.wikimedia.org/wiki/File:x.jpg",
            "extmetadata": {"LicenseShortName": {"value": "CC BY-SA 4.0"}, "LicenseUrl": {"value": "https://creativecommons.org/licenses/by-sa/4.0"},
                            "Artist": {"value": "<a href=\"//commons.wikimedia.org/wiki/User:X\">Pedro J</a>"},
                            "AttributionRequired": {"value": "true"}}}]}}}})
    } else {
        return status(404);
    };
    json_reply(body)
}

fn broker() -> Broker {
    Broker::new(Settings::new(UA))
}

fn identity() -> Query {
    Query::ArtistName("C. Tangana".into())
}

#[test]
fn every_capability_parses_the_documented_shapes() {
    let mut b = broker();
    let mut t = fake(canned);
    let user = UserChoice::default();
    let mut now = 0;
    let mut ask = |b: &mut Broker, c, q: Query| {
        now += 2_000; // past every quota
        b.resolve(c, &q, &user, now, &mut t)
            .answer()
            .cloned()
            .unwrap_or_else(|| panic!("{c:?} found nothing"))
    };
    let Answer::Artists(found) = ask(&mut b, Capability::ArtistIdentity, identity()) else {
        panic!()
    };
    assert_eq!(
        (found[0].mbid.as_str(), found[0].tags.as_slice()),
        (
            C_TANGANA,
            ["spanish".to_string(), "hip hop".into()].as_slice()
        )
    );
    let Answer::ArtistDetails(details) = ask(
        &mut b,
        Capability::ArtistDetails,
        Query::Artist(mbid(C_TANGANA)),
    ) else {
        panic!()
    };
    assert_eq!(details.wikidata.unwrap().as_str(), "Q24960702");
    let Answer::RecordingTitles { titles, total } = ask(
        &mut b,
        Capability::ArtistRecordings,
        Query::Artist(mbid(C_TANGANA)),
    ) else {
        panic!()
    };
    assert_eq!((titles.len(), total), (1, 210));
    let Answer::ReleaseGroups { items, .. } = ask(
        &mut b,
        Capability::ReleaseCalendar,
        Query::Artist(mbid(C_TANGANA)),
    ) else {
        panic!()
    };
    assert_eq!(items[0].first_release_date.as_deref(), Some("2021-02-26"));
    let radio = Query::Radio {
        artist: mbid(C_TANGANA),
        mode: RadioMode::Medium,
    };
    let Answer::Radio(radio) = ask(&mut b, Capability::RadioRecordings, radio) else {
        panic!()
    };
    assert_eq!(radio.len(), 1, "an invalid identifier is dropped");
    let genre = Query::Genre(Genre::parse("hip hop").unwrap());
    let Answer::GenreRecordings(popular) = ask(&mut b, Capability::GenreRecordings, genre) else {
        panic!()
    };
    let popular: Vec<_> = popular
        .iter()
        .map(|r| (r.recording.as_str(), r.popularity))
        .collect();
    assert_eq!(popular, [(REC_1, 95.9), (REC_2, 0.0)]);
    let Answer::Recordings(recs) = ask(
        &mut b,
        Capability::RecordingDetails,
        Query::Recordings(vec![mbid(REC_1), mbid(REC_2)]),
    ) else {
        panic!()
    };
    assert_eq!(recs.len(), 1, "an unknown recording is simply absent");
    assert!(recs[0].has_cover);
    assert_eq!(recs[0].artist_tags, ["pop", "r&b"]);
    assert_eq!(
        recs[0].artists[0].wikidata.as_ref().unwrap().as_str(),
        "Q19004484"
    );
    let Answer::Similar(similar) = ask(
        &mut b,
        Capability::SimilarArtists,
        Query::Artist(mbid(C_TANGANA)),
    ) else {
        panic!()
    };
    assert_eq!(similar.len(), 1, "the seed is not similar to itself");
    let Answer::Cover { front } = ask(
        &mut b,
        Capability::CoverArt,
        Query::ReleaseGroup(mbid(GROUP)),
    ) else {
        panic!()
    };
    assert_eq!(front, "https://x/front-500.jpg");
    let qid = WikidataId::parse("Q24960702").unwrap();
    let Answer::ImageFile(file) = ask(&mut b, Capability::ArtistImage, Query::WikidataImage(qid))
    else {
        panic!()
    };
    let Answer::Image(image) = ask(&mut b, Capability::ArtistImage, Query::CommonsFile(file))
    else {
        panic!()
    };
    assert!(image.reusable && image.attribution_required);
    assert_eq!(image.author.as_deref(), Some("Pedro J"));
}

#[test]
fn nothing_personal_leaves_the_server() {
    // What the server knows about the person: none of it may appear in a request.
    let secrets = [
        "ana.sentinel",
        "ana@example.invalid",
        "sess-7f3a9",
        "Escucha Secreta",
        "Lista Privada",
        "10.0.0.7",
    ];
    let library_artist = "Natos y Waor";
    let mut b = broker();
    let mut t = fake(canned);
    let user = UserChoice::default();
    let queries = [
        (
            Capability::ArtistIdentity,
            Query::ArtistName(library_artist.into()),
        ),
        (Capability::ArtistDetails, Query::Artist(mbid(C_TANGANA))),
        (Capability::ArtistRecordings, Query::Artist(mbid(C_TANGANA))),
        (
            Capability::RadioRecordings,
            Query::Radio {
                artist: mbid(C_TANGANA),
                mode: RadioMode::Medium,
            },
        ),
        (
            Capability::GenreRecordings,
            Query::Genre(Genre::parse("r&b").unwrap()),
        ),
        (Capability::SimilarArtists, Query::Artist(mbid(C_TANGANA))),
        (
            Capability::RecordingDetails,
            Query::Recordings(vec![mbid(REC_1)]),
        ),
        (Capability::ReleaseCalendar, Query::Artist(mbid(C_TANGANA))),
        (Capability::CoverArt, Query::ReleaseGroup(mbid(GROUP))),
        (
            Capability::ArtistImage,
            Query::WikidataImage(WikidataId::parse("Q1").unwrap()),
        ),
        (Capability::ArtistImage, Query::CommonsFile("x.jpg".into())),
    ];
    for (i, (capability, query)) in queries.iter().enumerate() {
        b.resolve(*capability, query, &user, (i as u64 + 1) * 2_000, &mut t);
    }
    assert_eq!(t.log.len(), queries.len());
    for request in &t.log {
        let host = request
            .url
            .strip_prefix("https://")
            .and_then(|u| u.split('/').next())
            .unwrap();
        assert_eq!(host, request.provider.host(), "{}", request.url);
        let names: BTreeSet<&str> = request.headers.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            names,
            BTreeSet::from(["Accept", "User-Agent"]),
            "no cookie, authorization or forwarded address"
        );
        assert!(request.headers.contains(&("User-Agent".into(), UA.into())));
        let text = format!("{request:?}");
        for secret in secrets {
            assert!(!text.contains(secret), "{secret} leaked in {}", request.url);
        }
    }
    assert!(
        t.log[0].url.contains("Natos%20y%20Waor"),
        "identity sends the artist name, and only that"
    );
}

#[test]
fn an_answer_is_cached_and_shared_by_every_account() {
    let mut b = broker();
    let mut t = fake(canned);
    let first = b.resolve(
        Capability::ArtistIdentity,
        &identity(),
        &UserChoice::default(),
        0,
        &mut t,
    );
    assert!(!first.from_cache && first.answer().is_some());
    let other_account = UserChoice {
        disabled: BTreeSet::from([ProviderId::Wikidata]),
        ..UserChoice::default()
    };
    let again = b.resolve(
        Capability::ArtistIdentity,
        &identity(),
        &other_account,
        10,
        &mut t,
    );
    assert!(again.from_cache);
    assert_eq!(again.answer(), first.answer());
    assert_eq!(t.log.len(), 1);
}

#[test]
fn nothing_found_is_not_an_error_and_is_remembered_for_less_time() {
    let mut b = broker();
    let mut t = fake(|_| json_reply(json!({"artists": []})));
    let user = UserChoice::default();
    let r = b.resolve(Capability::ArtistIdentity, &identity(), &user, 0, &mut t);
    assert_eq!(r.resolution, Resolution::Empty);
    let week = 7 * 24 * 3_600_000;
    assert!(
        b.resolve(
            Capability::ArtistIdentity,
            &identity(),
            &user,
            week - 1,
            &mut t
        )
        .from_cache
    );
    assert!(
        !b.resolve(
            Capability::ArtistIdentity,
            &identity(),
            &user,
            week + 1,
            &mut t
        )
        .from_cache
    );
    assert_eq!(t.log.len(), 2);
    // A 404 for an identifier means the same.
    let mut t = fake(|_| status(404));
    let r = b.resolve(
        Capability::CoverArt,
        &Query::ReleaseGroup(mbid(GROUP)),
        &user,
        0,
        &mut t,
    );
    assert_eq!(r.resolution, Resolution::Empty);
}

#[test]
fn a_timeout_or_an_unexpected_answer_is_not_cached() {
    let user = UserChoice::default();
    for (reply, label) in [
        (Err(TransportError::TimedOut), "timedOut"),
        (status(418), "failed"),
    ] {
        let mut b = broker();
        let mut t = fake(move |_| reply.clone());
        let r = b.resolve(Capability::ArtistIdentity, &identity(), &user, 0, &mut t);
        assert_eq!(
            r.resolution,
            Resolution::Unavailable(Unavailable::Failed),
            "{label}"
        );
        assert_eq!(r.attempts[0].outcome.as_ref().unwrap().label(), label);
        b.resolve(
            Capability::ArtistIdentity,
            &identity(),
            &user,
            5_000,
            &mut t,
        );
        assert_eq!(t.log.len(), 2, "{label}: asked again");
    }
}

const HOUR: u64 = 3_600_000;

/// A provider that refuses this server is left alone for an hour, then two, up to a day.
#[test]
fn a_refusal_is_not_asked_again_soon() {
    let mut b = broker();
    let mut t = fake(|_| status(403));
    let mut ask = |b: &mut Broker, now| {
        let user = UserChoice::default();
        let r = b.resolve(Capability::ArtistIdentity, &identity(), &user, now, &mut t);
        assert_eq!(r.resolution, Resolution::Unavailable(Unavailable::Denied));
        t.log.len()
    };
    assert_eq!(ask(&mut b, 0), 1);
    assert_eq!(ask(&mut b, 5_000), 1);
    assert_eq!(ask(&mut b, HOUR - 1), 1);
    assert_eq!(ask(&mut b, HOUR), 2);
    assert_eq!(ask(&mut b, 3 * HOUR - 1), 2, "twice as long");
    assert_eq!(ask(&mut b, 3 * HOUR), 3);
    // Somebody asks by hand.
    b.retry_denied();
    assert_eq!(ask(&mut b, 3 * HOUR + 5_000), 4);
    assert_eq!(ask(&mut b, 3 * HOUR + 10_000), 4);
}

/// iTunes says 403 to whoever asks too often: it is a pause and not a refusal.
#[test]
fn a_store_that_is_asked_too_often_gets_a_minute() {
    let mut b = broker();
    let mut t = fake(|_| status(403));
    let query = Query::StoreArtist {
        id: 1,
        storefront: Storefront::parse("ES").unwrap(),
    };
    let user = UserChoice::default();
    let r = b.resolve(Capability::ReleaseCalendar, &query, &user, 5_000, &mut t);
    let retry_at_ms = 65_000;
    let busy = Resolution::Unavailable(Unavailable::Busy { retry_at_ms });
    assert_eq!(r.resolution, busy, "{:?}", r.attempts);
}

/// An answer ends the refusal; one about a single item (451) says nothing of the rest.
#[test]
fn a_refusal_ends_with_an_answer() {
    let user = UserChoice::default();
    let mut b = broker();
    let mut replies = vec![canned, |_: &HttpRequest| status(451), |_: &HttpRequest| {
        status(401)
    }];
    let mut t = fake(move |r| (replies.pop().unwrap())(r));
    let mut ask = |b: &mut Broker, now| {
        b.resolve(Capability::ArtistIdentity, &identity(), &user, now, &mut t)
            .resolution
    };
    let denied = Resolution::Unavailable(Unavailable::Denied);
    assert_eq!(ask(&mut b, 0), denied);
    b.retry_denied();
    assert_eq!(ask(&mut b, 5_000), denied, "this item");
    let found = ask(&mut b, 10_000);
    assert!(matches!(found, Resolution::Found { .. }), "{found:?}");
}

#[test]
fn a_malformed_success_is_reported_as_such() {
    let mut b = broker();
    let mut t = fake(|_| {
        Ok(HttpResponse {
            status: 200,
            headers: vec![],
            body: b"<html>maintenance</html>".to_vec(),
        })
    });
    let r = b.resolve(
        Capability::ArtistIdentity,
        &identity(),
        &UserChoice::default(),
        0,
        &mut t,
    );
    assert_eq!(r.attempts[0].outcome, Some(Outcome::Malformed));
    assert_eq!(r.resolution, Resolution::Unavailable(Unavailable::Failed));
}

#[test]
fn busy_honours_retry_after_without_sending_more() {
    let mut b = broker();
    let mut replies = vec![canned, |_: &HttpRequest| {
        with_headers(status(503), &[("Retry-After", "2")])
    }];
    let mut t = fake(move |r| (replies.pop().unwrap())(r));
    let user = UserChoice::default();
    let r = b.resolve(
        Capability::ArtistIdentity,
        &identity(),
        &user,
        1_000,
        &mut t,
    );
    assert_eq!(
        r.resolution,
        Resolution::Unavailable(Unavailable::Busy { retry_at_ms: 3_000 })
    );
    let early = b.resolve(
        Capability::ArtistIdentity,
        &identity(),
        &user,
        2_999,
        &mut t,
    );
    assert_eq!(
        early.resolution,
        Resolution::Unavailable(Unavailable::Busy { retry_at_ms: 3_000 })
    );
    assert_eq!(
        early.attempts,
        vec![Attempt {
            provider: ProviderId::MusicBrainz,
            outcome: None
        }]
    );
    assert_eq!(t.log.len(), 1);
    assert!(
        b.resolve(
            Capability::ArtistIdentity,
            &identity(),
            &user,
            3_000,
            &mut t
        )
        .answer()
        .is_some()
    );
}

#[test]
fn the_quota_is_shared_by_every_account() {
    let mut b = broker();
    let mut t = fake(canned);
    let ana = UserChoice::default();
    let bruno = UserChoice::default();
    assert!(
        b.resolve(Capability::ArtistIdentity, &identity(), &ana, 0, &mut t)
            .answer()
            .is_some()
    );
    let other = Query::ArtistName("Nach".into());
    let r = b.resolve(Capability::ArtistIdentity, &other, &bruno, 500, &mut t);
    assert_eq!(
        r.resolution,
        Resolution::Unavailable(Unavailable::Busy { retry_at_ms: 1_100 })
    );
    assert_eq!(
        t.log.len(),
        1,
        "MusicBrainz asks for one request per second per client"
    );
    // Another provider is not affected.
    let radio = Query::Radio {
        artist: mbid(C_TANGANA),
        mode: RadioMode::Medium,
    };
    assert!(
        b.resolve(Capability::RadioRecordings, &radio, &bruno, 500, &mut t)
            .answer()
            .is_some()
    );
}

#[test]
fn an_exhausted_rate_limit_window_pauses_the_provider() {
    let mut b = broker();
    let mut t = fake(|r| {
        with_headers(
            canned(r),
            &[
                ("X-RateLimit-Remaining", "0"),
                ("X-RateLimit-Reset-In", "6"),
            ],
        )
    });
    let user = UserChoice::default();
    let radio = |m| Query::Radio {
        artist: mbid(C_TANGANA),
        mode: m,
    };
    assert!(
        b.resolve(
            Capability::RadioRecordings,
            &radio(RadioMode::Medium),
            &user,
            0,
            &mut t
        )
        .answer()
        .is_some()
    );
    let r = b.resolve(
        Capability::RadioRecordings,
        &radio(RadioMode::Hard),
        &user,
        1_000,
        &mut t,
    );
    assert_eq!(
        r.resolution,
        Resolution::Unavailable(Unavailable::Busy { retry_at_ms: 6_000 })
    );
    assert_eq!(t.log.len(), 1);
}

#[test]
fn cancellation_stops_at_once_and_caches_nothing() {
    let mut b = broker();
    let mut t = fake(|_| Err(TransportError::Cancelled));
    let r = b.resolve(
        Capability::ArtistIdentity,
        &identity(),
        &UserChoice::default(),
        0,
        &mut t,
    );
    assert_eq!(r.resolution, Resolution::Cancelled);
    assert_eq!(b.cached(), 0);
}

/// A second identity provider, to exercise priority and fallback.
struct Mirror;
impl Adapter for Mirror {
    fn id(&self) -> ProviderId {
        ProviderId::ListenBrainzLabs
    }
    fn path(&self, capability: Capability, query: &Query) -> Option<String> {
        matches!(
            (capability, query),
            (Capability::ArtistIdentity, Query::ArtistName(_))
        )
        .then(|| "/mirror".into())
    }
    fn parse(&self, c: Capability, q: &Query, body: &Value) -> Result<Option<Answer>, Malformed> {
        adapters::MusicBrainz.parse(c, q, body)
    }
}

fn with_mirror() -> Broker {
    let mut settings = Settings::new(UA);
    settings.priority.insert(
        Capability::ArtistIdentity,
        vec![ProviderId::MusicBrainz, ProviderId::ListenBrainzLabs],
    );
    let mut list = adapters::all();
    list.retain(|a| a.id() != ProviderId::ListenBrainzLabs);
    list.push(Box::new(Mirror));
    Broker::with_adapters(settings, list)
}

#[test]
fn the_next_provider_answers_when_the_first_fails() {
    let mut b = with_mirror();
    let mut t = fake(|r| {
        if r.provider == ProviderId::MusicBrainz {
            status(503)
        } else {
            canned(&HttpRequest {
                url: "https://musicbrainz.org/ws/2/artist/?query=".into(),
                ..r.clone()
            })
        }
    });
    let r = b.resolve(
        Capability::ArtistIdentity,
        &identity(),
        &UserChoice::default(),
        0,
        &mut t,
    );
    assert!(matches!(
        r.resolution,
        Resolution::Found {
            provider: ProviderId::ListenBrainzLabs,
            ..
        }
    ));
    assert_eq!(r.attempts.len(), 2);
    assert_eq!(r.attempts[0].outcome.as_ref().unwrap().label(), "transient");
}

#[test]
fn the_installation_or_the_person_can_switch_requests_off() {
    let mut t = fake(canned);
    let mut off = Settings::new(UA);
    off.external = false;
    let r = Broker::new(off).resolve(
        Capability::ArtistIdentity,
        &identity(),
        &UserChoice::default(),
        0,
        &mut t,
    );
    assert_eq!(r.resolution, Resolution::Unavailable(Unavailable::Disabled));

    let mut one_off = Settings::new(UA);
    one_off
        .providers
        .get_mut(&ProviderId::MusicBrainz)
        .unwrap()
        .enabled = false;
    let r = Broker::new(one_off).resolve(
        Capability::ArtistIdentity,
        &identity(),
        &UserChoice::default(),
        0,
        &mut t,
    );
    assert_eq!(r.resolution, Resolution::Unavailable(Unavailable::Disabled));

    let mut b = broker();
    b.resolve(
        Capability::ArtistIdentity,
        &identity(),
        &UserChoice::default(),
        0,
        &mut t,
    ); // now cached
    let person_off = UserChoice {
        external: false,
        ..UserChoice::default()
    };
    let r = b.resolve(
        Capability::ArtistIdentity,
        &identity(),
        &person_off,
        10,
        &mut t,
    );
    assert_eq!(
        r.resolution,
        Resolution::Unavailable(Unavailable::Disabled),
        "not even from the cache"
    );
    let no_mb = UserChoice {
        disabled: BTreeSet::from([ProviderId::MusicBrainz]),
        ..UserChoice::default()
    };
    let r = b.resolve(Capability::ArtistIdentity, &identity(), &no_mb, 20, &mut t);
    assert_eq!(r.resolution, Resolution::Unavailable(Unavailable::Disabled));
    assert_eq!(t.log.len(), 1, "only the request made while allowed");
}

#[test]
fn a_query_no_provider_serves_is_reported() {
    let mut t = fake(canned);
    let r = broker().resolve(
        Capability::CoverArt,
        &Query::ArtistName("x".into()),
        &UserChoice::default(),
        0,
        &mut t,
    );
    assert_eq!(
        r.resolution,
        Resolution::Unavailable(Unavailable::NoProvider)
    );
    let too_many = Query::Recordings(
        (0..51)
            .map(|i| mbid(&format!("00000000-0000-4000-8000-{i:012}")))
            .collect(),
    );
    let r = broker().resolve(
        Capability::RecordingDetails,
        &too_many,
        &UserChoice::default(),
        0,
        &mut t,
    );
    assert_eq!(
        r.resolution,
        Resolution::Unavailable(Unavailable::NoProvider),
        "the caller splits batches"
    );
    assert!(t.log.is_empty());
}

#[test]
fn the_cache_stays_within_its_bound() {
    let mut settings = Settings::new(UA);
    settings.cache_entries = 2;
    let mut b = Broker::new(settings);
    let mut t = fake(canned);
    for (i, name) in ["a", "b", "c", "d"].iter().enumerate() {
        b.resolve(
            Capability::ArtistIdentity,
            &Query::ArtistName((*name).into()),
            &UserChoice::default(),
            i as u64 * 2_000,
            &mut t,
        );
    }
    assert_eq!(b.cached(), 2);
}

#[test]
fn redirects_stay_with_the_provider() {
    assert!(ProviderId::CoverArtArchive.allows("dn721605.ca.archive.org"));
    assert!(ProviderId::CoverArtArchive.allows("archive.org"));
    assert!(!ProviderId::CoverArtArchive.allows("evilarchive.org"));
    assert!(!ProviderId::MusicBrainz.allows("archive.org"));
}

#[test]
fn only_well_formed_identifiers_can_be_built() {
    assert!(Mbid::parse("46D3689C-23E6-46F7-8AD6-C12F13AC9DEA").is_some());
    for bad in [
        "",
        "ana.sentinel",
        "46d3689c-23e6-46f7-8ad6-c12f13ac9de",
        "46d3689c_23e6-46f7-8ad6-c12f13ac9dea",
    ] {
        assert!(Mbid::parse(bad).is_none(), "{bad}");
    }
    assert_eq!(
        WikidataId::parse("https://www.wikidata.org/wiki/Q42")
            .unwrap()
            .as_str(),
        "Q42"
    );
    assert!(WikidataId::parse("P18").is_none());
    assert!(serde_json::from_str::<Mbid>("\"not-an-id\"").is_err());
}

/// The calendar of #89: iTunes for dates, MusicBrainz for identity, both behind the same quota and cache.
fn store(request: &HttpRequest) -> Reply {
    let url = request.url.as_str();
    if url.starts_with("https://itunes.apple.com/lookup?id=1029880803&") {
        json_reply(json!({"resultCount": 2, "results": [
            {"wrapperType": "artist", "artistId": 1029880803, "artistName": "Recycled J"},
            {"wrapperType": "collection", "collectionId": 7, "collectionName": "IMPAGABLES - Single",
             "artistName": "Recycled J", "artistId": 1029880803, "releaseDate": "2026-12-11T08:00:00Z",
             "trackCount": 1, "artworkUrl100": "https://is1.example/a.jpg"}
        ]}))
    } else if url.starts_with("https://itunes.apple.com/search?") {
        json_reply(json!({"resultCount": 1, "results": [
            {"wrapperType": "artist", "artistId": 1029880803, "artistName": "Recycled J"}
        ]}))
    } else {
        canned(request)
    }
}

fn store_artist() -> Query {
    Query::StoreArtist {
        id: 1029880803,
        storefront: Storefront::parse("es").unwrap(),
    }
}

#[test]
fn the_store_calendar_is_shared_by_every_account_and_keeps_no_media() {
    let mut b = broker();
    let mut t = fake(store);
    let first = b.resolve(
        Capability::ReleaseCalendar,
        &store_artist(),
        &UserChoice::default(),
        0,
        &mut t,
    );
    let Some(Answer::StoreReleases { items, truncated }) = first.answer() else {
        panic!("store releases expected: {first:?}")
    };
    assert!(!truncated);
    assert_eq!(items[0].date, "2026-12-11");
    assert_eq!(t.log.len(), 1);
    assert_eq!(t.log[0].provider, ProviderId::ItunesSearch);
    assert!(
        !serde_json::to_string(&b.cached())
            .unwrap()
            .contains("is1.example")
    );

    // A day later minus one second, another account reads the same answer without a request.
    let other = b.resolve(
        Capability::ReleaseCalendar,
        &store_artist(),
        &UserChoice::default(),
        86_399_000,
        &mut t,
    );
    assert!(other.from_cache);
    assert_eq!(t.log.len(), 1);

    // MusicBrainz still serves the calendar by MBID: the two sources complement each other.
    let mb = b.resolve(
        Capability::ReleaseCalendar,
        &Query::Artist(mbid(C_TANGANA)),
        &UserChoice::default(),
        1_000,
        &mut t,
    );
    assert!(matches!(mb.answer(), Some(Answer::ReleaseGroups { .. })));
    assert_eq!(t.log.last().unwrap().provider, ProviderId::MusicBrainz);
}

#[test]
fn the_store_quota_spaces_requests_for_every_account() {
    let mut b = broker();
    let mut t = fake(store);
    let name = |n: &str| Query::StoreArtistName {
        name: n.into(),
        storefront: Storefront::parse("es").unwrap(),
    };
    let first = b.resolve(
        Capability::StoreArtists,
        &name("Recycled J"),
        &UserChoice::default(),
        0,
        &mut t,
    );
    assert!(matches!(first.answer(), Some(Answer::StoreArtists(_))));
    let soon = b.resolve(
        Capability::StoreArtists,
        &name("Natos y Waor"),
        &UserChoice::default(),
        1_000,
        &mut t,
    );
    assert_eq!(
        soon.resolution,
        Resolution::Unavailable(Unavailable::Busy { retry_at_ms: 3_100 })
    );
    assert_eq!(t.log.len(), 1);
}

#[test]
fn a_person_who_turns_the_store_off_sends_it_nothing() {
    let mut b = broker();
    let mut t = fake(store);
    let no_store = UserChoice {
        disabled: BTreeSet::from([ProviderId::ItunesSearch]),
        ..UserChoice::default()
    };
    let r = b.resolve(
        Capability::ReleaseCalendar,
        &store_artist(),
        &no_store,
        0,
        &mut t,
    );
    assert_eq!(r.resolution, Resolution::Unavailable(Unavailable::Disabled));
    assert!(t.log.is_empty());
}

#[test]
fn only_a_genre_name_can_be_asked_for() {
    for good in ["hip hop", "r&b", "post-punk", "2 tone"] {
        assert_eq!(Genre::parse(good).unwrap().as_str(), good);
    }
    for bad in ["", " pop", "Pop", "pop?x=1", "canción", &"a".repeat(41)] {
        assert!(Genre::parse(bad).is_none(), "{bad}");
    }
    assert!(serde_json::from_value::<Genre>(json!("../x")).is_err());
}
