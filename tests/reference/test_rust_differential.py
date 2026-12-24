"""The Rust server answers every frozen 0.X scenario the same way, or a declared difference says why (#78, #92).

Needs the built server: ``REQUIEM_SERVER_BINARY=target/debug/requiem-server`` (rust-ci sets it).
Steps on routes a later issue ports are reported as pending, never as passing.
"""
import copy
import json
import os
from pathlib import Path

import pytest

from harness import compare, rust

HERE = Path(__file__).resolve().parent
SCENARIOS = sorted((HERE / "scenarios").glob("*.json"))
BINARY = os.environ.get("REQUIEM_SERVER_BINARY")


@pytest.mark.skipif(not BINARY, reason="set REQUIEM_SERVER_BINARY to the built requiem-server")
@pytest.mark.parametrize("scenario", SCENARIOS, ids=lambda p: p.stem)
def test_rust_matches_0x_or_declares_why(scenario):
    reference = json.loads((HERE / "captures" / "0.x" / f"{scenario.stem}.json").read_text())
    report = compare.compare(reference, rust.run(scenario, Path(BINARY).resolve()))
    assert report["failures"] == [], json.dumps(report["failures"], indent=1, ensure_ascii=False)
    for step in report["pending"]:
        assert step["issue"].startswith("#"), f"pending without an owning issue: {step}"


def test_ported_routes_exist_in_the_inventory():
    inventory = {f"{r['method']} {r['path']}" for r in rust.ROUTES}
    assert rust.PORTED <= inventory


def test_pending_steps_are_reported_and_skip_the_final_state():
    reference = json.loads((HERE / "captures" / "0.x" / "preferences.json").read_text())
    candidate = copy.deepcopy(reference)
    step = next(s for s in candidate["steps"] if s["id"] == "ana-recent")
    step.clear()
    step.update({"id": "ana-recent", "pending": "#79"})
    candidate["final_state"] = {}
    report = compare.compare(reference, candidate)
    assert report["failures"] == []
    assert report["pending"] == [{"step": "ana-recent", "issue": "#79"}]


def test_cookie_attribute_order_is_free_but_a_dropped_attribute_fails():
    reference = json.loads((HERE / "captures" / "0.x" / "sessions.json").read_text())
    reordered, insecure = copy.deepcopy(reference), copy.deepcopy(reference)
    for capture, edit in ((reordered, lambda v: "; ".join([v.split("; ")[0], *reversed(v.split("; ")[1:])])),
                          (insecure, lambda v: v.replace("; Secure", ""))):
        step = next(s for s in capture["steps"] if s["id"] == "login-bruno-web")
        step["headers"]["set-cookie"] = edit(step["headers"]["set-cookie"])
    assert compare.compare(reference, reordered)["failures"] == []
    assert any(f["where"] == "steps.login-bruno-web.headers.set-cookie"
               for f in compare.compare(reference, insecure)["failures"])
