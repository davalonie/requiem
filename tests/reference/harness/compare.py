"""Compare two captures of the same scenario (#74).

    python -m harness.compare captures/0.x/stream.json other/stream.json

Only the fields declared in ``normalization.json`` may differ in value: they are
replaced by placeholders numbered in order of first appearance, so a session id
or a created playlist id still has to be used consistently. Differences listed
in ``differences.json`` are reported as accepted, with their reason, instead of
failing the comparison. Everything else is a failure.
"""
from __future__ import annotations

import fnmatch
import json
import re
import sys
from pathlib import Path

from . import state

HERE = Path(__file__).resolve().parent.parent


def load_rules() -> tuple[dict, list[dict]]:
    return (json.loads((HERE / "normalization.json").read_text()),
            json.loads((HERE / "differences.json").read_text())["differences"])


def _walk(node, path=""):
    """Yield (json-path, value) for every leaf, with list indices written as [*]."""
    if isinstance(node, dict):
        for key, value in node.items():
            yield from _walk(value, f"{path}.{key}" if path else key)
    elif isinstance(node, list):
        for value in node:
            yield from _walk(value, f"{path}[*]")
    else:
        yield path, node


def _replace(node, mapping: dict[str, str]):
    if isinstance(node, dict):
        return {k: _replace(v, mapping) for k, v in node.items()}
    if isinstance(node, list):
        return [_replace(v, mapping) for v in node]
    if isinstance(node, str):
        for value, placeholder in mapping.items():
            node = node.replace(value, placeholder)
        return node
    return node


def _cookie(header: str) -> str:
    """RFC 6265: attribute names and the SameSite value ignore case and attribute order means nothing."""
    pair, *attributes = [part.strip() for part in header.split(";")]
    canonical = []
    for attribute in attributes:
        name, eq, value = attribute.partition("=")
        name = name.strip().lower()
        canonical.append(f"{name}={value.lower() if name == 'samesite' else value}" if eq else name)
    return "; ".join([pair, *sorted(canonical)])


def normalize(capture: dict, rules: dict) -> dict:
    """Return a copy with declared volatile values replaced consistently everywhere they appear."""
    capture = json.loads(json.dumps(capture))
    for step in capture["steps"]:
        headers = step.get("headers") or {}
        if "set-cookie" in headers:
            headers["set-cookie"] = _cookie(headers["set-cookie"])
    mapping: dict[str, str] = {}
    patterns = rules["volatile_values"]
    for step in capture["steps"]:
        for path, value in _walk({k: step.get(k) for k in ("body", "headers")}):
            for rule in patterns:
                if fnmatch.fnmatchcase(path, rule["path"]) and isinstance(value, str):
                    raw = re.search(rule["capture"], value) if "capture" in rule else None
                    token = raw.group(1) if raw else value
                    if token and token not in mapping:
                        mapping[token] = f"<{rule['kind']}:{len(mapping) + 1}>"
    result = _replace(capture, dict(sorted(mapping.items(), key=lambda kv: -len(kv[0]))))
    for step in result["steps"]:
        headers = step.get("headers") or {}
        for name in rules["ignored_headers"]:
            headers.pop(name, None)
        payload = (step.get("body") or {}).get("json")
        detail = payload.get("detail") if isinstance(payload, dict) else None
        validation = isinstance(detail, list) or (isinstance(payload, dict) and "code" in payload and detail is None)
        if step.get("status") == 422 and validation and rules["framework_validation_body_is_free"]:
            # A validation report is not part of the contract, only its status: FastAPI's pydantic locations
            # and messages, or 1.0's bare ContractError. Errors with Requiem's own text keep it.
            step["body"] = {"validation_error": True}
        # State changes are sets too: once ids are placeholders, their order no longer depends on
        # random ids (two imports started by the same step).
        for change in (step.get("state_changes") or {}).values():
            for side in ("added", "removed"):
                if isinstance(change.get(side), list):
                    change[side] = sorted(change[side], key=state._key)
    result["final_state"] = state.canonical(result.get("final_state") or {})
    result.pop("backend", None)
    result.pop("final_state_pending", None)
    return result


def _differences(a, b, where=""):
    if isinstance(a, dict) and isinstance(b, dict):
        for key in sorted(set(a) | set(b)):
            sub = f"{where}.{key}" if where else key
            if key not in a or key not in b:
                yield sub, a.get(key, "<missing>"), b.get(key, "<missing>")
            else:
                yield from _differences(a[key], b[key], sub)
    elif isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        for i, (x, y) in enumerate(zip(a, b, strict=True)):
            yield from _differences(x, y, f"{where}[{i}]")
    elif a != b:
        yield where, a, b


def _patterns(where: str | list[str]) -> list[str]:
    """fnmatch patterns; write a literal list index as ``[[]0]`` or any index as ``[[]*]``."""
    return [where] if isinstance(where, str) else where


def compare(reference: dict, candidate: dict, accepted: list[dict] | None = None, rules: dict | None = None) -> dict:
    if rules is None or accepted is None:
        loaded_rules, loaded_accepted = load_rules()
        rules = rules if rules is not None else loaded_rules
        accepted = accepted if accepted is not None else loaded_accepted
    a, b = normalize(reference, rules), normalize(candidate, rules)
    scenario = reference["scenario"]
    failures, allowed = [], []
    steps_a = {s["id"]: s for s in a["steps"]}
    steps_b = {s["id"]: s for s in b["steps"]}
    # A step the candidate has not sent yet, because its route is owned by a later issue (harness/rust.py).
    pending = [{"step": sid, "issue": steps_b[sid]["pending"]} for sid in steps_b if "pending" in steps_b[sid]]
    skipped = {p["step"] for p in pending}
    pairs = [(f"steps.{sid}", steps_a.get(sid, "<missing>"), steps_b.get(sid, "<missing>"))
             for sid in list(steps_a) + [s for s in steps_b if s not in steps_a] if sid not in skipped]
    if not pending:
        # Pending steps leave their effects out, so the final state is compared once none is left.
        uncovered = candidate.get("final_state_pending") or {}
        pending += [{"state": name, "issue": issue} for name, issue in sorted(uncovered.items())]
        reference_state = {k: v for k, v in (a.get("final_state") or {}).items() if k not in uncovered}
        pairs.append(("final_state", reference_state, b.get("final_state")))
    for prefix, x, y in pairs:
        for where, left, right in _differences(x, y, prefix):
            match = next((d for d in accepted if d.get("where")
                          and any(fnmatch.fnmatchcase(scenario, s) for s in _patterns(d["scenario"]))
                          and any(fnmatch.fnmatchcase(where, w) for w in _patterns(d["where"]))), None)
            entry = {"where": where, "reference": left, "candidate": right}
            if match:
                allowed.append({**entry, "accepted": match["id"]})
            else:
                failures.append(entry)
    return {"scenario": scenario, "failures": failures, "accepted": allowed, "pending": pending}


def main(argv: list[str]) -> int:
    report = compare(json.loads(Path(argv[0]).read_text()), json.loads(Path(argv[1]).read_text()))
    print(json.dumps(report, indent=1, ensure_ascii=False))
    return 1 if report["failures"] else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
