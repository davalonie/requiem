//! The proof before activating: the same view of both sides, row by row. It reads the 0.X JSON on its
//! own, without the types of `rows.rs`, so a field lost there shows up here.
use super::{
    Result,
    people::{self, Owner, People},
    refuse,
    rows::{IN_FLIGHT, INTERRUPTED, ITEM, cover_token, list_ref, seconds},
    source::{Source, public_id},
};
use crate::{catalog::normalize_uuid, library::public_text};
use fernet::Fernet;
use rusqlite::{Connection, Row};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

/// Collection, account and key of each row, with a digest of what it says.
type View = BTreeMap<(&'static str, i64, String), [u8; 16]>;

fn write(v: &Value, out: &mut String) {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort();
            out.push('{');
            for key in keys {
                out.push_str(&json!(key).to_string());
                out.push(':');
                write(&map[key], out);
                out.push(',');
            }
            out.push('}');
        }
        Value::Array(list) => {
            out.push('[');
            for item in list {
                write(item, out);
                out.push(',');
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}
fn digest(v: &Value) -> [u8; 16] {
    let mut text = String::new();
    write(v, &mut text);
    Sha256::digest(text.as_bytes())[..16]
        .try_into()
        .unwrap_or_default()
}

fn parsed(r: &Row, column: &str) -> rusqlite::Result<Value> {
    let text: Option<String> = r.get(column)?;
    Ok(text
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null))
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn uuid(text: &str) -> String {
    normalize_uuid(text).unwrap_or_else(|| text.to_owned())
}
fn millis(v: &Value) -> Value {
    v.as_f64().map_or(Value::Null, |d| json!(seconds(d)))
}

/// A track of 0.X as its report must keep it.
fn track(t: &Value) -> Value {
    let id = |v: &Value| v.as_str().map(uuid);
    let artists: Vec<_> = t["artist_mbids"]
        .as_array()
        .into_iter()
        .flatten()
        .map(id)
        .collect();
    json!([
        t["source"],
        t["source_id"],
        t["title"],
        t["artist"],
        t["album"].as_str().unwrap_or(""),
        millis(&t["duration"]),
        t["isrc"],
        id(&t["recording_mbid"]),
        artists
    ])
}
/// The same from `track_reports`, joined as `alias`.
fn report_sql(alias: &str) -> String {
    format!(
        "json_array({alias}.source,{alias}.source_id,{alias}.title,{alias}.artist_credit,{alias}.album,
         {alias}.duration_ms,{alias}.isrc,{alias}.recording_mbid,json({alias}.artist_mbids))"
    )
}

struct Old<'a> {
    people: &'a People,
    /// Rows kept in `migration_issues`: they are not expected on the other side.
    aside: HashSet<(String, i64)>,
    view: View,
}
impl Old<'_> {
    /// Adds a table. An account's own rows win over those attached to it.
    fn table(
        &mut self,
        c: &Connection,
        (name, owner, order): (&str, &str, &str),
        mut f: impl FnMut(&Row) -> rusqlite::Result<(&'static str, String, Value)>,
    ) -> Result<()> {
        for (form, who) in self.people.ordered(c, name, owner)? {
            let Owner::Account(account) = who else {
                continue;
            };
            let mut q = c.prepare(&format!(
                "SELECT rowid AS \"rowid\",* FROM {name} WHERE {owner} IS ? ORDER BY {order}"
            ))?;
            let mut rows = q.query([&form])?;
            while let Some(r) = rows.next()? {
                if self.aside.contains(&(name.to_owned(), r.get("rowid")?)) {
                    continue;
                }
                let (collection, key, value) = f(r)?;
                self.view
                    .entry((collection, account, key))
                    .or_insert_with(|| digest(&value));
            }
        }
        Ok(())
    }
}

fn aside(dst: &Connection) -> Result<HashSet<(String, i64)>> {
    let mut q =
        dst.prepare("SELECT source_table,json_extract(row,'$.rowid') FROM migration_issues")?;
    let rows = q
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn old(src: &Source, dst: &Connection, people: &People, cipher: Option<&Fernet>) -> Result<View> {
    let mut old = Old {
        people,
        aside: aside(dst)?,
        view: View::new(),
    };
    let null = Value::Null;
    old.table(&src.music, ("play_events", "owner", "created,rowid"), |r| {
        let e = parsed(r, "payload")?;
        let resolved = parsed(r, "canonical")?;
        let resolved = resolved.get("track").map_or(Value::Null, track);
        let value = json!([
            e["started_at"].as_i64().map(|s| s * 1000),
            millis(&e["listened_seconds"]),
            r.get::<_, i64>("created")? * 1000,
            track(&e["track"]),
            resolved
        ]);
        Ok(("listens", uuid(&r.get::<_, String>("id")?), value))
    })?;
    old.table(&src.music, ("playlists", "owner", "updated,rowid"), |r| {
        let items = parsed(r, "items")?;
        let items: Vec<_> = items
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| json!([i["id"].as_str().map(uuid), track(&i["track"])]))
            .collect();
        let value = json!([
            r.get::<_, String>("name")?,
            r.get::<_, i64>("revision")?,
            r.get::<_, i64>("updated")? * 1000,
            items
        ]);
        Ok((
            "playlists",
            list_ref("mixed", &r.get::<_, String>("id")?),
            value,
        ))
    })?;
    old.table(&src.music, ("playlist_covers", "owner", "rowid"), |r| {
        let kind: String = r.get("kind")?;
        let token = cover_token(&r.get::<_, String>("token")?).map(|t| hex(&t));
        let image: Vec<u8> = r.get("image")?;
        let key = format!("{kind}/{}", list_ref(&kind, &r.get::<_, String>("id")?));
        Ok((
            "playlist covers",
            key,
            json!([token, hex(&Sha256::digest(&image))]),
        ))
    })?;
    old.table(
        &src.requiem,
        ("music_preferences", "owner", "updated_at,rowid"),
        |r| {
            let (key, p): (String, _) = (r.get("key")?, parsed(r, "payload")?);
            let updated = seconds(r.get("updated_at")?);
            Ok(match key.split_once(':') {
                Some(("track", id)) => {
                    let value = json!([
                        track(&p["track"]),
                        p["favorite"].as_bool().unwrap_or(false),
                        p["rating"].as_i64().unwrap_or(0),
                        updated
                    ]);
                    ("favourites", id.to_owned(), value)
                }
                Some(("recent", id)) => {
                    let (kind, id) = id.split_once(':').unwrap_or((id, ""));
                    let key = format!("{:020}/{kind}/{}", updated, list_ref(kind, id));
                    (
                        "recent playlists",
                        key,
                        json!([p["name"], p.get("coverArt").unwrap_or(&null)]),
                    )
                }
                _ => ("settings", key, json!([p, updated])),
            })
        },
    )?;
    old.table(
        &src.requiem,
        ("downloads", "username", "started_at,rowid"),
        |r| {
            let status: String = r.get("status")?;
            let running = IN_FLIGHT.contains(&status.as_str());
            let error: Option<String> = r.get("error")?;
            let error = if running {
                Some(INTERRUPTED.into())
            } else {
                error
            };
            let stopped = error.as_deref() == Some(INTERRUPTED);
            let file: Option<String> = r.get("file_path")?;
            // The end of the path: its beginning was the folder of the library.
            let file = file.filter(|f| !f.is_empty()).map(|f| {
                let parts: Vec<_> = f.rsplit('/').take(2).map(str::to_owned).collect();
                parts
            });
            let value = json!([
                if running { "error" } else { &status },
                error,
                r.get::<_, String>("video_id")?,
                r.get::<_, String>("title")?,
                r.get::<_, String>("artist")?,
                r.get::<_, Option<String>>("album")?.unwrap_or_default(),
                r.get::<_, Option<String>>("source")?
                    .unwrap_or("youtube_music".into()),
                file,
                r.get::<_, Option<i64>>("file_size_bytes")?,
                r.get::<_, i64>("started_at")? * 1000,
                if stopped {
                    None
                } else {
                    r.get::<_, Option<i64>>("completed_at")?.map(|s| s * 1000)
                }
            ]);
            Ok(("downloads", key(r, "id")?, value))
        },
    )?;
    old.table(
        &src.requiem,
        ("import_batches", "owner", "updated_at,rowid"),
        |r| {
            let b = parsed(r, "payload")?;
            let entries: Vec<_> = b["playlists"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| {
                    let kept = ["idle", "waiting"].contains(&e["state"].as_str().unwrap_or(""));
                    json!([
                        e["name"],
                        e["total"],
                        e.get("note").unwrap_or(&null),
                        e["existing"].as_bool().unwrap_or(false),
                        e["state"],
                        e.get("error").unwrap_or(&null),
                        e["importId"].as_str().map(|id| public_text(&public_id(id))),
                        if kept {
                            &e["playlist"]["tracks"]
                        } else {
                            &null
                        }
                    ])
                })
                .collect();
            let updated = seconds(r.get("updated_at")?);
            let value = json!([
                b["source"],
                b["status"],
                b.get("reason").unwrap_or(&null),
                updated,
                entries
            ]);
            Ok(("import batches", key(r, "id")?, value))
        },
    )?;
    old.table(
        &src.requiem,
        ("playlist_imports", "owner", "updated_at,rowid"),
        |r| {
            let p = parsed(r, "payload")?;
            let items: Vec<_> = p["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(position)
                .collect();
            let running = p["status"] == "running";
            let value = json!([
                p["name"],
                if running {
                    json!("paused")
                } else {
                    p["status"].clone()
                },
                if running {
                    json!("interrupted")
                } else {
                    p["phase"].clone()
                },
                p.get("error").unwrap_or(&null),
                p["revision"],
                p.get("playlist_id").unwrap_or(&null),
                p.get("playlist_base").cloned().unwrap_or(json!([])),
                p["create_intent"].as_bool().unwrap_or(false),
                p["source_url"].as_str().unwrap_or(""),
                p.get("source_info").cloned().unwrap_or(json!({})),
                p.get("timings").cloned().unwrap_or(json!({})),
                seconds(r.get("updated_at")?),
                items
            ]);
            Ok(("imports", key(r, "id")?, value))
        },
    )?;
    old.table(
        &src.requiem,
        ("manual_inbox", "owner", "updated_at,rowid"),
        |r| {
            let p = parsed(r, "payload")?;
            let library = p["libraryRoot"].as_str().and_then(|l| people.library_at(l));
            let value = json!([
                p["track"],
                p["originName"].as_str().unwrap_or(""),
                key(r, "origin_import_id")?,
                r.get::<_, i64>("origin_index")?,
                p["status"],
                p.get("songId").unwrap_or(&null),
                p.get("error").unwrap_or(&null),
                p.get("uploadMarker").unwrap_or(&null),
                library,
                r.get::<_, i64>("revision")?,
                seconds(r.get("updated_at")?)
            ]);
            Ok(("manual inbox", key(r, "id")?, value))
        },
    )?;
    if let Some(cipher) = cipher {
        old.table(&src.requiem, ("oidc_links", "user_id", "rowid"), |r| {
            let key = format!(
                "{} {}",
                r.get::<_, String>("issuer")?,
                r.get::<_, String>("subject")?
            );
            let plain = people::credential(cipher, &r.get::<_, String>("credential")?);
            Ok((
                "single sign-on links",
                key,
                json!(plain.map(|(plain, _)| hex(&plain))),
            ))
        })?;
    }
    // Only the twenty newest lists somebody played are kept, in 0.X too.
    let mut recent: BTreeMap<(i64, String), Vec<String>> = BTreeMap::new();
    for (collection, account, key) in old.view.keys() {
        if *collection == "recent playlists" {
            let list = key.split_once('/').map_or("", |k| k.1).to_owned();
            recent
                .entry((*account, list))
                .or_default()
                .push(key.clone());
        }
    }
    let mut newest: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for ((account, _), keys) in recent {
        newest
            .entry(account)
            .or_default()
            .extend(keys.into_iter().max());
    }
    for keys in newest.values_mut() {
        keys.sort_by(|a, b| b.cmp(a));
        keys.truncate(20);
    }
    old.view.retain(|(collection, account, key), _| {
        *collection != "recent playlists" || newest.get(account).is_some_and(|k| k.contains(key))
    });
    Ok(old.view)
}

fn key(r: &Row, column: &str) -> rusqlite::Result<String> {
    Ok(public_text(&public_id(&r.get::<_, String>(column)?)))
}

/// An import's position: its columns in 1.0, then everything else 0.X kept about it.
fn position(item: &Value) -> Value {
    let rest: Map<String, Value> = item
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| !ITEM.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    json!([
        item["track"],
        item["state"],
        item.get("song_id").unwrap_or(&Value::Null),
        item.get("outcome").unwrap_or(&Value::Null),
        item.get("reason").unwrap_or(&Value::Null),
        item["choice_revision"].as_i64().unwrap_or(0),
        item["review_order"].as_i64().unwrap_or(0),
        rest,
        item.get("candidates").cloned().unwrap_or(json!([]))
    ])
}

fn new(dst: &Connection, cipher: Option<&Fernet>) -> Result<View> {
    let mut view = View::new();
    // Each query gives the account, the key and the same array the 0.X side builds.
    let mut add = |collection: &'static str, sql: &str| -> Result<()> {
        let mut q = dst.prepare(sql)?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let value: Value = serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or(Value::Null);
            view.insert((collection, r.get(0)?, r.get(1)?), digest(&value));
        }
        Ok(())
    };
    let uuid = |column: &str| {
        let part = |from: u8, n: u8| format!("lower(substr(hex({column}),{from},{n}))");
        [
            part(1, 8),
            part(9, 4),
            part(13, 4),
            part(17, 4),
            part(21, 12),
        ]
        .join("||'-'||")
    };
    let (r, m) = (report_sql("r"), report_sql("m"));
    add(
        "listens",
        &format!(
            "SELECT l.account_id,{},json_array(l.played_at_ms,l.listened_ms,l.received_at_ms,{r},
             CASE WHEN m.id IS NULL THEN NULL ELSE {m} END)
             FROM listens l JOIN track_reports r ON r.id=l.report_id
             LEFT JOIN track_reports m ON m.id=l.resolved_report_id",
            uuid("l.event_id")
        ),
    )?;
    add(
        "playlists",
        &format!(
            "SELECT p.account_id,{},json_array(p.name,p.revision,p.updated_at_ms,json((
             SELECT json_group_array(json(item)) FROM (SELECT json_array({},{r}) AS item FROM playlist_entries e
             JOIN track_reports r ON r.id=e.report_id WHERE e.playlist_id=p.id ORDER BY e.position))))
             FROM playlists p",
            uuid("p.public_id"),
            uuid("e.entry_id")
        ),
    )?;
    add(
        "favourites",
        &format!(
            "SELECT p.account_id,t.source||':'||t.source_id,json_array({r},json(iif(p.favorite,'true','false')),
             p.rating,p.updated_at_ms) FROM track_preferences p JOIN tracks t ON t.id=p.track_id
             JOIN track_reports r ON r.id=p.report_id"
        ),
    )?;
    add(
        "recent playlists",
        "SELECT account_id,printf('%020d/%s/%s',played_at_ms,kind,ref),json_array(name,cover_art)
         FROM recent_playlists",
    )?;
    add(
        "settings",
        &format!(
            "SELECT account_id,key,json_array(json(value),updated_at_ms) FROM account_settings
             WHERE key<>'{}'",
            crate::home::WEEKLY_SETTING
        ),
    )?;
    add(
        "manual inbox",
        &format!(
            "SELECT i.account_id,{},json_array(json(i.source_track),i.origin_name,{},i.origin_position,
             iif(i.state='ready','saved',i.state),t.source_id,i.error,i.upload_marker,i.library_id,i.revision,
             i.updated_at_ms) FROM inbox_items i LEFT JOIN tracks t ON t.id=i.track_id",
            uuid("i.public_id"),
            uuid("i.origin_public")
        ),
    )?;
    add(
        "import batches",
        &format!(
            "SELECT j.account_id,{},json_array(b.source,iif(j.state='queued','preview',j.state),b.reason,
             j.updated_at_ms,json((SELECT json_group_array(json(item)) FROM (SELECT json_array(e.name,e.total,e.note,
             json(iif(e.existing,'true','false')),e.state,e.error,
             iif(e.import_public IS NULL,NULL,{}),json(coalesce(json_extract(e.playlist,'$.tracks'),'null'))) AS item
             FROM import_batch_playlists e WHERE e.job_id=j.id ORDER BY e.position))))
             FROM jobs j JOIN import_batches b ON b.job_id=j.id",
            uuid("j.public_id"),
            uuid("e.import_public")
        ),
    )?;
    let mut q = dst.prepare(&format!(
        "SELECT j.account_id,{},j.state,j.error,d.video_id,r.title,r.artist_credit,r.album,d.origin,d.file_path,
         d.file_size_bytes,j.created_at_ms,d.completed_at_ms
         FROM jobs j JOIN downloads d ON d.job_id=j.id JOIN track_reports r ON r.id=d.report_id",
        uuid("j.public_id")
    ))?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let error: Option<String> = r.get(3)?;
        let stopped = error.as_deref() == Some(INTERRUPTED);
        let file: Option<String> = r.get(9)?;
        let file = file.map(|f| f.rsplit('/').take(2).map(str::to_owned).collect::<Vec<_>>());
        let completed: Option<i64> = r.get(12)?;
        let value = json!([
            r.get::<_, String>(2)?,
            error,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
            r.get::<_, String>(8)?,
            file,
            r.get::<_, Option<i64>>(10)?,
            r.get::<_, i64>(11)?,
            // A download stopped by the conversion ends now: when is not compared.
            completed.filter(|_| !stopped)
        ]);
        view.insert(("downloads", r.get(0)?, r.get(1)?), digest(&value));
    }
    covers_and_links(dst, cipher, &mut view)?;
    imports(dst, &mut view)?;
    Ok(view)
}

fn covers_and_links(dst: &Connection, cipher: Option<&Fernet>, view: &mut View) -> Result<()> {
    let mut q =
        dst.prepare("SELECT account_id,kind||'/'||playlist_ref,token,image FROM playlist_covers")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let (token, image): (Vec<u8>, Vec<u8>) = (r.get(2)?, r.get(3)?);
        let value = json!([hex(&token), hex(&Sha256::digest(&image))]);
        view.insert(("playlist covers", r.get(0)?, r.get(1)?), digest(&value));
    }
    let Some(cipher) = cipher else {
        return Ok(());
    };
    let mut q = dst.prepare("SELECT account_id,issuer||' '||subject,credential FROM oidc_links")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let sealed = String::from_utf8(r.get(2)?).unwrap_or_default();
        let plain = people::credential(cipher, &sealed).map(|(plain, _)| hex(&plain));
        view.insert(
            ("single sign-on links", r.get(0)?, r.get(1)?),
            digest(&json!(plain)),
        );
    }
    Ok(())
}

fn imports(dst: &Connection, view: &mut View) -> Result<()> {
    let jobs: Vec<i64> = dst
        .prepare("SELECT job_id FROM imports ORDER BY job_id")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in jobs {
        let Some(job) = crate::library::imports::load_job(dst, id)? else {
            continue;
        };
        let items: Vec<_> =
            crate::library::imports::load_items(dst, id, crate::library::imports::Which::All)?
                .into_iter()
                .map(|i| {
                    json!([
                        i.track,
                        i.state,
                        i.song,
                        i.outcome,
                        i.reason,
                        i.revision,
                        i.review_order,
                        i.detail,
                        i.candidates
                    ])
                })
                .collect();
        let updated: i64 =
            dst.query_row("SELECT updated_at_ms FROM jobs WHERE id=?", [id], |r| {
                r.get(0)
            })?;
        let value = json!([
            job.name,
            job.state,
            job.phase,
            job.error,
            job.revision,
            job.playlist,
            job.playlist_base,
            job.create_intent,
            job.source_ref,
            job.source_info,
            job.timings,
            updated,
            items
        ]);
        view.insert(
            ("imports", job.account, public_text(&job.public)),
            digest(&value),
        );
    }
    Ok(())
}

/// Both sides say the same, account by account and row by row.
pub(super) fn compare(
    src: &Source,
    dst: &Connection,
    people: &People,
    cipher: Option<&Fernet>,
) -> Result<()> {
    let (expected, got) = (old(src, dst, people, cipher)?, new(dst, cipher)?);
    let mut wrong: BTreeMap<&str, (usize, String)> = BTreeMap::new();
    let mut note = |(collection, account, key): &(&'static str, i64, String), what: &str| {
        let entry = wrong
            .entry(collection)
            .or_insert_with(|| (0, format!("{key} of account {account} {what}")));
        entry.0 += 1;
    };
    for (key, value) in &expected {
        match got.get(key) {
            None => note(key, "is missing"),
            Some(other) if other != value => note(key, "is different"),
            Some(_) => {}
        }
    }
    for key in got.keys().filter(|k| !expected.contains_key(*k)) {
        note(key, "is not in 0.X");
    }
    if wrong.is_empty() {
        return Ok(());
    }
    let all: Vec<String> = wrong
        .iter()
        .map(|(collection, (n, first))| format!("{collection}: {n} rows (the first, {first})"))
        .collect();
    refuse(format!(
        "the converted data is not the same, which is a fault of this program: {}",
        all.join("; ")
    ))
}

/// The new file is whole and nothing blocks the server from starting with it.
pub(super) fn sound(dst: &Connection) -> Result<()> {
    let health: String = dst.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    if health != "ok" {
        return refuse(format!("the converted database is damaged: {health}"));
    }
    match requiem_store::migrate::activation_blockers(dst)? {
        (0, 0) => Ok(()),
        (issues, keys) => refuse(format!(
            "{issues} rows without a decision and {keys} broken references"
        )),
    }
}
