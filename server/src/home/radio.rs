//! The radio of a song or of an artist, and what follows a queue (#63, #87). The engine chooses
//! among what is known to fit, by its rules: the seed artists, the lists made about them, this
//! account's own history and YouTube Music's radio of the song. A short radio is better than one
//! with songs of another kind. Read-only: no list, queue or statistic is written.
use super::build::{
    acceptable, candidate, library_track, played, same_credit, size, youtube_track,
};
use super::*;
use crate::helper::Priority;
use requiem_engine::{
    Artist, Related, Request, Taste, TrackRef, Via,
    recording::{Parsed, same},
    text::{credits, normalized, primary},
};

/// Artists a radio is about, and recordings whose YouTube Music radio is read.
const SEEDS: usize = 3;
const RADIOS: usize = 2;
/// Songs of a seed artist read from the library, and library titles looked for at once.
const OF_ARTIST: usize = 20;
const AT_ONCE: usize = 4;
const YEAR_MS: i64 = 365 * 24 * 3600 * 1000;
/// Songs of the past year weighed.
const HISTORY: usize = 1000;
/// A provider's radio serves the batches that follow from memory.
const KEPT: Duration = Duration::from_secs(6 * 3600);
const RADIOS_KEPT: usize = 100;

/// What YouTube Music plays after a recording, by its video, and when it was read.
#[derive(Default)]
pub(super) struct Radios(Mutex<HashMap<String, (Instant, Vec<Value>)>>);

/// What it starts from.
#[derive(Default)]
pub(super) struct Start {
    /// As credited, the closest first.
    pub(super) artists: Vec<String>,
    /// The song itself is never proposed, in any copy.
    pub(super) track: Option<catalog::Track>,
    /// Its YouTube recording, when that is all that is known of the song.
    pub(super) video: Option<String>,
}

/// The artists of a credit, as written and in its order.
fn split(credit: &str) -> Vec<String> {
    profile::seed_names(credit)
}

/// What is known without asking outside: this account's taste and lists, and the library.
pub(super) struct Ground {
    /// The artists it is about.
    names: Vec<String>,
    taste: Arc<Taste>,
    profile: requiem_engine::Profile,
    /// Played in the past year.
    heard: Vec<catalog::Track>,
    /// Songs of the generated lists about one of the artists.
    listed: Vec<Entry>,
    /// Songs of the artists in the library.
    library: Vec<catalog::Track>,
}

fn read(
    c: &Connection,
    account: i64,
    names: Vec<String>,
    marks: &[requiem_engine::Mark],
) -> requiem_store::Result<Ground> {
    let seeds: BTreeSet<String> = names.iter().map(|n| normalized(n)).collect();
    let mut listed = Vec::new();
    for row in rows(c, account, None)? {
        // A «Mix <artist>» list is about that artist; the others mix several kinds of music.
        let title = row.name.strip_prefix("Mix ").unwrap_or(&row.name);
        let about = row.key.starts_with("similar:") && !seeds.is_disjoint(&credits("x", title).1);
        if row.state == "ready" && about {
            listed.extend(entries(c, account, &row.key)?.into_iter().map(|e| e.entry));
        }
    }
    let now = now_ms();
    Ok(Ground {
        taste: Arc::new(crate::recommend::taste(c, account, now, marks)?),
        profile: choices::welcome(c, account)?.unwrap_or_default().profile,
        heard: played(c, account, Some(now - YEAR_MS), None, 1, HISTORY)?
            .into_iter()
            .map(|(track, _)| track)
            .collect(),
        listed,
        library: Vec::new(),
        names,
    })
}

/// `None` when nothing says what it is about.
pub(super) async fn ground(cx: &Context<'_>, start: &Start) -> Result<Option<Ground>> {
    let mut names: Vec<String> = Vec::new();
    let credited = start.track.iter().flat_map(|t| split(&t.artist));
    for name in credited.chain(start.artists.iter().flat_map(|a| split(a))) {
        let key = normalized(&name);
        if !key.is_empty() && names.len() < SEEDS && !names.iter().any(|n| normalized(n) == key) {
            names.push(name);
        }
    }
    if names.is_empty() && start.video.is_none() {
        return Ok(None);
    }
    let mut library = Vec::new();
    for name in &names {
        let songs = cx.library(name, OF_ARTIST).await.unwrap_or_default();
        let theirs = |s: &&Value| same_credit(name, s["artist"].as_str().unwrap_or(""));
        library.extend(songs.iter().filter(theirs).filter_map(library_track));
    }
    let account = cx.p.id;
    let marks: Vec<_> = cx.starred().await.iter().map(build::mark).collect();
    let mut ground =
        cx.s.store
            .facts
            .read(move |c| read(c, account, names, &marks))?
            .await?;
    ground.library = library;
    Ok(Some(ground))
}

/// What YouTube Music adds: its radio of the song, or of the artist's best known songs, and those
/// songs. Nothing when its source is not allowed or does not answer.
async fn outside(cx: &Context<'_>, start: &Start) -> (Vec<catalog::Track>, Vec<catalog::Track>) {
    if cx.s.config.sources.youtube.is_empty() {
        return Default::default();
    }
    let search = async |query: &str, limit: usize| -> Vec<Value> {
        let args = json!({"query": query, "limit": limit, "source": "youtube_music"});
        cx.asked("search", args).await
    };
    let mut own: Vec<catalog::Track> = Vec::new();
    let mut videos: Vec<String> = start.video.iter().cloned().collect();
    match &start.track {
        _ if !videos.is_empty() => {}
        Some(t) if t.source == catalog::Source::Youtube => videos.push(t.source_id.clone()),
        Some(t) => {
            let found = search(&format!("{} {}", t.artist, t.title), 5).await;
            let found: Vec<catalog::Track> = found.iter().filter_map(youtube_track).collect();
            videos.extend(acceptable(&build::recording(t), &found).map(|t| t.source_id));
        }
        None => {}
    }
    if videos.is_empty()
        && let Some(artist) = start.artists.first()
    {
        own = search(artist, 8)
            .await
            .iter()
            .filter(|r| same_credit(artist, r["channel"].as_str().unwrap_or("")))
            .filter_map(youtube_track)
            .collect();
        videos.extend(own.iter().take(RADIOS).map(|t| t.source_id.clone()));
    }
    let radios = videos.iter().map(|v| after(cx, v));
    let radio = futures_util::future::join_all(radios)
        .await
        .into_iter()
        .flatten()
        .collect();
    (own, radio)
}

/// YouTube Music's radio of one recording.
async fn after(cx: &Context<'_>, video: &str) -> Vec<catalog::Track> {
    let kept = &cx.s.home.radios.0;
    let now = Instant::now();
    let known = kept
        .lock()
        .unwrap()
        .get(video)
        .filter(|(at, _)| now.duration_since(*at) < KEPT)
        .map(|(_, rows)| rows.clone());
    let rows = match known {
        Some(rows) => rows,
        None => {
            let rows = cx.asked("radio", json!({"videoId": video})).await;
            if !rows.is_empty() {
                let mut kept = kept.lock().unwrap();
                if kept.len() >= RADIOS_KEPT {
                    let oldest = kept.iter().min_by_key(|(_, (at, _))| *at);
                    let oldest = oldest.map(|(video, _)| video.clone());
                    oldest.and_then(|video| kept.remove(&video));
                }
                kept.insert(video.to_owned(), (now, rows.clone()));
            }
            rows
        }
    };
    rows.iter()
        .filter(|r| r["title"].is_string() && r["artist"].as_str().is_some_and(|a| !a.is_empty()))
        .filter_map(youtube_track)
        .filter(|t| t.source_id.len() == 11 && t.source_id != video)
        .collect()
}

/// The library's copies of some songs: the engine prefers them to the same recording elsewhere.
async fn copies(cx: &Context<'_>, tracks: &[catalog::Track]) -> Vec<catalog::Track> {
    let mut found = Vec::new();
    for some in tracks.chunks(AT_ONCE) {
        let asked = some.iter().map(|t| cx.library(&t.title, 10));
        let answers = futures_util::future::join_all(asked).await;
        for (track, answer) in some.iter().zip(answers) {
            let Ok(songs) = answer else {
                return found;
            };
            let wanted = candidate(track);
            let parsed = Parsed::new(&wanted);
            found.extend(songs.iter().filter_map(library_track).filter(|t| {
                let copy = candidate(t);
                let theirs = Parsed::new(&copy);
                same((&copy, &theirs), (&wanted, &parsed))
            }));
        }
    }
    found
}

fn dice() -> u64 {
    let mut bytes = [0u8; 8];
    match getrandom::fill(&mut bytes) {
        Ok(()) => u64::from_le_bytes(bytes),
        Err(_) => now_ms() as u64,
    }
}

/// Up to `count` songs that fit after `start`, in playing order. With `ask` it also asks YouTube
/// Music; otherwise only what is on the ground.
pub(super) async fn choose(
    cx: &Context<'_>,
    start: &Start,
    ground: &Ground,
    exclude: &HashSet<String>,
    count: usize,
    ask: bool,
) -> Result<Vec<Entry>> {
    let (own, radio) = if ask {
        outside(cx, start).await
    } else {
        Default::default()
    };
    let copies = copies(cx, &radio).await;
    // A video without its credit is about whoever its radio starts with.
    let mut names = ground.names.clone();
    if names.is_empty() {
        names.extend(radio.first().map(|t| primary(&t.artist)));
    }
    // Whose songs fit: the lists about the seeds and the provider's radio of this very song were
    // both chosen for them.
    let related = ground
        .listed
        .iter()
        .map(|e| &e.track)
        .chain(&radio)
        .map(|t| Related {
            artist: Artist::named(&primary(&t.artist)),
            seed: 0,
            via: Via::Similar,
            score: requiem_engine::STRONG_SIMILARITY,
        })
        .collect();
    let plain = |track: catalog::Track| Entry {
        track,
        cover: None,
        wanted: None,
    };
    let mut pool: HashMap<TrackRef, Entry> = HashMap::new();
    let mut candidates = Vec::new();
    let songs = ground.library.iter().cloned().chain(copies);
    let songs = songs.chain(own).map(plain);
    let songs = songs.chain(ground.listed.iter().cloned()); // They know their cover.
    let songs = songs.chain(radio.into_iter().map(plain));
    let songs = songs.chain(ground.heard.iter().cloned().map(plain));
    for entry in songs.filter(|e| cx.playable(&e.track)) {
        let song = candidate(&entry.track);
        if !pool.contains_key(&song.track) {
            pool.insert(song.track.clone(), entry);
            candidates.push(song);
        }
    }
    let request = Request {
        seeds: names.iter().map(|n| Artist::named(n)).collect(),
        seed_track: start.track.as_ref().map(candidate),
        related,
        candidates,
        profile: ground.profile,
        // A few more, for the ones the library no longer has.
        size: count + count / 2,
        exclude: exclude
            .iter()
            .filter_map(|k| k.split_once(':'))
            .map(|(source, id)| TrackRef::new(source, id))
            .collect(),
        sources: ["navidrome", "youtube", "authorized_http"]
            .map(str::to_owned)
            .into(),
        blocks: requiem_engine::Blocks::default(), // Already left out by `playable`.
        session: Vec::new(),
        now_ms: now_ms(),
        seed: dice(),
    };
    let taste = ground.taste.clone();
    let picks = tokio::task::spawn_blocking(move || requiem_engine::select(&request, &taste).picks)
        .await
        .unwrap_or_default();
    let mut chosen: Vec<Entry> = picks.iter().filter_map(|p| pool.remove(&p.track)).collect();
    cx.check(chosen.iter().map(|e| &e.track)).await;
    chosen.retain(|e| cx.playable(&e.track));
    chosen.truncate(count);
    cx.active().await?;
    Ok(chosen)
}

/// A song as a queue takes it.
pub(super) fn item(entry: Entry) -> Option<Value> {
    let mut id = [0u8; 16];
    getrandom::fill(&mut id).ok()?;
    id[6] = (id[6] & 0x0f) | 0x40;
    id[8] = (id[8] & 0x3f) | 0x80;
    Some(
        json!({"id": crate::playlists::uuid_text(&id), "track": entry.track, "cover": entry.cover}),
    )
}

/// One song, or one artist by name.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct About {
    track: Option<catalog::Track>,
    artist: Option<String>,
}

/// POST /api/home/radio: a queue about a song or an artist. It answers what fits, even if short.
pub(super) async fn start(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let about: About = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let start = match (about.track, about.artist) {
        (Some(track), None) => Start {
            track: Some(track),
            ..Start::default()
        },
        (None, Some(artist))
            if !normalized(&artist).is_empty() && artist.chars().count() <= 300 =>
        {
            Start {
                artists: vec![artist],
                ..Start::default()
            }
        }
        _ => return Err(invalid()),
    };
    crate::library::still_valid(&s, &p).await?;
    let mut cx = Context::open(&s, &p, &grant).await?;
    cx.priority = Priority::Browse;
    let chosen = match ground(&cx, &start).await? {
        Some(ground) => choose(&cx, &start, &ground, &HashSet::new(), size(), true).await?,
        None => Vec::new(),
    };
    let items: Vec<Value> = chosen.into_iter().filter_map(item).collect();
    Ok(Json(json!({"items": items})))
}
