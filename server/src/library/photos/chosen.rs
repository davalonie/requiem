//! `PUT|DELETE /api/artist-photos/{artist_id}`: the photo a person chooses for an artist (#95).
//!
//! - **From where.** A page of YouTube Music, by its address (`{"link": …}`), or an image of the
//!   person's own (JPEG, PNG or WebP, with the limits of a playlist cover).
//! - **Whose.** Of the account alone, and only for artists of its library. It goes before the
//!   picture of the library and the one Requiem finds.
//! - **It stays.** The image is kept with the person's data, not in the cache: it needs no provider
//!   afterwards, and an update or an emptied cache does not lose it. It is kept by name, so an
//!   artist whose id changes (a guest who gets an album) keeps it.
use super::*;
use axum::{
    body::Body,
    extract::{Path, State},
    http::HeaderMap,
};

const PREFIX: &str = "requiem-chosen-";
const LINK_BYTES: usize = 2048;

#[derive(Deserialize)]
struct Link {
    link: String,
}

fn refused(detail: &'static str) -> ApiError {
    invalid().detail(detail)
}

/// The channel an address of an artist's page names.
fn channel_of(link: &str) -> Option<String> {
    let url = reqwest::Url::parse(link.trim()).ok()?;
    let ours = matches!(
        url.host_str()?,
        "music.youtube.com" | "www.youtube.com" | "youtube.com" | "m.youtube.com"
    );
    let mut path = url.path_segments()?;
    let kind = matches!(path.next()?, "channel" | "browse");
    let id = path.next()?;
    (ours && kind && youtube::channel(id)).then(|| id.to_owned())
}

pub(in crate::library) async fn choose(
    State(s): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let artist = artists::name_of(&s, &p, &grant, &id).await?;
    let kind = headers.get(header::CONTENT_TYPE);
    let json = kind.is_some_and(|v| v.as_bytes().starts_with(b"application/json"));
    let (sizes, channel) = if json {
        let body = axum::body::to_bytes(body, LINK_BYTES).await;
        let asked: Link =
            serde_json::from_slice(&body.map_err(|_| invalid())?).map_err(|_| invalid())?;
        let channel = channel_of(&asked.link)
            .ok_or_else(|| refused("not the address of an artist on YouTube Music"))?;
        if !Sources::of(&s).youtube || !providers::allowed(&s, p.id).await {
            return Err(conflict("YouTube Music is switched off"));
        }
        let sizes = match youtube::photo_of(&s, p.id, &channel).await {
            youtube::Found::Photo(subject) => stored(&s, subject).await,
            youtube::Found::Nothing => {
                return Err(refused("that page is not of an artist with a photo"));
            }
            youtube::Found::Unanswered => None,
        };
        let sizes = sizes.ok_or_else(|| unavailable("YouTube Music did not answer"))?;
        (sizes, Some(channel))
    } else {
        let data = covers::received(body).await?;
        let sizes = covers::converted(&s, move || {
            let large = covers::fit(&data, LARGE)?;
            let small = covers::fit(&large, SMALL)?;
            Ok((large, small))
        });
        (sizes.await?, None)
    };
    let mut hash = Sha256::new();
    hash.update(format!("{}/{artist}/", p.uid));
    hash.update(&sizes.0);
    let token = hash.finalize()[..16].to_vec();
    let cover = format!("{PREFIX}{}", hex(&token));
    s.store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            c.execute(
                "INSERT OR REPLACE INTO chosen_artist_photos
                 (account_id,artist,token,image,small,channel_id,chosen_at_ms) VALUES(?,?,?,?,?,?,?)",
                params![p.id, artist, token, sizes.0, sizes.1, channel, now_ms()],
            )?;
            Ok(Ok(()))
        })?
        .await??;
    Ok(Json(json!({ "coverArt": cover })))
}

/// Back to the picture of the library, or the one Requiem finds.
pub(in crate::library) async fn forget(
    State(s): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let artist = artists::name_of(&s, &p, &grant, &id).await?;
    s.store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            c.execute(
                "DELETE FROM chosen_artist_photos WHERE account_id=? AND artist=?",
                params![p.id, artist],
            )?;
            Ok(Ok(()))
        })?
        .await??;
    Ok(Json(json!({ "ok": true })))
}

/// The bytes of a photo the cache keeps.
async fn stored(s: &Server, subject: String) -> Option<Sizes> {
    let read = s.store.cache.read(move |c| {
        Ok(c.query_row(
            "SELECT image,small FROM artist_photos WHERE subject=? AND image IS NOT NULL",
            [subject],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
    });
    read.ok()?.await.ok().flatten()
}

/// The photos an account chose, by the artist's name as the index joins it.
pub(in crate::library) async fn of(s: &Server, account: i64) -> Result<HashMap<String, Photo>> {
    s.store
        .facts
        .read(move |c| {
            let mut q = c.prepare_cached(
                "SELECT artist,token,channel_id FROM chosen_artist_photos WHERE account_id=?",
            )?;
            let rows = q.query_map([account], |r| {
                let (artist, token): (String, Vec<u8>) = (r.get(0)?, r.get(1)?);
                let channel: Option<String> = r.get(2)?;
                let credit = channel
                    .map(|id| json!({"source": "YouTube Music", "page": youtube::address(&id)}));
                let cover = format!("{PREFIX}{}", hex(&token));
                Ok((
                    artist,
                    Photo {
                        cover,
                        credit: credit.unwrap_or_default(),
                    },
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<HashMap<_, _>>>()?)
        })?
        .await
        .map_err(Into::into)
}

/// The bytes of a chosen photo, for who chose it.
pub(super) async fn serve(
    s: &Server,
    p: &session::Principal,
    cover: &str,
    small: bool,
) -> Option<Result<Response>> {
    let token = unhex(cover.strip_prefix(PREFIX)?);
    Some(bytes(s, p, token, small).await)
}

async fn bytes(
    s: &Server,
    p: &session::Principal,
    token: Option<[u8; 16]>,
    small: bool,
) -> Result<Response> {
    let missing = || ApiError::new(StatusCode::NOT_FOUND, ErrorCode::UnknownEntry);
    let token = token.ok_or_else(missing)?;
    let (column, account) = (if small { "small" } else { "image" }, p.id);
    let image: Option<Vec<u8>> = s
        .store
        .facts
        .read(move |c| {
            let sql =
                format!("SELECT {column} FROM chosen_artist_photos WHERE token=? AND account_id=?");
            Ok(
                c.query_row(&sql, params![&token[..], account], |r| r.get(0))
                    .optional()?,
            )
        })?
        .await?;
    still_valid(s, p).await?;
    Ok(jpeg(image.ok_or_else(missing)?))
}
