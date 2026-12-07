"""Requiem's own listening history (#22): plays are confirmed when saved, and the statistics, the ranking Aurral
reads and the days of the history come from it, per account and in the listener's time zone."""
import json
import time
from datetime import datetime
from uuid import uuid4
from zoneinfo import ZoneInfo

import pytest
from fastapi import FastAPI
from fastapi.testclient import TestClient

import db
import internal_main
from auth import get_current_session
from homelab import listening_stats, store
from routes import listening as listening_routes

MBID = "11111111-1111-4111-8111-111111111111"


@pytest.fixture
def lab(tmp_path, monkeypatch):
    monkeypatch.setattr(db, "DB_PATH", tmp_path / "requiem.db")
    monkeypatch.setattr(db, "require_active_session", lambda sess: None)
    store.init()
    config = tmp_path / "integrations.json"
    config.write_text(json.dumps({"users": {"alice": {"aurral_user_id": 1, "bridge_key": "a" * 43},
                                            "bob": {"aurral_user_id": 2, "bridge_key": "b" * 43}}}))
    monkeypatch.setenv("MUSIC_INTEGRATIONS_FILE", str(config))
    app = FastAPI()
    app.include_router(listening_routes.router)
    client = TestClient(app)
    client.as_user = lambda name: app.dependency_overrides.__setitem__(get_current_session, lambda: {"user_id": name})
    client.as_user("alice")
    return client


def play(artist, seconds=200, started=None, title="Song", **track):
    return {"id": str(uuid4()), "started_at": started or int(time.time()) - 600, "listened_seconds": seconds,
            "track": {"source": "authorized_http", "source_id": "fixture", "title": title, "artist": artist,
                      "duration": seconds, **track}}


def bridge(user_key, **params):
    return TestClient(internal_main.app).get(f"/history/{user_key * 43}/apis/web/v1/top/artists", params=params).json()


def test_two_accounts_same_track_same_second_keep_their_own_history_and_a_resend_counts_once(lab):
    same = play("Faro Sur", started=int(time.time()) - 900)
    for name, later in (("alice", "Bruma Clara"), ("bob", "Niebla y Sal")):
        lab.as_user(name)
        assert lab.post("/api/listening/events", json=same).json() == {"accepted": True, "duplicate": False}
        lab.post("/api/listening/events", json=play(later, 300))
    lab.as_user("alice")
    # The phone sends again an event the server already has (its answer was lost): still one play.
    assert lab.post("/api/listening/events", json=same).json()["duplicate"] is True
    for name, other in (("alice", "Bruma Clara"), ("bob", "Niebla y Sal")):
        lab.as_user(name)
        summary = lab.get("/api/listening/summary").json()
        assert (summary["count"], summary["seconds"]) == (2, 500)
        assert {a["name"] for a in summary["artists"]} == {"Faro Sur", other}


def test_ranking_for_aurral_orders_by_plays_not_minutes_and_is_private(lab):
    for _ in range(3):
        lab.post("/api/listening/events", json=play("Muchas Veces", 60))
    lab.post("/api/listening/events", json=play("Una Larga", 3000, started=int(time.time()) - 4000, title="Suite"))
    names = [(e["item"]["name"], e["item"]["listen_count"]) for e in bridge("a")["items"]]
    assert names == [("Muchas Veces", 3), ("Una Larga", 1)]
    assert bridge("b")["items"] == []
    # Paged as Aurral pages it.
    first, second = bridge("a", limit=1), bridge("a", limit=1, page=2)
    assert (first["has_next_page"], second["has_next_page"]) == (True, False)
    assert second["items"][0]["item"]["name"] == "Una Larga"


def test_shared_credit_counts_for_each_performer_and_carries_only_unambiguous_ids(lab):
    lab.post("/api/listening/events", json=play("Ana Lirio", artist_mbids=[MBID]))
    lab.post("/api/listening/events", json=play("Ana Lirio, Bruno Mar", title="Juntos"))
    lab.post("/api/listening/events", json=play("Bruno Mar feat. Carla Sur", title="Otra"))
    items = {e["item"]["name"]: e["item"] for e in bridge("a")["items"]}
    assert {name: item["listen_count"] for name, item in items.items()} == {"Ana Lirio": 2, "Bruno Mar": 2, "Carla Sur": 1}
    assert "Ana Lirio, Bruno Mar" not in items
    assert items["Ana Lirio"]["musicbrainz_id"] == MBID
    assert items["Bruno Mar"]["musicbrainz_id"] is None


def test_history_survives_a_restart(lab):
    lab.post("/api/listening/events", json=play("Faro Sur"))
    store.init()
    assert lab.get("/api/listening/summary").json()["count"] == 1


def _at(text, tz="Europe/Madrid"):
    return int(datetime.fromisoformat(text).replace(tzinfo=ZoneInfo(tz)).timestamp())


def _days(user, now, tz="Europe/Madrid"):
    data = listening_stats.summary(user, "month", now, listening_stats.zone(tz))
    return {p["date"]: p["seconds"] for p in data["series"] if p["seconds"]}, data


def _store(user, started, seconds=100):
    event = play("Faro Sur", seconds, started=started)
    with store.connection(write=True) as c:
        c.execute("INSERT INTO play_events(owner,id,payload,created) VALUES (?,?,?,?)",
                  (user, event["id"], json.dumps(event), started))


def test_days_weeks_and_months_follow_the_local_midnight(lab):
    # 15 January 23:50 and 16 January 00:30 in Madrid (22:50 and 23:30 UTC, both on the 15th in UTC).
    _store("alice", _at("2026-01-15T23:50:00"))
    _store("alice", _at("2026-01-16T00:30:00"))
    # The last day of January and the first of February, around local midnight.
    _store("alice", _at("2026-01-31T23:40:00"))
    _store("alice", _at("2026-02-01T00:20:00"))
    days, _ = _days("alice", _at("2026-02-05T12:00:00"))
    assert days == {"2026-01-15": 100, "2026-01-16": 100, "2026-01-31": 100, "2026-02-01": 100}
    # In UTC the same plays fall on other days (what the issue saw): the zone is what changes it.
    assert set(_days("alice", _at("2026-02-05T12:00:00"), "UTC")[0]) == {"2026-01-15", "2026-01-31"}
    weekly = listening_stats.summary("alice", "year", _at("2026-02-05T12:00:00"), listening_stats.zone("Europe/Madrid"))
    weeks = {p["date"] for p in weekly["series"] if p["seconds"]}
    assert weeks == {"2026-01-12", "2026-01-26"}   # Mondays of the local weeks


@pytest.mark.parametrize("start,end", [("2026-03-29T01:30:00", "2026-03-29T03:30:00"),    # the hour skipped in spring
                                       ("2026-10-25T02:10:00", "2026-10-25T02:50:00")])   # the hour repeated in autumn
def test_daylight_saving_changes_keep_each_play_once_and_the_total(lab, start, end):
    first = _at(start)
    plays = [first + 600 * i for i in range(7)]
    if "10-25" in start:
        plays = [first + 1200 * i for i in range(7)]   # crosses the repeated 02:00-03:00
    for started in plays:
        _store("alice", started)
    days, data = _days("alice", max(plays) + 3600)
    assert data["count"] == 7 and data["seconds"] == 700
    assert sum(days.values()) == 700


def test_an_unknown_zone_falls_back_to_utc(lab):
    assert listening_stats.zone("Mars/Olympus") is listening_stats.zone("")
    assert lab.get("/api/listening/summary", params={"tz": "Mars/Olympus"}).status_code == 200
