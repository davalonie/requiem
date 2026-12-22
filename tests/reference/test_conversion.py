"""What a real 0.X leaves behind reads the same once converted to 1.0 (#90).

Each scenario runs on 0.X, which stops; its folder is converted. Then a 0.X started again on that
folder and a 1.0 on the converted one answer the same questions, for every person.
"""
import hashlib
import json
import os
import sqlite3
import subprocess
import sys
from pathlib import Path

import pytest

from harness import compare, rust, state, world

HERE = Path(__file__).resolve().parent
SCENARIOS = sorted((HERE / "scenarios").glob("*.json"))
BINARY = os.environ.get("REQUIEM_SERVER_BINARY")
SETTINGS = ("providers", "sources", "youtube_capabilities", "technical_admin")


def questions(kept: Path, scenario: dict) -> dict:
    """What the apps ask on opening, for everybody, and each list, import and batch by its id."""
    final = state.logical(kept / "data", _Silent())
    steps = []
    for name, uid, _role, account_state, _library in world.ACCOUNTS:
        steps.append({"id": f"{name}-login", "method": "POST", "path": "/api/login", "save": {name: "sessionId"},
                      "json": {"username": name, "password": world.PASSWORDS[name]}})
        if account_state != "active":
            steps[-1].pop("save")
            continue

        def ask(what: str, path: str, method: str = "GET", person: str = name, **more) -> None:
            steps.append({"id": f"{person}-{what}", "as": person, "method": method, "path": path, **more})

        ask("me", "/api/me")
        ask("summary", "/api/listening/summary?days=365")
        ask("favourites", "/api/track-preferences")
        ask("recent", "/api/recent-playlists?kinds=generated")
        ask("downloads", "/api/downloads")
        ask("lists", "/api/mixed-playlists")
        ask("imports", "/api/imports")
        ask("batches", "/api/import-batch")
        ask("spotify", "/api/import-batch/config")
        ask("inbox", "/api/manual-inbox")
        ask("settings", "/api/home/settings")
        for collection, path in (("mixed_playlists", "/api/mixed-playlists"), ("imports", "/api/import"),
                                 ("import_batches", "/api/import-batch")):
            mine = [i for i in final[collection] if i["owner"].removeprefix("nd:") == uid]
            for n, item in enumerate(mine):
                ask(f"{collection}-{n}", f"{path}/{item['id']}")
        # A phone that never heard back sends its last play again: it must be the same one.
        with sqlite3.connect(kept / "data" / "music.db") as c:
            plays = [json.loads(r[0]) for r in c.execute("SELECT payload FROM play_events WHERE owner=? "
                                                         "ORDER BY created DESC", (uid,))]
        # Not one the world seeded: 0.X writes durations as decimals.
        last = next((p for p in plays if not isinstance(p["track"]["duration"], int)), None)
        if last:
            ask("same-play", "/api/listening/events", "POST", json=last)
            ask("summary-again", "/api/listening/summary?days=365")
        for n, item in enumerate(i for i in final["mixed_playlists"] if i["owner"] == uid):
            ask(f"delete-{n}", f"/api/mixed-playlists/{item['id']}?revision={item['revision']}", "DELETE")
    return {"name": "conversion", "routes": [], "steps": steps, **{k: scenario[k] for k in SETTINGS if k in scenario}}


class _Silent:
    def state(self):
        return {}


def fingerprint(folder: Path) -> dict[str, str]:
    return {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(folder.iterdir()) if p.is_file()}


def capture(*args) -> None:
    done = subprocess.run([sys.executable, "-m", "harness.capture", *map(str, args)], cwd=HERE, capture_output=True, text=True)
    assert done.returncode == 0, done.stderr[-3000:]


@pytest.mark.skipif(not BINARY, reason="set REQUIEM_SERVER_BINARY to the built requiem-server")
@pytest.mark.parametrize("scenario", SCENARIOS, ids=lambda p: p.stem)
def test_converted_data_answers_as_0x_did(scenario, tmp_path):
    kept, asked = tmp_path / "kept", tmp_path / "questions.json"
    kept.mkdir()
    capture(scenario, tmp_path / "first.json", "--keep", kept)
    asked.write_text(json.dumps(questions(kept, json.loads(scenario.read_text()))))
    before = fingerprint(kept / "data")
    answers = json.loads(json.dumps(rust.run(asked, Path(BINARY).resolve(), kept), sort_keys=True))
    assert fingerprint(kept / "data") == before, "the conversion touched the 0.X data"
    # 0.X starts on the folder it was converted from: going back needs nothing else.
    capture(asked, tmp_path / "again.json", "--kept", kept)
    reference = json.loads((tmp_path / "again.json").read_text())
    for side in (reference, answers):
        side["final_state"].pop("sessions")  # Everybody signs in again.
        for step in side["steps"]:
            step["state_changes"].pop("sessions", None)
            step.pop("effects")  # What each version asks Navidrome is the scenarios' matter, not the data's.
    report = compare.compare(rust.unalias_all(reference), rust.unalias_all(answers))
    assert report["failures"] == [], json.dumps(report["failures"], indent=1, ensure_ascii=False)
    assert report["pending"] == []
