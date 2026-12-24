//! What a person decides about Inicio (#88): which lists it shows and builds, and the optional
//! welcome of a new account (artists, genres, how adventurous its daily mix is, and whether
//! requests may leave the server). Kept in `account_settings`; nothing here downloads music.
use super::*;
use requiem_engine::text::normalized;

/// The groups of lists a person can hide, in the shelf's order. A hidden one is not built either.
pub(super) const GROUPS: [&str; 7] = [
    "daily",
    "weekly",
    "radar",
    "similar",
    "genre",
    "repeat",
    "rediscover",
];
const HIDDEN_SETTING: &str = "setting:home_hidden";
const WELCOME_SETTING: &str = "setting:home_welcome";
const ARTISTS: usize = 10;
/// Titles kept of a chosen artist: they tell it from its homonyms until its songs are heard.
const TITLES: usize = 50;

/// The group a list belongs to: `similar:<mbid>` is one of `similar`.
pub(super) fn group(key: &str) -> &str {
    key.split(':').next().unwrap_or(key)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Chosen {
    pub(super) name: String,
    /// Its YouTube Music page.
    pub(super) channel_id: String,
    /// Titles of its songs; none until they are read.
    #[serde(default)]
    pub(super) titles: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Welcome {
    #[serde(default)]
    pub(super) artists: Vec<Chosen>,
    #[serde(default)]
    pub(super) genres: Vec<String>,
    #[serde(default)]
    pub(super) profile: requiem_engine::Profile,
}

pub(super) fn welcome(c: &Connection, account: i64) -> rusqlite::Result<Option<Welcome>> {
    Ok(
        setting(c, account, WELCOME_SETTING)?
            .map(|v| serde_json::from_value(v).unwrap_or_default()),
    )
}

pub(super) fn hidden(c: &Connection, account: i64) -> rusqlite::Result<BTreeSet<String>> {
    Ok(setting(c, account, HIDDEN_SETTING)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Reads the titles of the chosen artists that have none yet. A failure leaves them for the next
/// update.
pub(super) async fn evidence(cx: &Context<'_>) -> Result<()> {
    let account = cx.p.id;
    let read = move |c: &Connection| Ok(welcome(c, account)?);
    let Some(welcome) = cx.s.store.facts.read(read)?.await? else {
        return Ok(());
    };
    for artist in welcome.artists.iter().filter(|a| a.titles.is_empty()) {
        let args = json!({"channelId": artist.channel_id});
        let Some(songs) = cx.external("artist_songs", args).await else {
            continue;
        };
        let titles: Vec<String> = songs
            .iter()
            .filter_map(|s| s["title"].as_str())
            .take(TITLES)
            .map(|t| t.chars().take(300).collect())
            .collect();
        if titles.is_empty() {
            continue;
        }
        let (channel, p) = (artist.channel_id.clone(), cx.p.clone());
        cx.s.store
            .facts
            .write(move |c| {
                if !p.valid(c, false)? {
                    return Ok(Err(ApiError::expired()));
                }
                // The person may have chosen again meanwhile.
                if let Some(mut now) = self::welcome(c, account)? {
                    for a in now.artists.iter_mut().filter(|a| a.channel_id == channel) {
                        a.titles.clone_from(&titles);
                    }
                    set_setting(c, account, WELCOME_SETTING, &json!(now))?;
                }
                Ok(Ok(()))
            })?
            .await??;
    }
    Ok(())
}

/// The next visit updates the lists, whatever the last one left.
fn update_soon(c: &Connection, account: i64) -> rusqlite::Result<()> {
    for table in ["home_state", "calendar_state"] {
        c.execute(
            &format!("UPDATE {table} SET checked_at_ms=0 WHERE account_id=?"),
            [account],
        )?;
    }
    Ok(())
}

// Routes ------------------------------------------------------------------------------------------

fn shown(hidden: &BTreeSet<String>) -> Value {
    json!({"lists": GROUPS.map(|g| json!({"key": g, "visible": !hidden.contains(g)}))})
}

pub(super) async fn lists(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let account = session::current(&s, &headers).await?.id;
    let hidden = s
        .store
        .facts
        .read(move |c| Ok(hidden(c, account)?))?
        .await?;
    Ok(Json(shown(&hidden)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Hide {
    hidden: BTreeSet<String>,
}

pub(super) async fn write_lists(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let wanted: Hide = serde_json::from_slice(&body).map_err(|_| invalid())?;
    if wanted.hidden.iter().any(|g| !GROUPS.contains(&g.as_str())) {
        return Err(invalid());
    }
    let account = p.id;
    let now = wanted.hidden.clone();
    s.store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            let before = hidden(c, account)?;
            set_setting(c, account, HIDDEN_SETTING, &json!(now))?;
            if !before.is_subset(&now) {
                update_soon(c, account)?;
            }
            Ok(Ok(()))
        })?
        .await??;
    Ok(Json(shown(&wanted.hidden)))
}

async fn describe(s: &App, account: i64) -> Result<Value> {
    let (welcome, heard) = s
        .store
        .facts
        .read(move |c| Ok((welcome(c, account)?, has_listen(c, account)?)))?
        .await?;
    // An account that already listens is never stopped by it, but can still open it.
    let pending = welcome.is_none() && !heard;
    let welcome = welcome.unwrap_or_default();
    Ok(json!({
        "pending": pending,
        "artists": welcome.artists.iter()
            .map(|a| json!({"name": a.name, "channelId": a.channel_id})).collect::<Vec<_>>(),
        "genres": welcome.genres,
        "available": genres::FAMILIES.iter().map(|f| f.slug).collect::<Vec<_>>(),
        "profile": welcome.profile,
        "external": providers::allowed(s, account).await,
        "externalAvailable": s.providers.external(),
    }))
}

pub(super) async fn read_welcome(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    Ok(Json(describe(&s, p.id).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Artist {
    name: String,
    channel_id: String,
}

/// Every field is optional: what is left out stays as it was, and `{}` skips the welcome.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answers {
    artists: Option<Vec<Artist>>,
    genres: Option<Vec<String>>,
    profile: Option<requiem_engine::Profile>,
    external: Option<bool>,
}

fn channel_valid(id: &str) -> bool {
    (3..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(super) async fn write_welcome(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let answers: Answers = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let artists = answers.artists.as_deref().unwrap_or_default();
    let genres = answers.genres.as_deref().unwrap_or_default();
    if artists.len() > ARTISTS
        || artists.iter().any(|a| {
            normalized(&a.name).is_empty()
                || a.name.chars().count() > 300
                || !channel_valid(&a.channel_id)
        })
        || genres.len() > genres::FAMILIES.len()
        || genres.iter().any(|g| genres::find(g).is_none())
    {
        return Err(invalid());
    }
    let account = p.id;
    s.store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            let mut now = welcome(c, account)?.unwrap_or_default();
            if let Some(artists) = answers.artists {
                let before = std::mem::take(&mut now.artists);
                for a in artists {
                    if now.artists.iter().any(|n| n.channel_id == a.channel_id) {
                        continue;
                    }
                    let known = before.iter().find(|b| b.channel_id == a.channel_id);
                    now.artists.push(Chosen {
                        titles: known.map(|k| k.titles.clone()).unwrap_or_default(),
                        // YouTube Music pads some names with spaces.
                        name: a.name.split_whitespace().collect::<Vec<_>>().join(" "),
                        channel_id: a.channel_id,
                    });
                }
            }
            if let Some(mut genres) = answers.genres {
                let mut seen = HashSet::new();
                genres.retain(|g| seen.insert(g.clone()));
                now.genres = genres;
            }
            if let Some(profile) = answers.profile {
                now.profile = profile;
            }
            set_setting(c, account, WELCOME_SETTING, &json!(now))?;
            if let Some(external) = answers.external {
                set_setting(c, account, providers::PERSONAL_SWITCH, &json!(external))?;
            }
            update_soon(c, account)?;
            Ok(Ok(()))
        })?
        .await??;
    Ok(Json(describe(&s, account).await?))
}
