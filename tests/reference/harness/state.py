"""The logical state of an installation, independent of its tables (#74, #76).

0.X keeps history in music.db, sessions and preferences in requiem.db and part
of the account state in Navidrome. 1.0 will store them differently, so captures
compare this view instead of raw rows. A 1.0 adapter must produce the same
collections from its own schema; that mapping is the data map in DATA-MAP.md.
"""
from __future__ import annotations

import json
import sqlite3
import uuid
from pathlib import Path


def _rows(path: Path, query: str) -> list[sqlite3.Row]:
    if not path.exists():
        return []
    with sqlite3.connect(f"file:{path}?mode=ro", uri=True) as c:
        c.row_factory = sqlite3.Row
        try:
            return c.execute(query).fetchall()
        except sqlite3.OperationalError:
            return []


def logical(data_dir: Path, navidrome) -> dict:
    requiem, music = data_dir / "requiem.db", data_dir / "music.db"
    sessions: dict[str, int] = {}
    for r in _rows(requiem, "SELECT user_id, is_admin FROM sessions"):
        sessions[r["user_id"]] = sessions.get(r["user_id"], 0) + 1
    listens = []
    for r in _rows(music, "SELECT owner, id, payload FROM play_events"):
        event = json.loads(r["payload"])
        listens.append({"owner": r["owner"], "id": r["id"], "started_at": event["started_at"],
                        "listened_seconds": event["listened_seconds"],
                        "track": {"source": event["track"]["source"], "source_id": event["track"]["source_id"]}})
    playlists = []
    for r in _rows(music, "SELECT owner, id, name, revision, items FROM playlists"):
        playlists.append({"owner": r["owner"], "id": r["id"], "name": r["name"], "revision": r["revision"],
                          "items": [{"entry": i["id"], "source": i["track"]["source"],
                                     "source_id": i["track"]["source_id"]} for i in json.loads(r["items"])]})
    return {
        "accounts": [dict(r) for r in _rows(music, "SELECT username, user_id, role, state FROM accounts")],
        "sessions": [{"user_id": k, "count": v} for k, v in sorted(sessions.items(), key=lambda kv: str(kv[0]))],
        "oidc_links": [dict(r) for r in _rows(requiem, "SELECT issuer, subject, user_id FROM oidc_links")],
        # The 0.X column is named username but holds "nd:" + the Navidrome id (see DATA-MAP.md).
        "downloads": [dict(r) for r in _rows(requiem, "SELECT id, username AS owner, status, error, title "
                                                      "FROM downloads")],
        "preferences": [{"owner": r["owner"], "key": r["key"], "value": json.loads(r["payload"])}
                        for r in _rows(requiem, "SELECT owner, key, payload FROM music_preferences")],
        "listens": listens,
        "mixed_playlists": playlists,
        # An import's header: who owns it, its state and the playlist it fills (#85).
        "imports": [{"owner": r["owner"], "id": r["id"], "name": p["name"], "status": p["status"],
                     "total": p["total"], "playlist_id": p["playlist_id"]}
                    for r in _rows(requiem, "SELECT id, owner, payload FROM playlist_imports")
                    for p in [json.loads(r["payload"])]],
        # A song left out of an import, waiting for the person to supply it (#85).
        "manual_inbox": [{"owner": r["owner"], "origin_import_id": r["origin_import_id"],
                          "origin_index": r["origin_index"], "status": p["status"], "title": p["track"]["title"]}
                         for r in _rows(requiem, "SELECT owner, origin_import_id, origin_index, payload FROM manual_inbox")
                         for p in [json.loads(r["payload"])]],
        # A batch of playlists and what became of each (#85).
        "import_batches": [{"owner": r["owner"], "id": r["id"], "source": b["source"], "status": b["status"],
                            "reason": b.get("reason"),
                            "playlists": [{"name": e["name"], "total": e["total"], "state": e["state"],
                                           "import_id": e.get("importId")} for e in b["playlists"]]}
                           for r in _rows(requiem, "SELECT id, owner, payload FROM import_batches")
                           for b in [json.loads(r["payload"])]],
        "navidrome": navidrome.state(),
    }


# Collections the 1.0 world does not hold yet, by the issue that ports them. They stay empty in
# logical_v1 and the comparator reports them instead of comparing.
PENDING_V1: dict[str, str] = {}


def logical_v1(data_dir: Path, navidrome) -> dict:
    """The same view read from a 1.0 data folder (#76, #78). Collections whose routes are not ported
    yet stay empty: the comparator only checks the final state once no step is pending."""
    facts = data_dir / "requiem.db"
    sessions: dict[str, int] = {}
    for r in _rows(facts, "SELECT a.navidrome_user_id AS uid FROM sessions s JOIN accounts a ON a.id=s.account_id"):
        sessions[r["uid"]] = sessions.get(r["uid"], 0) + 1
    preferences = []
    for r in _rows(facts, "SELECT a.navidrome_user_id AS owner, p.favorite, p.rating, r.* FROM track_preferences p "
                          "JOIN accounts a ON a.id=p.account_id JOIN track_reports r ON r.id=p.report_id"):
        track = {"source": r["source"], "source_id": r["source_id"], "title": r["title"], "artist": r["artist_credit"],
                 "album": r["album"], "duration": None if r["duration_ms"] is None else r["duration_ms"] / 1000,
                 "isrc": r["isrc"], "recording_mbid": r["recording_mbid"], "artist_mbids": json.loads(r["artist_mbids"])}
        preferences.append({"owner": r["owner"], "key": f"track:{r['source']}:{r['source_id']}",
                            "value": {"track": track, "favorite": bool(r["favorite"]), "rating": r["rating"]}})
    # Recent playlists were preferences in 0.X: "recent:<kind>:<id>" with the entry as it was played.
    for r in _rows(facts, "SELECT a.navidrome_user_id AS owner, r.kind, r.ref, r.name, r.cover_art FROM recent_playlists r "
                          "JOIN accounts a ON a.id=r.account_id"):
        preferences.append({"owner": r["owner"], "key": f"recent:{r['kind']}:{r['ref']}",
                            "value": {"kind": r["kind"], "id": r["ref"], "name": r["name"], "coverArt": r["cover_art"]}})
    # Other preferences are account settings, under 0.X's key and with its value. 0.X kept the batch
    # import's Spotify application id under the "nd:" owner of its import tables.
    for r in _rows(facts, "SELECT a.navidrome_user_id AS owner, s.key, s.value FROM account_settings s "
                          "JOIN accounts a ON a.id=s.account_id"):
        owner = ("nd:" if r["key"] == "spotify_login_client_id" else "") + r["owner"]
        preferences.append({"owner": owner, "key": r["key"], "value": json.loads(r["value"])})
    playlists = []
    for r in _rows(facts, "SELECT p.id AS pk, a.navidrome_user_id AS owner, p.public_id, p.name, p.revision FROM playlists p "
                          "JOIN accounts a ON a.id=p.account_id"):
        items = [{"entry": str(uuid.UUID(bytes=e["entry_id"])), "source": e["source"], "source_id": e["source_id"]}
                 for e in _rows(facts, "SELECT e.entry_id, t.source, t.source_id FROM playlist_entries e "
                                       f"JOIN track_reports t ON t.id=e.report_id WHERE e.playlist_id={int(r['pk'])} "
                                       "ORDER BY e.position")]
        playlists.append({"owner": r["owner"], "id": str(uuid.UUID(bytes=r["public_id"])), "name": r["name"],
                          "revision": r["revision"], "items": items})
    return {
        "accounts": [dict(r) for r in _rows(facts, "SELECT username, navidrome_user_id AS user_id, role, state "
                                                   "FROM accounts")],
        "sessions": [{"user_id": k, "count": v} for k, v in sorted(sessions.items())],
        "oidc_links": [dict(r) for r in _rows(facts, "SELECT o.issuer, o.subject, a.navidrome_user_id AS user_id "
                                                     "FROM oidc_links o JOIN accounts a ON a.id=o.account_id")],
        # A download's status as 0.X named it: the job's state, or the step a running one is on.
        "downloads": [{"id": str(uuid.UUID(bytes=r["public_id"])), "owner": "nd:" + r["uid"],
                       "status": {"queued": "pending", "running": r["stage"] or "downloading"}.get(r["state"], r["state"]),
                       "error": r["error"], "title": r["title"]}
                      for r in _rows(facts, "SELECT j.public_id, a.navidrome_user_id AS uid, j.state, d.stage, j.error, "
                                            "t.title FROM downloads d JOIN jobs j ON j.id=d.job_id "
                                            "JOIN accounts a ON a.id=d.account_id "
                                            "LEFT JOIN track_reports t ON t.id=d.report_id ORDER BY j.id")],
        "preferences": preferences,
        "listens": [{"owner": r["owner"], "id": str(uuid.UUID(bytes=r["event_id"])), "started_at": r["played_at_ms"] // 1000,
                     "listened_seconds": r["listened_ms"] / 1000,
                     "track": {"source": r["source"], "source_id": r["source_id"]}}
                    for r in _rows(facts, "SELECT a.navidrome_user_id AS owner, l.event_id, l.played_at_ms, l.listened_ms, "
                                          "r.source, r.source_id FROM listens l JOIN accounts a ON a.id=l.account_id "
                                          "JOIN track_reports r ON r.id=l.report_id")],
        "mixed_playlists": playlists,
        "imports": [{"owner": "nd:" + r["uid"], "id": str(uuid.UUID(bytes=r["public_id"])), "name": r["source_name"],
                     "status": r["state"], "total": r["total"], "playlist_id": r["playlist_ref"]}
                    for r in _rows(facts, "SELECT j.public_id, a.navidrome_user_id AS uid, j.state, i.source_name, "
                                          "i.playlist_ref, (SELECT count(*) FROM import_positions p "
                                          "WHERE p.job_id=j.id) AS total FROM imports i JOIN jobs j ON j.id=i.job_id "
                                          "JOIN accounts a ON a.id=j.account_id ORDER BY j.id")],
        "manual_inbox": [{"owner": "nd:" + r["uid"], "origin_import_id": str(uuid.UUID(bytes=r["origin_public"])),
                          "origin_index": r["origin_position"], "status": "saved" if r["state"] == "ready" else "pending",
                          "title": json.loads(r["source_track"]).get("title")}
                         for r in _rows(facts, "SELECT a.navidrome_user_id AS uid, i.origin_public, i.origin_position, "
                                               "i.state, i.source_track FROM inbox_items i "
                                               "JOIN accounts a ON a.id=i.account_id WHERE i.state<>'discarded'")],
        "import_batches": [{"owner": "nd:" + r["uid"], "id": str(uuid.UUID(bytes=r["public_id"])), "source": r["source"],
                            "status": {"queued": "preview"}.get(r["state"], r["state"]), "reason": r["reason"],
                            "playlists": [{"name": e["name"], "total": e["total"], "state": e["state"],
                                           "import_id": None if e["import_public"] is None
                                           else str(uuid.UUID(bytes=e["import_public"]))}
                                          for e in _rows(facts, "SELECT name, total, state, import_public FROM "
                                                                f"import_batch_playlists WHERE job_id={int(r['id'])} "
                                                                "ORDER BY position")]}
                           for r in _rows(facts, "SELECT j.id, j.public_id, a.navidrome_user_id AS uid, j.state, "
                                                 "b.source, b.reason FROM import_batches b JOIN jobs j ON j.id=b.job_id "
                                                 "JOIN accounts a ON a.id=j.account_id ORDER BY j.id")],
        "navidrome": navidrome.state(),
    }


def _key(item) -> str:
    return json.dumps(item, sort_keys=True, ensure_ascii=False)


def canonical(snapshot: dict) -> dict:
    """Collections are sets: order rows so that storage order never shows up as a difference."""
    result = {}
    for name, items in snapshot.items():
        if isinstance(items, dict):
            result[name] = canonical(items)
        else:
            result[name] = sorted(items, key=_key)
    return result


def diff(before: dict, after: dict, prefix: str = "") -> dict:
    changes = {}
    for name in sorted(set(before) | set(after)):
        a, b = before.get(name, []), after.get(name, [])
        if isinstance(a, dict) or isinstance(b, dict):
            changes.update(diff(a or {}, b or {}, f"{prefix}{name}."))
            continue
        old, new = {_key(i) for i in a}, {_key(i) for i in b}
        if old != new:
            changes[prefix + name] = {"added": [json.loads(k) for k in sorted(new - old)],
                                      "removed": [json.loads(k) for k in sorted(old - new)]}
    return changes
