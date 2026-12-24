//! What a person does not want suggested (#87): artists, alone or as a guest, and songs, in every
//! copy of the recording. It shapes suggestions only: what they choose by hand still plays. Kept in
//! `account_settings`, private to the account.
use super::build::candidate;
use super::*;
use requiem_engine::{
    Candidate,
    recording::{Parsed, same},
    text::credits,
};

const SETTING: &str = "setting:home_blocks";
/// Artists, and as many songs.
const MOST: usize = 500;

/// Newest first.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    artists: Vec<String>,
    #[serde(default)]
    tracks: Vec<catalog::Track>,
}

fn kept(c: &Connection, account: i64) -> rusqlite::Result<Kept> {
    Ok(setting(c, account, SETTING)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

fn names(artist: &str) -> BTreeSet<String> {
    credits("x", artist).1
}

/// One account's blocks, ready to be asked about.
#[derive(Default)]
pub(super) struct Blocks {
    /// Each artist by the names its credit reads as («Tyler, The Creator» reads as two).
    artists: Vec<BTreeSet<String>>,
    songs: Vec<(Candidate, Parsed)>,
}

impl Blocks {
    fn new(kept: &Kept) -> Self {
        Self {
            artists: kept.artists.iter().map(|a| names(a)).collect(),
            songs: kept
                .tracks
                .iter()
                .map(|t| {
                    let song = candidate(t);
                    let parsed = Parsed::new(&song);
                    (song, parsed)
                })
                .collect(),
        }
    }

    pub(super) fn read(c: &Connection, account: i64) -> rusqlite::Result<Self> {
        Ok(Self::new(&kept(c, account)?))
    }

    pub(super) async fn of(s: &App, account: i64) -> Result<Self> {
        Ok(s.store
            .facts
            .read(move |c| Ok(Self::read(c, account)?))?
            .await?)
    }

    /// How many artists more than usual to read, so that leaving these out leaves enough.
    pub(super) fn artists(&self) -> usize {
        self.artists.len()
    }

    /// Whether a credit names a blocked artist.
    pub(super) fn artist(&self, credit: &str) -> bool {
        !self.artists.is_empty() && self.among(&names(credit))
    }

    fn among(&self, names: &BTreeSet<String>) -> bool {
        self.artists
            .iter()
            .any(|a| !a.is_empty() && a.is_subset(names))
    }

    /// Whether a song may be suggested.
    pub(super) fn allows(&self, track: &catalog::Track) -> bool {
        (self.artists.is_empty() && self.songs.is_empty()) || self.allows_song(&candidate(track))
    }

    pub(super) fn allows_song(&self, song: &Candidate) -> bool {
        let parsed = Parsed::new(song);
        !self.among(&parsed.names)
            && !self
                .songs
                .iter()
                .any(|(c, p)| c.track == song.track || same((c, p), (song, &parsed)))
    }
}

/// Takes what is blocked now out of the stored lists and of the similar artists' row, so that it is
/// gone at once and not at the next update.
fn take_out(c: &Connection, account: i64) -> requiem_store::Result<()> {
    let blocks = Blocks::read(c, account)?;
    let mut gone = Vec::new();
    for row in rows(c, account, None)? {
        if row.key.starts_with("similar:")
            && blocks.artist(row.name.strip_prefix("Mix ").unwrap_or(&row.name))
        {
            remove(c, account, &row.key)?;
            continue;
        }
        gone.extend(unfit(
            row.key.clone(),
            entries(c, account, &row.key)?,
            |t| blocks.allows(t),
        ));
    }
    discard(c, account, &gone)?;
    if let Some(mut state) = stored_state(c, account)?.map(|st| st.value)
        && let Some(artists) = &mut state.artists
    {
        let before = artists.len();
        artists.retain(|a| !a["name"].as_str().is_some_and(|n| blocks.artist(n)));
        if artists.len() != before {
            c.execute(
                "UPDATE home_state SET value=? WHERE account_id=?",
                params![json!(state).to_string(), account],
            )?;
        }
    }
    Ok(())
}

// Routes ------------------------------------------------------------------------------------------

fn shown(kept: &Kept) -> Value {
    json!({"artists": kept.artists, "tracks": kept.tracks})
}

pub(super) async fn listing(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let account = session::current(&s, &headers).await?.id;
    let kept = s.store.facts.read(move |c| Ok(kept(c, account)?))?.await?;
    Ok(Json(shown(&kept)))
}

/// One artist or one song, blocked or not any more.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    artist: Option<String>,
    track: Option<catalog::Track>,
    blocked: bool,
}

pub(super) async fn change(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let wanted: Change = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let artist = wanted
        .artist
        .map(|a| a.split_whitespace().collect::<Vec<_>>().join(" "));
    match (&artist, &wanted.track) {
        (Some(a), None) if !names(a).is_empty() && a.chars().count() <= 300 => {}
        (None, Some(_)) => {}
        _ => return Err(invalid()),
    }
    let account = p.id;
    let now = s
        .store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            let mut now = kept(c, account)?;
            if let Some(artist) = artist {
                let key = names(&artist);
                now.artists.retain(|a| names(a) != key);
                if wanted.blocked {
                    now.artists.insert(0, artist);
                }
            }
            if let Some(track) = wanted.track {
                let one = Blocks::new(&Kept {
                    artists: Vec::new(),
                    tracks: vec![track.clone()],
                });
                now.tracks.retain(|t| one.allows(t));
                if wanted.blocked {
                    now.tracks.insert(0, track);
                }
            }
            if now.artists.len() > MOST || now.tracks.len() > MOST {
                return Ok(Err(ApiError::new(
                    StatusCode::CONFLICT,
                    ErrorCode::InvalidCommand,
                )
                .detail("there is no room for more blocks")));
            }
            set_setting(c, account, SETTING, &json!(now))?;
            if wanted.blocked {
                take_out(c, account)?;
            }
            Ok(Ok(now))
        })?
        .await??;
    Ok(Json(shown(&now)))
}

#[cfg(test)]
mod unit {
    use super::*;

    fn track(source: &str, id: &str, title: &str, artist: &str) -> catalog::Track {
        serde_json::from_value(json!({
            "source": source, "source_id": id, "title": title, "artist": artist, "duration": 200.0,
        }))
        .unwrap()
    }

    #[test]
    fn a_block_covers_guests_and_copies_but_not_other_versions_or_homonyms() {
        let blocks = Blocks::new(&Kept {
            artists: vec!["Ola Lenta".into(), "Tyler, The Creator".into()],
            tracks: vec![track("youtube", "aaaaaaaaaaa", "Marea", "Faro Sur")],
        });
        let allows =
            |title: &str, artist: &str| blocks.allows(&track("navidrome", "n1", title, artist));
        assert!(!allows("Brisa", "Ola Lenta"));
        assert!(!allows("Brisa", "Nube Gris, Ola Lenta"));
        assert!(!allows("Brisa (feat. Ola Lenta)", "Nube Gris"));
        assert!(!allows("Yonkers", "Tyler, The Creator"));
        assert!(allows("Brisa", "Tyler"));
        assert!(allows("Brisa", "La Ola Lenta"));
        // The library's copy of the song blocked from YouTube Music, and another take of it.
        assert!(!allows("Marea", "Faro Sur"));
        assert!(allows("Marea (En directo)", "Faro Sur"));
        assert!(allows("Marea", "Nube Gris"));
        assert!(blocks.artist("ola lenta") && !blocks.artist("Faro Sur"));
        assert!(Blocks::default().allows(&track("navidrome", "n1", "Marea", "Faro Sur")));
    }
}
