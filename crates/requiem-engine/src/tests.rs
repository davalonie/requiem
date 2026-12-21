//! Acceptance of #87 with a fixed seed: artist and song radio, a beginner, a veteran account,
//! a scarce library without network, two accounts, skip bursts, homonyms and blocks.

use super::*;
use std::collections::{BTreeMap, HashSet};

const NOW: i64 = 1_800_000_000_000;
const DAY: i64 = 86_400_000;
const NACH: &str = "6b1f0d5e-0000-4000-8000-0000000000a1";
const OTHER_NACH: &str = "6b1f0d5e-0000-4000-8000-0000000000a2";

fn artist(name: &str, mbid: Option<&str>, country: Option<&str>) -> Artist {
    Artist {
        name: name.into(),
        mbid: mbid.map(Into::into),
        country: country.map(Into::into),
    }
}

fn song(source: &str, id: &str, title: &str, credit: &str) -> Candidate {
    Candidate {
        track: TrackRef::new(source, id),
        title: title.into(),
        credit: credit.into(),
        artists: Vec::new(),
        recording: None,
        isrc: None,
        duration_ms: Some(200_000),
    }
}

fn by(mut c: Candidate, who: Artist) -> Candidate {
    c.artists = vec![who];
    c
}

fn listen(c: &Candidate, days_ago: f64) -> Listen {
    Listen {
        title: c.title.clone(),
        credit: c.credit.clone(),
        artist_mbids: Vec::new(),
        recording: None,
        played_at_ms: NOW - (days_ago * DAY as f64) as i64,
    }
}

fn similar(name: &str, country: &str, score: f64) -> Related {
    Related {
        artist: artist(name, None, Some(country)),
        seed: 0,
        via: Via::Similar,
        score,
    }
}

fn radio(name: &str, country: &str) -> Related {
    Related {
        artist: artist(name, None, Some(country)),
        seed: 0,
        via: Via::Radio,
        score: 0.0,
    }
}

/// Nach's radio as the providers of #86 answered it on 21-12-2026, reduced: Spanish rap with
/// and without a similarity score, a strong foreign match, and off-scene proposals.
fn nach_radio() -> (Vec<Related>, Vec<Candidate>) {
    let nach = artist("Nach", Some(NACH), Some("ES"));
    let related = vec![
        similar("ToteKing", "ES", 0.70),
        similar("ZPU", "ES", 0.70),
        similar("Frank T", "ES", 0.41),
        similar("McKlopedia", "VE", 0.72),
        similar("Residente", "PR", 0.45),
        radio("Rayden", "ES"),
        radio("Los Aldeanos", "CU"),
        radio("Linkin Park", "US"),
    ];
    let mut candidates = Vec::new();
    for n in 0..6 {
        candidates.push(by(
            song(
                "youtube",
                &format!("nach-yt-{n}"),
                &format!("Verso {n}"),
                "Nach",
            ),
            nach.clone(),
        ));
    }
    for (who, count) in [
        ("ToteKing", 3),
        ("ZPU", 3),
        ("Frank T", 2),
        ("McKlopedia", 2),
        ("Residente", 2),
        ("Rayden", 2),
        ("Los Aldeanos", 2),
        ("Linkin Park", 3),
    ] {
        for n in 0..count {
            candidates.push(song(
                "youtube",
                &format!("{}-{n}", who.replace(' ', "")),
                &format!("Tema {n} de {who}"),
                who,
            ));
        }
    }
    (related, candidates)
}

fn request(related: Vec<Related>, candidates: Vec<Candidate>) -> Request {
    Request {
        seeds: vec![artist("Nach", Some(NACH), Some("ES"))],
        seed_track: None,
        related,
        candidates,
        profile: Profile::Balanced,
        size: 12,
        exclude: Vec::new(),
        sources: vec!["navidrome".into(), "youtube".into()],
        blocks: Blocks::default(),
        session: Vec::new(),
        now_ms: NOW,
        seed: 87,
    }
}

fn artists_of(selection: &Selection, req: &Request) -> Vec<String> {
    selection
        .picks
        .iter()
        .map(|p| {
            req.candidates
                .iter()
                .find(|c| c.track == p.track)
                .map(|c| c.credit.clone())
                .unwrap()
        })
        .collect()
}

fn no_duplicates(selection: &Selection) {
    let tracks: HashSet<_> = selection.picks.iter().map(|p| &p.track).collect();
    assert_eq!(
        tracks.len(),
        selection.picks.len(),
        "a recording proposed twice"
    );
}

#[test]
fn artist_radio_stays_in_context_and_explains_each_pick() {
    let (related, candidates) = nach_radio();
    let req = request(related, candidates);
    let selection = select(&req, &Taste::default());
    let artists = artists_of(&selection, &req);
    assert_eq!(selection.picks.len(), 12);
    no_duplicates(&selection);
    for off in ["Linkin Park", "Los Aldeanos", "Residente"] {
        assert!(
            !artists.iter().any(|a| a == off),
            "{off} is out of context: {artists:?}"
        );
    }
    // Linkin Park (3), Los Aldeanos (2) and Residente (2): one weak piece of evidence each.
    assert_eq!(selection.dropped.out_of_context, 7);
    // In context, though lower in score: Rayden (a radio proposal plus the seed's country) and
    // McKlopedia (strong similarity, another country). A longer list reaches them.
    let mut longer = req.clone();
    longer.size = 20;
    let more = artists_of(&select(&longer, &Taste::default()), &longer);
    assert!(
        more.iter().any(|a| a == "Rayden") && more.iter().any(|a| a == "McKlopedia"),
        "{more:?}"
    );
    let mut per_artist: BTreeMap<&str, usize> = BTreeMap::new();
    for a in &artists {
        *per_artist.entry(a).or_default() += 1;
    }
    assert!(
        per_artist["Nach"] <= 4,
        "the seed artist at most a third: {per_artist:?}"
    );
    assert!(per_artist.iter().all(|(a, n)| *a == "Nach" || *n <= 3));
    assert!(
        artists.windows(2).all(|w| w[0] != w[1]),
        "no artist twice in a row while others fit: {artists:?}"
    );
    for pick in &selection.picks {
        assert!(
            pick.reasons.iter().any(|r| matches!(
                r,
                Reason::SeedArtist { .. }
                    | Reason::SimilarTo { .. }
                    | Reason::ProposedByRadio { .. }
            )),
            "every pick says how it relates to the seed: {pick:?}"
        );
        assert!(
            pick.reasons.contains(&Reason::New),
            "a beginner knows nothing yet"
        );
    }
    let json = serde_json::to_value(&selection.picks[0]).unwrap();
    assert!(json["reasons"][0]["reason"].is_string(), "{json}");

    // A fixed seed gives the same list; another seed may only reorder near-equal scores.
    let again = select(&req, &Taste::default());
    assert_eq!(
        again.picks.iter().map(|p| &p.track).collect::<Vec<_>>(),
        selection.picks.iter().map(|p| &p.track).collect::<Vec<_>>()
    );
}

#[test]
fn song_radio_skips_every_copy_of_its_song_but_not_other_versions() {
    let nach = artist("Nach", Some(NACH), Some("ES"));
    let seed = by(
        song("navidrome", "s-1", "Efecto Mariposa", "Nach"),
        nach.clone(),
    );
    let candidates = vec![
        by(
            song("youtube", "copy", "Efecto Mariposa", "Nach"),
            nach.clone(),
        ),
        by(
            song("youtube", "live", "Efecto Mariposa (En Directo)", "Nach"),
            nach.clone(),
        ),
        by(
            song("youtube", "other", "Ser o no ser", "Nach"),
            nach.clone(),
        ),
        // The same recording twice, in the library and on YouTube, a second longer.
        {
            let mut c = song("youtube", "zpu-yt", "Abril", "ZPU");
            c.duration_ms = Some(201_000);
            c
        },
        song("navidrome", "zpu-local", "Abril", "ZPU"),
    ];
    let mut req = request(vec![similar("ZPU", "ES", 0.7)], candidates);
    req.seed_track = Some(seed);
    let selection = select(&req, &Taste::default());
    let tracks: Vec<&str> = selection
        .picks
        .iter()
        .map(|p| p.track.id.as_str())
        .collect();
    assert!(!tracks.contains(&"copy"), "{tracks:?}");
    assert!(tracks.contains(&"live"), "a live take is another recording");
    assert!(
        tracks.contains(&"zpu-local") && !tracks.contains(&"zpu-yt"),
        "{tracks:?}"
    );
    let local = selection
        .picks
        .iter()
        .find(|p| p.track.id == "zpu-local")
        .unwrap();
    assert!(local.reasons.contains(&Reason::LocalCopy));
    assert_eq!(selection.dropped.seed_track, 1);
    assert_eq!(selection.dropped.same_recording, 1);
}

/// Forty listens over a year: Nach and ToteKing often, together.
fn veteran(candidates: &[Candidate]) -> Taste {
    let find = |id: &str| candidates.iter().find(|c| c.track.id == id).unwrap();
    let mut listens = Vec::new();
    for day in 0..20 {
        let at = 5.0 + 15.0 * f64::from(day);
        listens.push(listen(find(&format!("nach-yt-{}", day % 3)), at));
        listens.push(listen(find(&format!("ToteKing-{}", day % 2)), at - 0.001));
    }
    // Heard two hours ago: it waits while other songs fit.
    listens.push(listen(find("nach-yt-0"), 2.0 / 24.0));
    Taste::build(listens, &[], NOW)
}

#[test]
fn profiles_set_the_share_of_known_songs() {
    let (related, candidates) = nach_radio();
    let taste = veteran(&candidates);
    let mut req = request(related, candidates);
    req.size = 10;
    let mut shares = Vec::new();
    for profile in [Profile::Familiar, Profile::Balanced, Profile::Discovery] {
        req.profile = profile;
        let selection = select(&req, &taste);
        no_duplicates(&selection);
        let known = selection
            .picks
            .iter()
            .filter(|p| p.kind == Kind::Known)
            .count();
        shares.push(known);
        let first_recent = selection
            .picks
            .iter()
            .position(|p| p.track.id == "nach-yt-0");
        if let Some(i) = first_recent {
            assert!(
                selection.picks[i].reasons.contains(&Reason::Relaxed {
                    rule: Relaxation::RecentlyPlayed
                }),
                "a song heard two hours ago only when nothing else fits"
            );
        }
    }
    // Four known songs fit (nach-yt-1, nach-yt-2, ToteKing-0, ToteKing-1); the third heard
    // two hours ago waits. Familiar asks for eight and relaxes the mix for the rest.
    assert_eq!(shares, [4, 4, 2]);
    req.profile = Profile::Familiar;
    let familiar = select(&req, &taste);
    assert!(
        familiar
            .picks
            .iter()
            .any(|p| p.reasons.contains(&Reason::Relaxed {
                rule: Relaxation::Mix
            }))
    );
    let known = familiar
        .picks
        .iter()
        .find(|p| p.kind == Kind::Known)
        .unwrap();
    assert!(
        known
            .reasons
            .iter()
            .any(|r| matches!(r, Reason::Known { plays } if *plays > 1))
    );
    assert!(known.reasons.contains(&Reason::KnownArtist));
}

#[test]
fn a_scarce_library_without_network_still_has_a_radio() {
    // No provider answered: no related artists, only the library and the history.
    let library = vec![
        song("navidrome", "n1", "Uno", "Nach"),
        song("navidrome", "n2", "Dos", "Nach"),
        song("navidrome", "t1", "Tres", "ToteKing"),
        song("navidrome", "t2", "Cuatro", "ToteKing"),
        song("navidrome", "p1", "Cinco", "Pop Lejano"),
    ];
    let mut listens = Vec::new();
    for day in 0..4 {
        listens.push(listen(&library[0], 10.0 + f64::from(day)));
        listens.push(listen(&library[2], 10.0 + f64::from(day) - 0.001));
    }
    listens.push(listen(&library[4], 3.0));
    let taste = Taste::build(listens, &[], NOW);
    let mut req = request(Vec::new(), library);
    req.sources = vec!["navidrome".into()];
    req.seeds = vec![artist("Nach", None, None)];
    req.size = 5;
    let selection = select(&req, &taste);
    let ids: Vec<&str> = selection
        .picks
        .iter()
        .map(|p| p.track.id.as_str())
        .collect();
    assert_eq!(ids.len(), 4, "{ids:?}");
    assert!(!ids.contains(&"p1"), "heard, but never with Nach");
    assert_eq!(selection.dropped.out_of_context, 1);
    let tote = selection.picks.iter().find(|p| p.track.id == "t2").unwrap();
    assert!(tote.reasons.contains(&Reason::ListenedWith {
        seed: "Nach".into(),
        sessions: 4
    }));
}

#[test]
fn two_accounts_get_their_own_picks_from_the_same_candidates() {
    let (related, candidates) = nach_radio();
    let ana = veteran(&candidates);
    let bruno = Taste::build(
        candidates
            .iter()
            .filter(|c| c.credit == "ZPU")
            .map(|c| listen(c, 30.0)),
        &[Mark {
            title: "Tema 1 de Frank T".into(),
            credit: "Frank T".into(),
            recording: None,
            favorite: true,
            rating: 0,
        }],
        NOW,
    );
    let mut req = request(related, candidates);
    req.profile = Profile::Familiar;
    let known = |taste: &Taste, req: &Request| -> Vec<String> {
        select(req, taste)
            .picks
            .into_iter()
            .filter(|p| p.kind == Kind::Known)
            .map(|p| p.track.id)
            .collect()
    };
    let for_ana = known(&ana, &req);
    let mut bruno_req = req.clone();
    bruno_req.blocks.artists = vec![artist("ToteKing", None, None)];
    let for_bruno = known(&bruno, &bruno_req);
    assert!(
        for_ana
            .iter()
            .all(|id| id.starts_with("nach") || id.starts_with("ToteKing"))
    );
    assert!(
        for_bruno
            .iter()
            .all(|id| id.starts_with("ZPU") || id == "FrankT-1"),
        "{for_bruno:?}"
    );
    assert!(
        for_bruno.contains(&"FrankT-1".to_owned()),
        "a favourite is known"
    );
    // Bruno's block never reaches Ana's request.
    assert!(
        select(&req, &ana)
            .picks
            .iter()
            .any(|p| p.track.id.starts_with("ToteKing"))
    );
    assert!(
        !select(&bruno_req, &bruno)
            .picks
            .iter()
            .any(|p| p.track.id.starts_with("ToteKing"))
    );
}

#[test]
fn a_skip_burst_counts_once() {
    let (related, candidates) = nach_radio();
    let mut req = request(related, candidates);
    let outcome = |id: &str, credit: &str, at: i64| Outcome {
        track: TrackRef::new("youtube", id),
        credit: credit.into(),
        at_ms: NOW - 60_000 + at,
        skipped: true,
        kind: Some(Kind::New),
    };
    // Five skips two seconds apart: the first song was heard and rejected; the rest were passed.
    req.session = (0..5)
        .map(|n| outcome(&format!("ToteKing-{}", n.min(2)), "ToteKing", n * 2_000))
        .collect();
    assert_eq!(counted(&req.session).len(), 1);
    let selection = select(&req, &Taste::default());
    assert_eq!(selection.dropped.skipped_in_session, 1);
    assert!(selection.picks.iter().any(|p| p.track.id == "ToteKing-1"));
    assert!(!selection.picks.iter().any(|p| p.track.id == "ToteKing-0"));
}

#[test]
fn balanced_follows_the_session_within_bounds() {
    let outcome = |n: i64, kind: Kind, skipped: bool| Outcome {
        track: TrackRef::new("youtube", &format!("t{n}")),
        credit: format!("A{n}"),
        at_ms: n * 60_000,
        skipped,
        kind: Some(kind),
    };
    let mut session = Vec::new();
    for n in 0..4 {
        session.push(outcome(n, Kind::New, true));
        session.push(outcome(10 + n, Kind::Known, false));
    }
    let counted_now = counted(&session);
    assert_eq!(known_share(Profile::Balanced, &counted_now), 0.7);
    assert_eq!(known_share(Profile::Discovery, &counted_now), 0.2);
    assert_eq!(
        known_share(Profile::Balanced, &counted_now[..3]),
        0.5,
        "too little to adapt"
    );
}

#[test]
fn homonyms_blocks_and_sources_are_never_relaxed() {
    let nach = artist("Nach", Some(NACH), Some("ES"));
    let other = artist("Nach", Some(OTHER_NACH), Some("US"));
    let candidates = vec![
        by(song("youtube", "real", "Uno", "Nach"), nach.clone()),
        by(song("youtube", "homonym", "Otra", "Nach"), other),
        song("youtube", "blocked-copy", "Abril", "ZPU"),
        song("navidrome", "blocked", "Abril", "ZPU"),
        song("authorized_http", "outside", "Dos", "ZPU"),
        song("youtube", "blocked-artist", "Tres", "ToteKing"),
    ];
    let mut req = request(
        vec![similar("ZPU", "ES", 0.7), similar("ToteKing", "ES", 0.7)],
        candidates,
    );
    req.blocks.tracks = vec![TrackRef::new("navidrome", "blocked")];
    req.blocks.artists = vec![artist("ToteKing", None, None)];
    let selection = select(&req, &Taste::default());
    let ids: Vec<&str> = selection
        .picks
        .iter()
        .map(|p| p.track.id.as_str())
        .collect();
    assert_eq!(ids, ["real"], "a small list is better than a broken rule");
    let d = &selection.dropped;
    assert_eq!(
        (
            d.out_of_context,
            d.blocked_track,
            d.blocked_artist,
            d.source_not_allowed
        ),
        (1, 1, 1, 1)
    );
}
