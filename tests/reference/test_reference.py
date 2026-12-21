"""The reference captures of 0.X stay reproducible and the comparator catches real regressions (#74)."""
import copy
import json
import os
import subprocess
import sys
from pathlib import Path

import pytest

from harness import compare, guard

HERE = Path(__file__).resolve().parent
SCENARIOS = sorted((HERE / "scenarios").glob("*.json"))
CAPTURES = HERE / "captures" / "0.x"


def capture(name: str) -> dict:
    return json.loads((CAPTURES / f"{name}.json").read_text())


@pytest.mark.parametrize("scenario", SCENARIOS, ids=lambda p: p.stem)
def test_capture_is_reproducible_and_matches_the_frozen_reference(scenario, tmp_path):
    out = tmp_path / f"{scenario.stem}.json"
    subprocess.run([sys.executable, "-m", "harness.capture", str(scenario), str(out)], cwd=HERE, check=True,
                   capture_output=True, env={k: v for k, v in os.environ.items() if k != "PYTHONPATH"})
    assert out.read_text() == (CAPTURES / f"{scenario.stem}.json").read_text(), (
        f"0.X behaviour changed for {scenario.stem}: review the difference, then refresh with "
        f"python -m harness.refresh")


def test_every_scenario_has_a_capture_and_names_its_routes():
    assert {p.stem for p in SCENARIOS} == {p.stem for p in CAPTURES.glob("*.json")}
    inventory = {(r["method"], r["path"]) for r in json.loads((HERE / "routes.json").read_text())["operations"]}
    for scenario in SCENARIOS:
        for route in json.loads(scenario.read_text())["routes"]:
            method, path = route.split(" ", 1)
            assert (method, path) in inventory, f"{scenario.stem} names unknown route {route}"


def test_a_backend_with_other_session_and_playlist_ids_still_matches():
    reference = capture("playlists")
    other = json.loads(json.dumps(reference)
                       .replace(reference["steps"][0]["body"]["json"]["sessionId"], "rust-session-ana")
                       .replace(next(s for s in reference["steps"] if s["id"] == "create-bruno")["body"]["json"]["id"],
                                "11111111-2222-4333-8444-555555555555"))
    assert other != reference
    assert compare.compare(reference, other)["failures"] == []


def test_an_inconsistent_id_is_a_failure():
    reference = capture("playlists")
    other = copy.deepcopy(reference)
    step = next(s for s in other["steps"] if s["id"] == "read-bruno")
    step["body"]["json"]["id"] = "99999999-2222-4333-8444-555555555555"  # Not the id the create step returned.
    assert compare.compare(reference, other)["failures"]


def test_an_owner_change_fails_the_comparison():
    reference = capture("listening")
    other = copy.deepcopy(reference)
    moved = next(i for i in other["final_state"]["listens"] if i["owner"] == "u-bruno")
    moved["owner"] = "u-ana"
    failures = compare.compare(reference, other)["failures"]
    assert any(f["where"].startswith("final_state.listens") for f in failures)


def test_a_duplicated_listen_fails_the_comparison():
    reference = capture("listening")
    other = copy.deepcopy(reference)
    resend = next(s for s in other["steps"] if s["id"] == "ana-resend-same-event")
    resend["body"]["json"]["duplicate"] = False
    first = next(i for i in other["final_state"]["listens"] if i["id"] == "5f0c3a52-0000-4000-8000-000000000001")
    other["final_state"]["listens"].append(dict(first))
    resend["state_changes"] = {"listens": {"added": [first], "removed": []}}
    wheres = {f["where"] for f in compare.compare(reference, other)["failures"]}
    assert "steps.ana-resend-same-event.body.json.duplicate" in wheres
    assert "final_state.listens" in wheres
    assert any(w.startswith("steps.ana-resend-same-event.state_changes") for w in wheres)


@pytest.mark.parametrize("change", [
    lambda s: s["headers"].__setitem__("content-range", "bytes 0-100/48000"),
    lambda s: s.__setitem__("status", 200),
    lambda s: s["body"].__setitem__("bytes", 101),
], ids=["content-range", "status", "length"])
def test_a_wrong_range_fails_the_comparison(change):
    reference = capture("stream")
    other = copy.deepcopy(reference)
    change(next(s for s in other["steps"] if s["id"] == "first-100-bytes"))
    assert compare.compare(reference, other)["failures"]


def test_framework_validation_reports_are_free_but_requiem_errors_are_not():
    reference = {"scenario": "x", "steps": [
        {"id": "a", "status": 422, "headers": {}, "body": {"json": {"detail": [{"loc": ["body", "id"]}]}}},
        {"id": "b", "status": 422, "headers": {}, "body": {"json": {"detail": "listening threshold not reached"}}}],
        "final_state": {}}
    other = copy.deepcopy(reference)
    other["steps"][0]["body"]["json"]["detail"] = [{"field": "id", "code": "invalid"}]
    assert compare.compare(reference, other)["failures"] == []
    other["steps"][1]["body"]["json"]["detail"] = "below threshold"
    assert compare.compare(reference, other)["failures"]


# ── Guard: never replay writes against a real installation ──────────────────

def test_http_targets_must_be_loopback_servers_the_harness_started(tmp_path_factory):
    import tempfile
    root = Path(tempfile.mkdtemp(prefix=guard.TEMP_PREFIX))
    try:
        guard.check_http_target("http://127.0.0.1:18080", True, root / "data", root)
        guard.check_http_target("http://[::1]:18080", True, root / "data", root)
        for url in ("https://music.example.net", "http://192.168.1.20:18400", "http://100.64.0.7:18400",
                    "https://127.0.0.1:18080"):
            with pytest.raises(guard.Refused):
                guard.check_http_target(url, True, root / "data", root)
        with pytest.raises(guard.Refused):
            guard.check_http_target("http://127.0.0.1:18080", False, root / "data", root)
        with pytest.raises(guard.Refused):
            guard.check_http_target("http://127.0.0.1:18080", True, Path("/srv/requiem/runtime"), root)
    finally:
        root.rmdir()


def test_in_process_runs_refuse_real_folders_and_real_navidrome(monkeypatch, tmp_path):
    import tempfile
    root = Path(tempfile.mkdtemp(prefix=guard.TEMP_PREFIX))
    try:
        for name in ("REQUIEM_DATA_DIR", "MUSIC_DIR", "MUSIC_KEYS_DIR", "MUSIC_CACHE_DIR", "REQUIEM_LOW_DIR"):
            monkeypatch.setenv(name, str(root / name.lower()))
        monkeypatch.setenv("NAVIDROME_URL", "http://navidrome.reference.invalid")
        guard.require_reference_environment(tmp_path, root)
        monkeypatch.setenv("MUSIC_DIR", "/music")
        with pytest.raises(guard.Refused):
            guard.require_reference_environment(tmp_path, root)
        monkeypatch.setenv("MUSIC_DIR", str(root / "music"))
        monkeypatch.setenv("NAVIDROME_URL", "http://navidrome:4533")
        with pytest.raises(guard.Refused):
            guard.require_reference_environment(tmp_path, root)
        monkeypatch.setenv("NAVIDROME_URL", "http://navidrome.reference.invalid")
        (tmp_path / ".env").write_text("NAVIDROME_URL=http://navidrome:4533\n")
        with pytest.raises(guard.Refused):
            guard.require_reference_environment(tmp_path, root)
    finally:
        root.rmdir()
