//! `POST /api/playlists/{id}/edit`: replace the songs of one's own Navidrome playlist.
use super::*;
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use serde::Deserialize;
use serde_json::json;

/// 0.X's limit on both lists.
const MAX_SONGS: usize = 5000;

#[derive(Deserialize)]
pub(super) struct Edit {
    expected: Vec<String>,
    songs: Vec<String>,
}

/// Held while one playlist is written: the account's membership questions wait, then this
/// playlist's songs are read again, even when the write failed (Navidrome may have applied it
/// before the answer was lost).
pub(super) struct Writing<'a> {
    s: &'a Server,
    account: i64,
    playlist: String,
    _membership: tokio::sync::OwnedMutexGuard<()>,
    _playlist: tokio::sync::OwnedMutexGuard<()>,
}
impl<'a> Writing<'a> {
    pub(super) async fn start(s: &'a Server, account: i64, playlist: &str) -> Writing<'a> {
        let membership = s.playlists.membership.lock(account).lock_owned().await;
        let one = s
            .library
            .playlists
            .get((account, playlist.to_owned()))
            .lock_owned()
            .await;
        Writing {
            s,
            account,
            playlist: playlist.to_owned(),
            _membership: membership,
            _playlist: one,
        }
    }
}
impl Drop for Writing<'_> {
    fn drop(&mut self) {
        self.s.playlists.changed(self.account, &self.playlist);
    }
}

pub(super) async fn edit(
    State(s): State<App>,
    headers: HeaderMap,
    Path(playlist_id): Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let body: Edit = serde_json::from_slice(&body).map_err(|_| invalid())?;
    if body.expected.len() > MAX_SONGS
        || body.songs.len() > MAX_SONGS
        || !body.songs.iter().all(|s| library_song(s))
    {
        return Err(invalid());
    }
    let _writing = Writing::start(&s, p.id, &playlist_id).await;
    let current = song_ids(&owned(&s, &p, &grant, &playlist_id).await?);
    if current == body.songs {
        // The answer to a successful edit was lost: the retry finds it done.
        return Ok(Json(json!({ "count": current.len() })));
    }
    if current != body.expected {
        return Err(conflict("playlist changed; reload before editing"));
    }
    let mut pairs = vec![("playlistId", playlist_id.clone())];
    let verb = if body.songs.is_empty() {
        // Navidrome reads a missing songId as "keep the songs": the last ones go by position.
        pairs.extend(
            (0..current.len())
                .rev()
                .map(|i| ("songIndexToRemove", i.to_string())),
        );
        "updatePlaylist"
    } else {
        pairs.extend(body.songs.iter().map(|id| ("songId", id.clone())));
        "createPlaylist"
    };
    let pairs: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
    strict(&s, &grant, verb, &pairs).await?;
    library::still_valid(&s, &p).await?;
    Ok(Json(json!({ "count": body.songs.len() })))
}
