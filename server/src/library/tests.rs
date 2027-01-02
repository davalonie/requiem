//! Library integration (#78) against a local Navidrome fixture on loopback. The fixture checks
//! Subsonic tokens, confines each person to their libraries, records every call, and "scans" the
//! real files of a temporary music folder by reading their tags.
use super::*;
use crate::{AccessConfig, Config, SourcesConfig};
use axum::{
    body::{Body, Bytes},
    extract::State as AxState,
    http::{Method, Request, Uri, header},
    response::{IntoResponse, Response},
};
use http_body_util::BodyExt;
use std::{
    collections::HashSet,
    fs,
    path::Path,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
use tempfile::{TempDir, tempdir};
use tokio::sync::{Mutex, Notify};
use tower::ServiceExt;

pub(crate) const PASSWORD: &str = "fixture-pass";

struct User {
    id: &'static str,
    name: &'static str,
    library: i64,
}
const USERS: [User; 2] = [
    User {
        id: "u-ana",
        name: "ana",
        library: 1,
    },
    User {
        id: "u-bruno",
        name: "bruno",
        library: 2,
    },
];

/// Verb, caller and parameters without authentication.
pub(crate) type Call = (String, String, Vec<(String, String)>);

#[derive(Default)]
pub(crate) struct Nd {
    music: std::path::PathBuf,
    pub(crate) songs: Mutex<Vec<Value>>,
    /// Songs whose file went missing: Navidrome keeps them, and gives them back their id.
    pub(crate) missing: Mutex<Vec<Value>>,
    /// Songs `getSong` knows and no search returns: the ones only a history names.
    pub(crate) heard: Mutex<HashSet<String>>,
    starred: Mutex<HashSet<(String, String)>>,
    pub(crate) playlists: Mutex<Vec<Value>>,
    pub(crate) calls: Mutex<Vec<Call>>,
    scans: AtomicU64,
    pub(crate) down: AtomicBool,
    refuse_scans: AtomicBool,
    gate: Mutex<Option<Arc<Notify>>>,
    entered: Notify,
    /// Each song's file, served by `rest/stream` with one byte range (#83).
    pub(crate) audio: Mutex<std::collections::HashMap<String, Vec<u8>>>,
}

fn md5(text: &str) -> String {
    use md5::Digest;
    md5::Md5::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn ok(body: Value) -> Response {
    let mut response = json!({"subsonic-response":{"status":"ok","version":"1.16.1"}});
    for (k, v) in body.as_object().cloned().unwrap_or_default() {
        response["subsonic-response"][k] = v;
    }
    Json(response).into_response()
}
fn failed(code: i64) -> Response {
    Json(json!({"subsonic-response":{"status":"failed","version":"1.16.1","error":{"code":code,"message":"fixture"}}}))
        .into_response()
}
fn public(song: &Value) -> Value {
    let mut s = song.clone();
    let map = s.as_object_mut().unwrap();
    map.retain(|k, _| !k.starts_with('_'));
    s
}
fn library_root(nd: &Nd, library: i64) -> std::path::PathBuf {
    nd.music.join(USERS[library as usize - 1].id)
}

impl Nd {
    /// The fixture's scanner: new tagged files become songs, removed files stop being listed.
    pub(crate) async fn scan(&self) {
        let mut songs = self.songs.lock().await;
        let mut missing = self.missing.lock().await;
        let (there, gone): (Vec<Value>, Vec<Value>) = songs.drain(..).partition(|s| {
            s["_file"] != json!(true)
                || library_root(self, s["_lib"].as_i64().unwrap())
                    .join(s["_path"].as_str().unwrap())
                    .exists()
        });
        *songs = there;
        missing.extend(gone.into_iter().map(|mut s| {
            s["_missed"] = json!(jiff::Timestamp::now().to_string());
            s
        }));
        for user in &USERS {
            let root = library_root(self, user.library);
            let Ok(folders) = fs::read_dir(&root) else {
                continue;
            };
            for folder in folders.flatten() {
                for file in fs::read_dir(folder.path()).into_iter().flatten().flatten() {
                    let rel = file
                        .path()
                        .strip_prefix(&root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    if songs
                        .iter()
                        .any(|s| s["_lib"] == json!(user.library) && s["_path"] == json!(rel))
                    {
                        continue;
                    }
                    // Any tagged audio file Requiem writes: ID3 for saved sources, MP4 for downloads.
                    use lofty::prelude::*;
                    let Ok(tagged) = lofty::read_from_path(file.path()) else {
                        continue;
                    };
                    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
                        continue;
                    };
                    let same =
                        |s: &Value| s["_lib"] == json!(user.library) && s["_path"] == json!(rel);
                    let id = match missing.iter().position(same) {
                        Some(i) => missing.remove(i)["id"].as_str().unwrap().to_owned(),
                        None => format!("s-{}-{}", user.library, songs.len() + missing.len()),
                    };
                    // Whole seconds, cut off, as Navidrome reports them.
                    let seconds = tagged.properties().duration().as_secs();
                    songs.push(json!({"id":id,"title":tag.title(),"artist":tag.artist(),"album":tag.album(),
                        "comment":tag.comment(),"duration":seconds,"_lib":user.library,"_path":rel,"_file":true}));
                }
            }
        }
        self.scans.fetch_add(1, Ordering::SeqCst);
    }
}

async fn handle(
    AxState(nd): AxState<Arc<Nd>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if nd.down.load(Ordering::SeqCst) {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let path = uri.path().to_owned();
    if path == "/auth/login" {
        let b: Value = serde_json::from_slice(&body).unwrap_or_default();
        if b["username"] == "requiem-admin" && b["password"] == "fixture-admin" {
            return Json(json!({"id":"technical","token":"native-technical","isAdmin":true}))
                .into_response();
        }
        let Some(u) = USERS
            .iter()
            .find(|u| b["username"] == u.name && b["password"] == PASSWORD)
        else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        return Json(json!({"id":u.id,"token":format!("native-{}",u.id),"isAdmin":false}))
            .into_response();
    }
    let bearer = headers
        .get("x-nd-authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if let Some(id) = path.strip_prefix("/api/user/") {
        let u = USERS.iter().find(|u| u.id == id).unwrap();
        assert_eq!(bearer, format!("Bearer native-{id}"));
        return Json(
            json!({"id":u.id,"userName":u.name,"isAdmin":false,"libraries":[
            {"id":u.library,"name":u.name,"path":library_root(&nd,u.library)}]}),
        )
        .into_response();
    }
    if path == "/api/missing" || path == "/api/song" {
        assert_eq!(bearer, "Bearer native-technical");
        let params: std::collections::HashMap<String, String> =
            serde_urlencoded::from_str(uri.query().unwrap_or("")).unwrap();
        let number = |k: &str| params[k].parse::<usize>().unwrap();
        let (lost, library) = (path == "/api/missing", number("library_id") as i64);
        let list = if lost { &nd.missing } else { &nd.songs };
        let list = list.lock().await;
        let page: Vec<Value> = list
            .iter()
            .filter(|s| s["_lib"] == json!(library))
            .skip(number("_start"))
            .take(number("_end") - number("_start"))
            .map(|s| {
                json!({"id":s["id"],"libraryId":library,"path":s["_path"],"title":s["title"],
                "artist":s["artist"],"album":s["album"],"albumArtist":s["artist"],"trackNumber":3,
                "discNumber":1,"size":1000,"missing":lost,"updatedAt":s["_missed"].as_str().unwrap_or(""),
                "participants":{"artist":[{"id":"x","name":s["artist"]}]}})
            })
            .collect();
        return Json(json!(page)).into_response();
    }
    if let Some(id) = path.strip_prefix("/api/song/") {
        assert_eq!(bearer, "Bearer native-technical");
        let songs = nd.songs.lock().await;
        let Some(s) = songs.iter().find(|s| s["id"] == id) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        return Json(json!({"path":s["_path"],"libraryId":s["_lib"]})).into_response();
    }
    let Some(verb) = path.strip_prefix("/rest/") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let verb = verb.split('.').next().unwrap().to_owned();
    let mut params: Vec<(String, String)> =
        serde_urlencoded::from_str(uri.query().unwrap_or("")).unwrap();
    if method == Method::POST {
        params.extend(serde_urlencoded::from_bytes::<Vec<(String, String)>>(&body).unwrap());
    }
    let get = |k: &str| {
        params
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let all = |k: &str| {
        params
            .iter()
            .filter(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(all("u").len(), 1, "one identity per call");
    let (name, salt, token) = (get("u"), get("s"), get("t"));
    let technical = name == "requiem-admin" && token == md5(&format!("fixture-admin{salt}"));
    let user = USERS
        .iter()
        .find(|u| u.name == name && token == md5(&format!("{PASSWORD}{salt}")));
    if user.is_none() && !technical {
        return failed(40);
    }
    let uid = user.map_or("technical", |u| u.id).to_owned();
    let visible_lib = user.map(|u| u.library);
    nd.calls.lock().await.push((
        verb.clone(),
        uid.clone(),
        params
            .iter()
            .filter(|(k, _)| !["u", "t", "s", "v", "c", "f"].contains(&k.as_str()))
            .cloned()
            .collect(),
    ));
    if verb == "getAlbum"
        && let Some(gate) = nd.gate.lock().await.clone()
    {
        nd.entered.notify_one();
        gate.notified().await;
    }
    let visible = |s: &Value| visible_lib.is_none() || s["_lib"].as_i64() == visible_lib;
    match verb.as_str() {
        "ping" => ok(json!({})),
        "getMusicFolders" => ok(
            json!({"musicFolders":{"musicFolder":visible_lib.map(|l|vec![json!({"id":l,"name":"lib"})]).unwrap_or_default()}}),
        ),
        "getSong" => {
            let songs = nd.songs.lock().await;
            match songs
                .iter()
                .find(|s| s["id"] == json!(get("id")) && visible(s))
            {
                Some(s) => ok(json!({"song":public(s)})),
                None if nd.heard.lock().await.contains(&get("id")) => {
                    ok(json!({"song":{"id":get("id")}}))
                }
                None => failed(70),
            }
        }
        "stream" => {
            let visible_song = nd
                .songs
                .lock()
                .await
                .iter()
                .any(|s| s["id"] == json!(get("id")) && visible(s));
            let audio = nd.audio.lock().await;
            let (true, Some(file)) = (visible_song, audio.get(&get("id"))) else {
                return failed(70);
            };
            let total = file.len() as u64;
            let range = headers
                .get(header::RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|r| r.strip_prefix("bytes="))
                .and_then(|r| r.split_once('-'))
                .map(|(a, b)| (a.to_owned(), b.to_owned()));
            let Some((a, b)) = range else {
                return (
                    [
                        (header::CONTENT_TYPE, "audio/mp4"),
                        (header::ACCEPT_RANGES, "bytes"),
                    ],
                    file.clone(),
                )
                    .into_response();
            };
            let (first, last) = if a.is_empty() {
                (total.saturating_sub(b.parse().unwrap()), total - 1)
            } else {
                let first: u64 = a.parse().unwrap();
                let last = b.parse().map_or(total - 1, |l: u64| l.min(total - 1));
                (first, last)
            };
            if first >= total {
                return (
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    [(header::CONTENT_RANGE, format!("bytes */{total}"))],
                )
                    .into_response();
            }
            (
                StatusCode::PARTIAL_CONTENT,
                [
                    (header::CONTENT_TYPE, "audio/mp4".to_owned()),
                    (header::ACCEPT_RANGES, "bytes".to_owned()),
                    (
                        header::CONTENT_RANGE,
                        format!("bytes {first}-{last}/{total}"),
                    ),
                ],
                file[first as usize..=last as usize].to_vec(),
            )
                .into_response()
        }
        "getAlbum" => ok(json!({"album":{"id":get("id"),"name":"Costa","song":[]}})),
        "getAlbumList2" => ok(json!({"albumList2":{"album":[{"id":"al-1","name":"Costa"}]}})),
        "getCoverArt" => {
            let id = get("id");
            let etag = format!("\"etag-{id}\"");
            let mut r = if headers
                .get(header::IF_NONE_MATCH)
                .is_some_and(|v| v.as_bytes() == etag.as_bytes())
            {
                StatusCode::NOT_MODIFIED.into_response()
            } else {
                (
                    [(header::CONTENT_TYPE, "image/jpeg")],
                    format!("cover:{id}"),
                )
                    .into_response()
            };
            r.headers_mut().insert(header::ETAG, etag.parse().unwrap());
            r
        }
        "search3" => {
            let songs = nd.songs.lock().await;
            let q = get("query").trim().to_lowercase();
            let list: Vec<Value> = songs
                .iter()
                .filter(|s| visible(s))
                // Navidrome matches a song by its title or its artist.
                .filter(|s| {
                    q.is_empty()
                        || ["title", "artist"].iter().any(|field| {
                            s[*field].as_str().unwrap_or("").to_lowercase().contains(&q)
                        })
                })
                .map(public)
                .collect();
            let page = |list: Vec<Value>, offset: &str, count: &str| -> Vec<Value> {
                let (o, c) = (
                    offset.parse().unwrap_or(0usize),
                    count.parse().unwrap_or(20usize),
                );
                list.into_iter().skip(o).take(c).collect()
            };
            let mut artists: Vec<Value> = Vec::new();
            for s in &list {
                let id = format!("ar-{}", loose(s["artist"].as_str().unwrap_or("")));
                if !artists.iter().any(|a| a["id"] == json!(id)) {
                    artists.push(json!({"id":id,"name":s["artist"],"coverArt":format!("{id}_00")}));
                }
            }
            ok(
                json!({"searchResult3":{"song":page(list, &get("songOffset"), &get("songCount")),
                "artist":page(artists, &get("artistOffset"), &get("artistCount"))}}),
            )
        }
        "getArtists" => {
            let songs = nd.songs.lock().await;
            let mut artists: Vec<Value> = Vec::new();
            for s in songs.iter().filter(|s| visible(s)) {
                let name = s["displayAlbumArtist"].as_str().or(s["artist"].as_str());
                let name = name.unwrap_or("");
                let id = format!("ar-{}", loose(name));
                if !name.contains(',') && !artists.iter().any(|a| a["id"] == json!(id)) {
                    let mut artist = json!({"id":id,"name":name,"albumCount":1});
                    if let Some(cover) = s["_portrait"].as_str() {
                        artist["coverArt"] = json!(cover);
                    }
                    artists.push(artist);
                }
            }
            if artists.is_empty() {
                // «Library not found or empty», as Navidrome answers.
                return failed(70);
            }
            ok(json!({"artists":{"index":[{"name":"#","artist":artists}]}}))
        }
        "getArtist" => {
            // Artists named `ar-mb-<n>` carry a MusicBrainz id, as tagged libraries do.
            let id = get("id");
            let mbid = id
                .strip_prefix("ar-mb-")
                .map(|n| format!("6b1f0d5e-0000-4000-8000-{n:0>12}"))
                .unwrap_or_default();
            let songs = nd.songs.lock().await;
            let owned = (songs.iter()).filter(|s| s["albumArtists"][0]["id"] == json!(id));
            let mut albums: Vec<Value> = owned.map(|s| json!({"id": s["albumId"]})).collect();
            if albums.is_empty() {
                albums.push(json!({"id":"al-1","name":"Costa"}));
            }
            ok(json!({"artist":{"id":id,"musicBrainzId":mbid,"album":albums}}))
        }
        "getPlaylists" => {
            let list: Vec<Value> = nd
                .playlists
                .lock()
                .await
                .iter()
                .filter(|p| p["_owner"] == json!(uid))
                .map(public)
                .collect();
            ok(json!({"playlists":{"playlist":list}}))
        }
        "getPlaylist" => match nd
            .playlists
            .lock()
            .await
            .iter()
            .find(|p| p["id"] == json!(get("id")) && p["_owner"] == json!(uid))
        {
            Some(p) => {
                let songs = nd.songs.lock().await;
                let entries: Vec<Value> = p["_songs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|id| songs.iter().find(|s| &s["id"] == id).map(public))
                    .collect();
                let mut answer = public(p);
                answer["entry"] = json!(entries);
                ok(json!({ "playlist": answer }))
            }
            None => failed(70),
        },
        "createPlaylist" => {
            let songs = nd.songs.lock().await;
            let ids: Vec<String> = all("songId")
                .into_iter()
                .filter(|id| songs.iter().any(|s| s["id"] == json!(id) && visible(s)))
                .collect();
            let mut lists = nd.playlists.lock().await;
            // With a playlist id, Navidrome replaces that playlist's songs.
            let target = get("playlistId");
            if !target.is_empty() {
                let Some(p) = lists
                    .iter_mut()
                    .find(|p| p["id"] == json!(target) && p["_owner"] == json!(uid))
                else {
                    return failed(70);
                };
                p["songCount"] = json!(ids.len());
                p["_songs"] = json!(ids);
                return ok(json!({}));
            }
            let id = format!("pl-{}", lists.len() + 1);
            let p = json!({"id":id,"name":get("name"),"owner":name,"songCount":ids.len(),"_owner":uid,"_songs":ids});
            lists.push(p.clone());
            ok(json!({"playlist":public(&p)}))
        }
        "deletePlaylist" => {
            let mut lists = nd.playlists.lock().await;
            let before = lists.len();
            lists.retain(|p| !(p["id"] == json!(get("id")) && p["_owner"] == json!(uid)));
            if lists.len() == before {
                failed(50)
            } else {
                ok(json!({}))
            }
        }
        "star" => {
            let songs = nd.songs.lock().await;
            if songs
                .iter()
                .any(|s| s["id"] == json!(get("id")) && visible(s))
            {
                nd.starred.lock().await.insert((uid, get("id")));
                ok(json!({}))
            } else {
                failed(70)
            }
        }
        "getStarred2" => {
            let starred = nd.starred.lock().await;
            let songs = nd.songs.lock().await;
            let list: Vec<Value> = songs
                .iter()
                .filter(|s| starred.contains(&(uid.clone(), s["id"].as_str().unwrap().to_owned())))
                .map(public)
                .collect();
            ok(json!({"starred2":{"song":list}}))
        }
        "startScan" if technical && nd.refuse_scans.load(Ordering::SeqCst) => failed(0),
        "startScan" if technical => {
            // Like Navidrome, the answer is the status when the scan starts, with the previous lastScan.
            let before = format!("scan-{}", nd.scans.load(Ordering::SeqCst));
            nd.scan().await;
            ok(json!({"scanStatus":{"scanning":true,"lastScan":before}}))
        }
        "getScanStatus" => ok(
            json!({"scanStatus":{"scanning":false,"lastScan":format!("scan-{}",nd.scans.load(Ordering::SeqCst))}}),
        ),
        "startScan" => failed(50),
        _ => failed(0),
    }
}

pub(crate) struct Lab {
    pub(crate) s: App,
    pub(crate) nd: Arc<Nd>,
    dir: TempDir,
}
impl Lab {
    pub(crate) async fn new(sources: Option<Value>) -> Self {
        Self::new_with(sources, |_| ()).await
    }
    pub(crate) async fn new_with(sources: Option<Value>, adjust: impl FnOnce(&mut Config)) -> Self {
        let dir = tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let music = base.join("music");
        for u in &USERS {
            fs::create_dir_all(music.join(u.id)).unwrap();
        }
        let keys = base.join("keys");
        fs::create_dir(&keys).unwrap();
        fs::write(keys.join("managed"), "").unwrap();
        fs::write(keys.join("navidrome-admin.password"), "fixture-admin").unwrap();
        let nd = Arc::new(Nd {
            music: music.clone(),
            ..Nd::default()
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let router = axum::Router::new().fallback(handle).with_state(nd.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let file = sources.map(|body| {
            let file = base.join("sources.json");
            fs::write(&file, body.to_string()).unwrap();
            file
        });
        let mut cfg = Config {
            data: base.join("data"),
            music,
            web: base.join("web"),
            access: AccessConfig {
                keys_dir: Some(keys),
                ..Default::default()
            },
            public_origin: Some("https://music.example".into()),
            navidrome_url: url,
            sources: SourcesConfig {
                file,
                youtube: vec!["stream".into()],
                allow_http: true,
                free_reserve: 0,
            },
            helper: {
                let mut helper =
                    crate::helper::tests::config(crate::helper::Mode::Idle, &base.join("helper"));
                helper
                    .env
                    .push(("REQUIEM_HELPER_FAKE_MUSIC".into(), "1".into()));
                helper
            },
            ..Config::default()
        };
        adjust(&mut cfg);
        let s = Server::open(cfg).await.unwrap();
        s.store
            .facts
            .write(|c| {
                for (i, u) in USERS.iter().enumerate() {
                    c.execute(
                        "INSERT INTO accounts VALUES(?,?,?,'user','active',0,0)",
                        params![i as i64 + 1, u.id, u.name],
                    )?;
                    c.execute(
                        "INSERT INTO libraries VALUES(?,?,?,1)",
                        params![i as i64 + 1, u.library, u.name],
                    )?;
                    c.execute(
                        "INSERT INTO account_libraries VALUES(?,?,'owner')",
                        params![i as i64 + 1, i as i64 + 1],
                    )?;
                }
                Ok(())
            })
            .unwrap()
            .await
            .unwrap();
        Self { s, nd, dir }
    }
    pub(crate) fn music(&self) -> std::path::PathBuf {
        self.dir.path().canonicalize().unwrap().join("music")
    }
    pub(crate) async fn song(&self, id: &str, lib: i64, title: &str, artist: &str) {
        self.nd.songs.lock().await.push(
            json!({"id":id,"title":title,"artist":artist,"album":"Costa",
            "_lib":lib,"_path":format!("{artist}/{title}.mp3")}),
        );
    }
    pub(crate) async fn call(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<Value>,
        extra: &[(&str, &str)],
    ) -> (u16, HeaderMap, Bytes) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("x-session-id", token);
        for (k, v) in extra {
            req = req.header(*k, *v);
        }
        let req = match body {
            Some(b) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let response = self.s.router().oneshot(req).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        (parts.status.as_u16(), parts.headers, bytes)
    }
    pub(crate) async fn json(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let (status, _, bytes) = self.call(method, path, token, body, &[]).await;
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
    pub(crate) async fn login(&self, name: &str) -> String {
        let req = Request::post("/api/login")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"username":name,"password":PASSWORD}).to_string(),
            ))
            .unwrap();
        let response = self.s.router().oneshot(req).await.unwrap();
        assert_eq!(response.status(), 200);
        let body: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        body["sessionId"].as_str().unwrap().to_owned()
    }
    pub(crate) async fn calls(&self, verb: &str) -> Vec<(String, Vec<(String, String)>)> {
        self.nd
            .calls
            .lock()
            .await
            .iter()
            .filter(|c| c.0 == verb)
            .map(|c| (c.1.clone(), c.2.clone()))
            .collect()
    }
}

#[tokio::test]
async fn proxy_keeps_parameters_replaces_credentials_and_confines_each_account() {
    let lab = Lab::new(None).await;
    lab.song("s-a1", 1, "Brisa", "Faro Sur").await;
    lab.song("s-a2", 1, "Marea", "Faro Sur").await;
    lab.song("s-b1", 2, "Niebla", "Niebla y Sal").await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let (status, v) = lab.json(Method::GET, "/api/library/createPlaylist?name=Mix&songId=s-a2&songId=s-a1&u=bruno&p=x&T=bad&Session=z", &ana, None).await;
    assert_eq!(
        (status, &v["subsonic-response"]["status"]),
        (200, &json!("ok"))
    );
    let (who, params) = lab.calls("createPlaylist").await.pop().unwrap();
    assert_eq!(who, "u-ana");
    assert_eq!(
        params,
        vec![
            ("name".into(), "Mix".into()),
            ("songId".into(), "s-a2".into()),
            ("songId".into(), "s-a1".into())
        ]
    );
    // The suffix reaches Navidrome as sent; Navidrome's own confinement answers for others' songs.
    assert_eq!(
        lab.json(Method::GET, "/api/library/getSong.view?id=s-a1", &ana, None)
            .await
            .1["subsonic-response"]["song"]["title"],
        "Brisa"
    );
    let (status, v) = lab
        .json(Method::GET, "/api/library/star?id=s-a1", &bruno, None)
        .await;
    assert_eq!(
        (status, v["subsonic-response"]["error"]["code"].as_i64()),
        (200, Some(70))
    );
    assert_eq!(
        lab.json(Method::GET, "/api/library/star?id=s-b1", &bruno, None)
            .await
            .0,
        200
    );
    let starred = lab
        .json(Method::GET, "/api/library/getStarred2", &ana, None)
        .await
        .1;
    assert_eq!(starred["subsonic-response"]["starred2"]["song"], json!([]));
    for (path, status) in [
        ("/api/library/stream?id=s-a1", 400),
        ("/api/library/download.view?id=s-a1", 400),
        ("/api/library/getUsers", 400),
        ("/api/library/startScan", 400),
        ("/api/library/a/b", 400),
        ("/api/library/1getSong", 400),
    ] {
        assert_eq!(
            lab.call(Method::GET, path, &ana, None, &[]).await.0,
            status,
            "{path}"
        );
    }
    assert_eq!(
        lab.call(
            Method::GET,
            "/api/library/getSong?id=s-a1",
            "nope",
            None,
            &[]
        )
        .await
        .0,
        401
    );
    // An answer that is not JSON keeps the API's private caching.
    let (_, headers, _) = lab
        .call(Method::GET, "/api/library/getAlbumList2", &ana, None, &[])
        .await;
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(lab.s.library.playlists.len(), 0);
}

#[tokio::test]
async fn covers_stream_with_validators_and_their_own_caching() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    let (status, headers, body) = lab
        .call(
            Method::GET,
            "/api/library/getCoverArt?id=al-1_ab12&size=512",
            &ana,
            None,
            &[],
        )
        .await;
    assert_eq!((status, &body[..]), (200, &b"cover:al-1_ab12"[..]));
    assert_eq!(
        headers[header::CACHE_CONTROL],
        "private, max-age=31536000, immutable"
    );
    assert_eq!(headers[header::ETAG], "\"etag-al-1_ab12\"");
    let (status, headers, _) = lab
        .call(
            Method::GET,
            "/api/library/getCoverArt.view?id=mf-7",
            &ana,
            None,
            &[("if-none-match", "\"etag-mf-7\"")],
        )
        .await;
    assert_eq!(status, 304);
    assert_eq!(headers[header::CACHE_CONTROL], "private, max-age=604800");
    assert_eq!(headers[header::CONTENT_SECURITY_POLICY], crate::CSP);
}

#[tokio::test]
async fn personal_playlist_covers_follow_playlist_visibility() {
    let lab = Lab::new(None).await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    lab.json(
        Method::GET,
        "/api/library/createPlaylist?name=Mia",
        &ana,
        None,
    )
    .await;
    let token = [7u8; 32];
    lab.s
        .store
        .facts
        .write(move |c| {
            c.execute(
                "INSERT INTO playlist_covers VALUES('local','pl-1',1,?,X'FFD8FF')",
                [&token[..]],
            )?;
            Ok(())
        })
        .unwrap()
        .await
        .unwrap();
    let name = proxy::cover_name(&token);
    let lists = lab
        .json(Method::GET, "/api/library/getPlaylists", &ana, None)
        .await
        .1;
    assert_eq!(
        lists["subsonic-response"]["playlists"]["playlist"][0]["coverArt"],
        json!(name)
    );
    let path = format!("/api/library/getCoverArt?id={name}");
    assert_eq!(lab.call(Method::GET, &path, &bruno, None, &[]).await.0, 404);
    let (status, headers, body) = lab.call(Method::GET, &path, &ana, None, &[]).await;
    assert_eq!((status, &body[..]), (200, &[0xFF, 0xD8, 0xFF][..]));
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(
        lab.call(
            Method::GET,
            "/api/library/getCoverArt?id=requiem-art-zz",
            &ana,
            None,
            &[]
        )
        .await
        .0,
        404
    );
    assert_eq!(
        lab.json(
            Method::GET,
            "/api/library/deletePlaylist?id=pl-1",
            &ana,
            None
        )
        .await
        .0,
        200
    );
    assert_eq!(lab.call(Method::GET, &path, &ana, None, &[]).await.0, 404);
    let left = lab
        .s
        .store
        .facts
        .read(|c| {
            Ok(
                c.query_row("SELECT count(*) FROM playlist_covers", [], |r| {
                    r.get::<_, i64>(0)
                })?,
            )
        })
        .unwrap()
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn album_lists_name_the_default_album_only_when_asked() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    let (_, _, plain) = lab
        .call(
            Method::GET,
            "/api/library/getAlbumList2?type=newest",
            &ana,
            None,
            &[],
        )
        .await;
    let plain: Value = serde_json::from_slice(&plain).unwrap();
    assert!(
        plain["subsonic-response"]["albumList2"]
            .get("defaultAlbum")
            .is_none()
    );
    let (_, _, grouped) = lab
        .call(
            Method::GET,
            "/api/library/getAlbumList2?type=newest",
            &ana,
            None,
            &[("x-requiem-albums", "1")],
        )
        .await;
    let grouped: Value = serde_json::from_slice(&grouped).unwrap();
    assert_eq!(
        grouped["subsonic-response"]["albumList2"]["defaultAlbum"],
        "Singles"
    );
}

/// A new account sees «no artists yet», not an error, whatever other accounts have.
#[tokio::test]
async fn an_empty_library_has_no_artists() {
    let lab = Lab::new(None).await;
    lab.song("s-9", 2, "Ajena", "Bruma Clara").await;
    let ana = lab.login("ana").await;
    let list = async || {
        let path = "/api/library/requiemArtists";
        let (status, body) = lab.json(Method::GET, path, &ana, None).await;
        let artists = &body["subsonic-response"]["artists"]["index"][0]["artist"];
        (status, artists.as_array().map_or(0, Vec::len))
    };
    assert_eq!(list().await, (200, 0));
}

#[tokio::test]
async fn artist_index_gives_each_performer_their_page() {
    let lab = Lab::new(None).await;
    lab.song("s-1", 1, "Bajamar", "Lúa Norte").await;
    lab.song("s-2", 1, "Lisboa", "Vera Solano").await;
    lab.song("s-3", 1, "Volver despacio", "Lúa Norte, Vera Solano")
        .await;
    lab.song("s-4", 1, "Obertura", "Trío Uno, Dos & Tres").await;
    lab.song("s-9", 2, "Ajena", "Bruma Clara").await;
    let ana = lab.login("ana").await;
    let index = lab
        .json(Method::GET, "/api/library/requiemArtists", &ana, None)
        .await
        .1;
    let artists = index["subsonic-response"]["artists"]["index"][0]["artist"]
        .as_array()
        .unwrap()
        .clone();
    let names: Vec<&str> = artists
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"Lúa Norte") && names.contains(&"Vera Solano"));
    assert!(
        names.contains(&"Trío Uno, Dos & Tres"),
        "an unknown comma is one name: {names:?}"
    );
    assert!(!names.contains(&"Lúa Norte, Vera Solano") && !names.contains(&"Bruma Clara"));
    let vera = artists.iter().find(|a| a["name"] == "Vera Solano").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let page = lab
        .json(
            Method::GET,
            &format!("/api/library/requiemArtist?id={vera}"),
            &ana,
            None,
        )
        .await
        .1;
    let titles: Vec<&str> = page["subsonic-response"]["artist"]["song"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Lisboa", "Volver despacio"]);
    assert_eq!(
        page["subsonic-response"]["artist"]["album"][0]["id"],
        "al-1"
    );
    let (status, v) = lab
        .json(
            Method::GET,
            "/api/library/requiemArtist?id=credit-none",
            &ana,
            None,
        )
        .await;
    assert_eq!(
        (status, v["detail"].as_str()),
        (404, Some("artist not found"))
    );
    // Built once and cached per account: a second page does not walk the library again.
    let walks = lab.calls("search3").await.len();
    lab.json(Method::GET, "/api/library/requiemArtists", &ana, None)
        .await;
    assert_eq!(lab.calls("search3").await.len(), walks);
    assert_eq!(lab.s.library.artists.len(), 1);
}

/// Whoever performs on somebody else's album has their own page with that song (#51), but not who
/// only wrote it: yt-dlp lists them by their legal names.
#[test]
fn whoever_performs_on_anothers_album_has_a_page() {
    let named = |names: &[&str]| {
        let list = names.iter();
        list.map(|n| json!({"id": format!("ar-{n}"), "name": n}))
            .collect::<Vec<_>>()
    };
    let song = |id: &str, title: &str, artist: &str, artists: &[&str], owner: &str| {
        let owner = named(&[owner]);
        let song = json!({"id": id, "title": title, "artist": artist, "artists": named(artists),
                          "albumArtists": owner});
        serde_json::value::to_raw_value(&song).unwrap()
    };
    let all = ["Faro Sur", "Nube Gris", "Roto"];
    let songs = vec![
        song("s-1", "Tres", "Faro Sur, Nube Gris, Roto", &all, "Faro Sur"),
        song(
            "s-2",
            "Luz (feat. Mar & Sal Fina)",
            "Faro Sur",
            &["Faro Sur", "Mar", "Sal Fina", "Marta Soto Ruiz"],
            "Faro Sur",
        ),
        song("s-3", "Suelta", "Isla", &["Isla"], "Various Artists"),
        // An old file with one joined name, of an album by one of them.
        song(
            "s-4",
            "Vieja",
            "Eco Alto, Roto",
            &["Eco Alto, Roto"],
            "Eco Alto",
        ),
        // One artist with a comma in the name.
        song(
            "s-5",
            "Suya",
            "Trío Uno, Dos & Tres",
            &["Trío Uno, Dos & Tres"],
            "Trío Uno, Dos & Tres",
        ),
    ];
    let mut listed = named(&[
        "Faro Sur",
        "Various Artists",
        "Eco Alto",
        "Trío Uno, Dos & Tres",
    ]);
    for artist in &mut listed {
        artist["albumCount"] = json!(1);
    }
    let index = super::artists::artist_index(listed, songs, &HashMap::new(), Default::default());
    let found: Vec<(String, bool, usize)> = index.summary();
    let expected = [
        ("Faro Sur", false, 2),
        ("Nube Gris", true, 1),
        ("Roto", true, 2),
        ("Mar", true, 1),
        ("Sal Fina", true, 1),
        ("Various Artists", false, 1),
        ("Isla", false, 1),
        ("Eco Alto", false, 1),
        ("Trío Uno, Dos & Tres", false, 1),
    ];
    let expected = expected.map(|(name, songs, positions)| (name.to_owned(), songs, positions));
    assert_eq!(found, expected);
}

/// «A & B» is two artists when a song credits each one and nobody signs with the whole name (#97).
#[test]
fn a_joint_album_artist_is_its_people_and_a_duo_is_one() {
    let named = |names: &[&str]| -> Vec<Value> {
        let list = names.iter();
        list.map(|n| json!({"id": format!("ar-{n}"), "name": n}))
            .collect()
    };
    let song = |id: &str, artist: &str, artists: &[&str], owner: &str| {
        let song = json!({"id": id, "title": format!("Tema {id}"), "artist": artist,
            "artists": named(artists), "albumArtists": named(&[owner])});
        serde_json::value::to_raw_value(&song).unwrap()
    };
    let songs = vec![
        // The joint album of the issue: one song with a guest, and another without a list.
        song(
            "s-1",
            "Mar, Viento, Faro",
            &["Mar", "Viento", "Faro"],
            "Mar & Viento",
        ),
        song("s-2", "Mar, Viento", &["Mar, Viento"], "Mar & Viento"),
        song("s-3", "Mar", &["Mar"], "Mar"),
        // A duo, with a song that credits its two members.
        song("s-4", "Sol y Sal", &["Sol y Sal"], "Sol y Sal"),
        song("s-5", "Sol, Sal", &["Sol", "Sal"], "Sol y Sal"),
        song("s-6", "Sol y Sal", &["Sol", "Sal"], "Sol y Sal"),
        // A duo only YouTube Music tells, by its page.
        song("s-7", "Luz, Nube", &["Luz", "Nube"], "Luz & Nube"),
        // In doubt: signed with the whole name, or nobody credits them apart.
        song("s-8", "Roca & Río", &["Roca & Río"], "Roca & Río"),
        song("s-9", "Roca, Río", &["Roca", "Río"], "Roca & Río"),
        song("s-10", "Eco", &["Eco"], "Eco & Bruma"),
        // «feat.» is never part of a name.
        song(
            "s-11",
            "Nasta feat Louk",
            &["Nasta feat Louk"],
            "Nasta feat Louk",
        ),
        song("s-12", "Uno, Dos", &["Uno", "Dos"], "Uno x Dos"),
    ];
    let albums = [
        "Mar & Viento",
        "Mar",
        "Sol y Sal",
        "Luz & Nube",
        "Roca & Río",
        "Eco & Bruma",
        "Nasta feat Louk",
        "Uno x Dos",
    ];
    let mut listed = named(&albums);
    for artist in &mut listed {
        artist["albumCount"] = json!(1);
    }
    let duos = ["luz & nube".to_owned()].into();
    let index = super::artists::artist_index(listed, songs, &HashMap::new(), duos);
    let found = index.summary();
    let expected = [
        ("Mar", false, 3),
        ("Viento", false, 2),
        ("Faro", true, 1),
        ("Sol y Sal", false, 3),
        ("Sol", false, 2),
        ("Sal", true, 2),
        ("Luz & Nube", false, 1),
        ("Luz", false, 1),
        ("Nube", true, 1),
        ("Roca & Río", false, 2),
        ("Roca", false, 1),
        ("Río", true, 1),
        ("Eco & Bruma", false, 1),
        ("Eco", false, 1),
        ("Nasta", false, 1),
        ("Louk", false, 1),
        ("Uno", false, 1),
        ("Dos", false, 1),
    ];
    let expected = expected.map(|(name, guest, songs)| (name.to_owned(), guest, songs));
    assert_eq!(found, expected);
    // A link to the joint name still opens its page, and its album is of both.
    assert_eq!(index.count_of("ar-Mar & Viento"), 2);
    assert_eq!(index.key_of("ar-Mar & Viento"), "mar & viento");
    assert_eq!(
        index.albums_of("ar-Mar"),
        (2, vec!["ar-Mar & Viento".to_owned()])
    );
    assert_eq!(
        index.albums_of("ar-Viento"),
        (1, vec!["ar-Mar & Viento".to_owned()])
    );
    assert_eq!(index.albums_of("ar-Faro"), (0, vec![]));
    assert_eq!(index.albums_of("ar-Sol y Sal"), (1, vec![]));
}

/// The album of two people is on the page of each one, and its old link still opens (#97).
#[tokio::test]
async fn a_joint_album_is_on_the_page_of_each_artist() {
    let lab = Lab::new(None).await;
    for (id, artist, owner, album) in [
        ("s-1", "Mar, Viento", "Mar & Viento", "al-7"),
        ("s-2", "Mar", "Mar", "al-8"),
        ("s-3", "Viento", "Viento", "al-9"),
    ] {
        lab.nd.songs.lock().await.push(
            json!({"id": id, "title": format!("Tema {id}"), "artist": artist, "albumId": album,
            "displayAlbumArtist": owner, "_lib": 1, "_path": format!("{id}.mp3"),
            "albumArtists": [{"id": format!("ar-{}", loose(owner)), "name": owner}]}),
        );
    }
    let ana = lab.login("ana").await;
    let page = async |path: String| lab.json(Method::GET, &path, &ana, None).await;
    let (_, list) = page("/api/library/requiemArtists".into()).await;
    let list = list["subsonic-response"]["artists"]["index"][0]["artist"].clone();
    let names = list.as_array().unwrap().iter().map(|a| a["name"].as_str());
    let names: Vec<&str> = names.map(Option::unwrap).collect();
    assert!(
        names.contains(&"Mar") && names.contains(&"Viento"),
        "{names:?}"
    );
    assert!(!names.contains(&"Mar & Viento"), "{names:?}");
    let joint = format!("ar-{}", loose("Mar & Viento"));
    let joint = joint.replace(' ', "%20").replace('&', "%26");
    let ids = |list: &Value| -> Vec<String> {
        let list = list.as_array().into_iter().flatten();
        list.map(|one| one["id"].as_str().unwrap().to_owned())
            .collect()
    };
    for (id, songs, albums) in [
        ("ar-mar", vec!["s-1", "s-2"], vec!["al-8", "al-7"]),
        ("ar-viento", vec!["s-1", "s-3"], vec!["al-9", "al-7"]),
        (joint.as_str(), vec!["s-1"], vec!["al-7"]),
    ] {
        let (status, body) = page(format!("/api/library/requiemArtist?id={id}")).await;
        let artist = &body["subsonic-response"]["artist"];
        assert_eq!(status, 200, "{id}");
        assert_eq!(ids(&artist["song"]), songs, "{id}");
        assert_eq!(ids(&artist["album"]), albums, "{id}");
    }
}

/// A browser sends a request again by itself when the connection breaks before the answer.
#[tokio::test]
async fn the_same_attempt_makes_one_playlist() {
    let lab = Lab::new(None).await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let make = async |who: &str, attempt: &str| {
        let path = format!("/api/library/createPlaylist?name=Verano&requiemAttempt={attempt}");
        let (status, body) = lab.json(Method::GET, &path, who, None).await;
        let id = &body["subsonic-response"]["playlist"]["id"];
        (status, id.as_str().map(str::to_owned))
    };
    let (one, two) = (
        "11111111-1111-4111-8111-111111111111",
        "22222222-2222-4222-8222-222222222222",
    );
    let (first, again) = tokio::join!(make(&ana, one), make(&ana, one));
    assert_eq!(first.0, 200);
    assert!(first.1.is_some());
    assert_eq!(first, again);
    let others = [make(&ana, two).await, make(&bruno, one).await];
    assert!(others.iter().all(|other| other.0 == 200 && *other != first));
    assert_eq!(lab.calls("createPlaylist").await.len(), 3);
    assert_eq!(make(&ana, "one").await.0, 422);
}

#[tokio::test]
async fn revoking_a_session_during_a_request_serves_nothing_new() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    let gate = Arc::new(Notify::new());
    *lab.nd.gate.lock().await = Some(gate.clone());
    let pending = {
        let s = lab.s.clone();
        let ana = ana.clone();
        tokio::spawn(async move {
            let req = Request::get("/api/library/getAlbum?id=al-1")
                .header("x-session-id", ana)
                .body(Body::empty())
                .unwrap();
            let r = s.router().oneshot(req).await.unwrap();
            (
                r.status(),
                r.into_body().collect().await.unwrap().to_bytes(),
            )
        })
    };
    lab.nd.entered.notified().await;
    lab.s
        .store
        .facts
        .write(|c| Ok(c.execute("DELETE FROM sessions", [])?))
        .unwrap()
        .await
        .unwrap();
    gate.notify_one();
    let (status, body) = pending.await.unwrap();
    assert_eq!(status, 401);
    assert!(!String::from_utf8_lossy(&body).contains("Costa"));
}

#[tokio::test]
async fn external_preferences_are_private_and_keep_each_report() {
    let lab = Lab::new(None).await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let track = |title: &str| json!({"source":"youtube","source_id":"yt-ref-0009","title":title,"artist":"Ola Lenta","duration":180});
    let (status, saved) = lab
        .json(
            Method::PUT,
            "/api/track-preferences",
            &ana,
            Some(json!({"track":track("Lejos"),"favorite":true,"rating":5})),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        saved,
        json!({"favorite":true,"rating":5,"track":{"album":"","artist":"Ola Lenta","artist_mbids":[],"duration":180.0,
        "isrc":null,"recording_mbid":null,"source":"youtube","source_id":"yt-ref-0009","title":"Lejos"}})
    );
    // Bruno names the same video differently: his favourite shows his report, Ana's keeps hers.
    lab.json(
        Method::PUT,
        "/api/track-preferences",
        &bruno,
        Some(json!({"track":track("Otro nombre"),"rating":2})),
    )
    .await;
    let mine = lab
        .json(Method::GET, "/api/track-preferences", &ana, None)
        .await
        .1;
    assert_eq!(mine["items"].as_array().unwrap().len(), 1);
    assert_eq!(mine["items"][0]["track"]["title"], "Lejos");
    let his = lab
        .json(Method::GET, "/api/track-preferences", &bruno, None)
        .await
        .1;
    assert_eq!(
        (
            his["items"][0]["track"]["title"].as_str(),
            his["items"][0]["favorite"].as_bool()
        ),
        (Some("Otro nombre"), Some(false))
    );
    let (status, v) = lab.json(Method::PUT, "/api/track-preferences", &ana, Some(json!({"track":{"source":"navidrome","source_id":"s-b1","title":"Niebla","artist":"N"},"favorite":true}))).await;
    assert_eq!(
        (status, v["detail"].as_str()),
        (400, Some("use native library favorites and rating"))
    );
    for bad in [
        json!({"track":track("x"),"rating":6}),
        json!({"track":{"source":"youtube"}}),
        json!({"track":track(""),"favorite":true}),
    ] {
        assert_eq!(
            lab.json(Method::PUT, "/api/track-preferences", &ana, Some(bad))
                .await
                .0,
            422
        );
    }
    lab.json(
        Method::PUT,
        "/api/track-preferences",
        &ana,
        Some(json!({"track":track("Lejos"),"favorite":false,"rating":0})),
    )
    .await;
    assert_eq!(
        lab.json(Method::GET, "/api/track-preferences", &ana, None)
            .await
            .1,
        json!({"items":[]})
    );
    assert_eq!(
        lab.json(Method::GET, "/api/track-preferences", &bruno, None)
            .await
            .1["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn preference_limit_refuses_new_tracks_but_updates_existing_ones() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    lab.s.store.facts.write(|c| {
        c.execute_batch("WITH RECURSIVE seq(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM seq WHERE x<5000)
            INSERT INTO tracks(id,source,source_id,title,artist_credit,first_seen_at_ms) SELECT x,'youtube','v'||x,'t','a',0 FROM seq;
            INSERT INTO track_reports(id,digest,source,source_id,title,artist_credit,album) VALUES(1,zeroblob(16),'youtube','v1','t','a','');
            INSERT INTO track_preferences SELECT 1,id,1,1,0,1 FROM tracks;")?;
        Ok(())
    }).unwrap().await.unwrap();
    let new = json!({"track":{"source":"youtube","source_id":"fresh","title":"t","artist":"a"},"favorite":true});
    let (status, v) = lab
        .json(Method::PUT, "/api/track-preferences", &ana, Some(new))
        .await;
    assert_eq!(
        (status, v["detail"].as_str()),
        (409, Some("preference storage limit reached"))
    );
    let old =
        json!({"track":{"source":"youtube","source_id":"v9","title":"t","artist":"a"},"rating":3});
    assert_eq!(
        lab.json(Method::PUT, "/api/track-preferences", &ana, Some(old))
            .await
            .0,
        200
    );
}

pub(crate) fn mp3(path: &Path, title: &str, artist: &str) {
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1",
            "-c:a",
            "libmp3lame",
        ])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
    let meta: crate::catalog::Track = serde_json::from_value(
        json!({"source":"authorized_http","source_id":"x","title":title,"artist":artist}),
    )
    .unwrap();
    sources::tag_mp3(path, &meta).unwrap();
}

#[tokio::test]
async fn removal_takes_only_unshared_songs_of_ones_own_library() {
    let lab = Lab::new(None).await;
    let music = lab.music();
    let store = music.join(files::STORE);
    fs::create_dir_all(&store).unwrap();
    fs::create_dir_all(music.join("u-ana/Faro Sur")).unwrap();
    fs::create_dir_all(music.join("u-bruno/Faro Sur")).unwrap();
    mp3(&store.join("http-shared.mp3"), "Compartida", "Faro Sur");
    mp3(&store.join("http-own.mp3"), "Brisa", "Faro Sur");
    fs::hard_link(
        store.join("http-shared.mp3"),
        music.join("u-ana/Faro Sur/Compartida.mp3"),
    )
    .unwrap();
    fs::hard_link(
        store.join("http-shared.mp3"),
        music.join("u-bruno/Faro Sur/Compartida.mp3"),
    )
    .unwrap();
    fs::hard_link(
        store.join("http-own.mp3"),
        music.join("u-ana/Faro Sur/Brisa.mp3"),
    )
    .unwrap();
    lab.nd.scan().await;
    let songs = lab.nd.songs.lock().await.clone();
    let id = |lib: i64, title: &str| {
        songs
            .iter()
            .find(|s| s["_lib"] == json!(lib) && s["title"] == json!(title))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let (status, v) = lab
        .json(
            Method::DELETE,
            &format!("/api/track/{}", id(1, "Compartida")),
            &ana,
            None,
        )
        .await;
    assert_eq!(
        (status, v["detail"].as_str()),
        (
            423,
            Some("another library has this song too; shared songs cannot be removed yet")
        )
    );
    assert!(music.join("u-ana/Faro Sur/Compartida.mp3").exists());
    assert_eq!(
        lab.json(
            Method::DELETE,
            &format!("/api/track/{}", id(1, "Brisa")),
            &bruno,
            None
        )
        .await
        .0,
        404
    );
    let (status, v) = lab
        .json(
            Method::DELETE,
            &format!("/api/track/{}", id(1, "Brisa")),
            &ana,
            None,
        )
        .await;
    assert_eq!((status, v), (200, json!({"ok":true})));
    assert!(
        !music.join("u-ana/Faro Sur/Brisa.mp3").exists() && !store.join("http-own.mp3").exists()
    );
    let scans = lab.calls("startScan").await;
    assert_eq!(
        scans.last().unwrap(),
        &(
            "technical".to_owned(),
            vec![("target".to_owned(), "1:Faro Sur".to_owned())]
        )
    );
    assert!(
        !lab.nd
            .songs
            .lock()
            .await
            .iter()
            .any(|s| s["title"] == "Brisa")
    );
    // Bruno's copy is still shared with Ana's, so it stays too.
    assert_eq!(
        lab.json(
            Method::DELETE,
            &format!("/api/track/{}", id(2, "Compartida")),
            &bruno,
            None
        )
        .await
        .0,
        423
    );
}

#[tokio::test]
async fn rescan_reports_done_and_failures_with_their_reason() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    assert_eq!(
        lab.json(Method::POST, "/api/rescan", &ana, None).await,
        (200, json!({"status":"done"}))
    );
    assert_eq!(lab.calls("startScan").await[0].0, "technical");
    // A refusal is told apart from an unreachable Navidrome, whatever code Navidrome answers.
    let password = lab.dir.path().join("keys/navidrome-admin.password");
    fs::write(&password, "changed-elsewhere").unwrap();
    let (status, v) = lab.json(Method::POST, "/api/rescan", &ana, None).await;
    assert_eq!(
        (status, v["detail"].as_str()),
        (502, Some("Navidrome rechazó el escaneo."))
    );
    fs::write(&password, "fixture-admin").unwrap();
    lab.nd.refuse_scans.store(true, Ordering::SeqCst);
    let (status, v) = lab.json(Method::POST, "/api/rescan", &ana, None).await;
    assert_eq!(
        (status, v["detail"].as_str()),
        (502, Some("Navidrome rechazó el escaneo."))
    );
    lab.nd.refuse_scans.store(false, Ordering::SeqCst);
    lab.nd.down.store(true, Ordering::SeqCst);
    let (status, v) = lab.json(Method::POST, "/api/rescan", &ana, None).await;
    assert_eq!(
        (status, v["detail"].as_str()),
        (502, Some("No se pudo conectar con Navidrome."))
    );
}

#[tokio::test]
async fn an_authorised_source_is_saved_once_and_shared_between_libraries() {
    // The source: a plain HTTP server the administrator allowed, counting its downloads.
    let staged = tempdir().unwrap();
    let file = staged.path().join("source.mp3");
    mp3(&file, "ignored", "ignored");
    let audio = Bytes::from(fs::read(&file).unwrap());
    let hits = Arc::new(AtomicU64::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let served = (audio.clone(), hits.clone());
    let router = axum::Router::new().fallback(move || {
        let (audio, hits) = served.clone();
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            ([(header::CONTENT_TYPE, "audio/mpeg")], audio).into_response()
        }
    });
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let lab = Lab::new(Some(json!({
        "authorized_http:cc-1": {"authorization":"CC BY 4.0 (fixture)","stream":true,"persist":true,"cache":false,
            "url":format!("{origin}/a.mp3"),"metadata":{"artist":"Ola Lenta","title":"Remoto","album":"",
            "isrc":"ESA012600001"}},
        "authorized_http:no-persist": {"authorization":"x","stream":true,"url":format!("{origin}/b.mp3"),
            "metadata":{"artist":"B","title":"T"}}
    })))
    .await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let listed = lab.json(Method::GET, "/api/sources", &ana, None).await.1;
    assert_eq!(listed["tracks"].as_array().unwrap().len(), 2);
    assert_eq!(listed["tracks"][0]["isrc"], "ESA012600001");
    let caps = lab
        .json(
            Method::GET,
            "/api/sources/authorized_http/no-persist/capabilities",
            &ana,
            None,
        )
        .await
        .1;
    assert_eq!(
        caps,
        json!({"stream":true,"offline":false,"cache":false,"persist":false})
    );
    assert_eq!(
        lab.json(Method::POST, "/api/sources/no-persist/save", &ana, None)
            .await
            .0,
        403
    );
    let (status, v) = lab
        .json(Method::POST, "/api/sources/cc-1/save", &ana, None)
        .await;
    assert_eq!((status, v), (200, json!({"saved":true,"indexed":true})));
    let (status, v) = lab
        .json(Method::POST, "/api/sources/cc-1/save", &ana, None)
        .await;
    assert_eq!(status, 409, "{v}");
    let (status, v) = lab
        .json(Method::POST, "/api/sources/cc-1/save", &bruno, None)
        .await;
    assert_eq!((status, v), (200, json!({"saved":true,"indexed":true})));
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "the second library links the stored copy"
    );
    let music = lab.music();
    let stored = fs::read_dir(music.join(files::STORE))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect::<Vec<_>>();
    assert_eq!(stored.len(), 1);
    use std::os::unix::fs::MetadataExt;
    assert_eq!(fs::metadata(&stored[0]).unwrap().nlink(), 3);
    use id3::TagLike;
    let tag = id3::Tag::read_from_path(&stored[0]).unwrap();
    assert_eq!(
        (tag.title(), tag.album()),
        (Some("Remoto"), Some("Singles"))
    );
    let intents = lab
        .s
        .store
        .facts
        .read(|c| {
            Ok(
                c.query_row("SELECT count(*) FROM publication_intents", [], |r| {
                    r.get::<_, i64>(0)
                })?,
            )
        })
        .unwrap()
        .await
        .unwrap();
    assert_eq!(intents, 2);
    assert!(
        fs::read_dir(lab.dir.path().join("data/staging"))
            .unwrap()
            .next()
            .is_none(),
        "staging is cleaned"
    );
}
