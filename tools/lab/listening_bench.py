"""Listening summaries at scale (#80): 0.X against the Rust server, with the same plays.

The synthetic history of storage_bench.py (100,000 listens, 90 % for one account, three years) is
written into both layouts. 0.X's `listening_stats.summary` runs on its `play_events`; the server's
summary runs on `listens` through an ignored test of `server/src/listening/tests.rs`. Both use
Europe/Madrid and the same clock.

**The results must be equal** for every period before anything is reported. Then, per period:
- the median of 7 runs, in milliseconds;
- the growth of the process's peak resident memory (VmHWM) during the first run, the same
  measure on both sides, each period in its own fresh process. 0.X's run ends with the answer as
  Python objects, 1.0's with the answer already serialised;
- the size of the JSON answer.

    .venv/bin/python tools/lab/listening_bench.py [--listens 100000] [--json out.json]
"""

import argparse
import json
import math
import os
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import storage_bench  # noqa: E402

PERIODS = ("week", "month", "year", "always")


def hwm() -> int:
    for line in Path("/proc/self/status").read_text().splitlines():
        if line.startswith("VmHWM:"):
            return int(line.split()[1])
    raise RuntimeError("VmHWM missing")


def old_side(folder: str, now: int, period: str) -> None:
    """Runs in its own process, one period: 0.X's summary on music.db."""
    sys.path.insert(0, str(ROOT / "middleware"))
    import db
    from homelab import listening_stats

    db.DB_PATH = Path(folder) / "unused.db"
    tz = listening_stats.zone("Europe/Madrid")
    before = hwm()
    result = listening_stats.summary("u-ana", period, now, tz)
    growth = hwm() - before
    times = []
    for _ in range(7):
        start = time.perf_counter()
        listening_stats.summary("u-ana", period, now, tz)
        times.append((time.perf_counter() - start) * 1000)
    text = json.dumps(result, separators=(",", ":"), ensure_ascii=False)
    report = {period: {"median_ms": statistics.median(times), "peak_growth_kb": growth,
                       "bytes": len(text.encode()), "result": json.loads(text)}}
    print(json.dumps(report))


def same(a, b, where="") -> list[str]:
    """Differences between two answers; floats within a millionth of a second are equal."""
    if isinstance(a, (int, float)) and isinstance(b, (int, float)) and not isinstance(a, bool):
        return [] if math.isclose(a, b, rel_tol=0, abs_tol=1e-6) else [f"{where}: {a} != {b}"]
    if isinstance(a, dict) and isinstance(b, dict):
        out = [f"{where}.{k}: only in one" for k in set(a) ^ set(b)]
        for k in a.keys() & b.keys():
            out += same(a[k], b[k], f"{where}.{k}")
        return out
    if isinstance(a, list) and isinstance(b, list):
        out = [] if len(a) == len(b) else [f"{where}: {len(a)} != {len(b)} items"]
        for i, (x, y) in enumerate(zip(a, b, strict=False)):
            out += same(x, y, f"{where}[{i}]")
        return out
    return [] if a == b else [f"{where}: {a!r} != {b!r}"]


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--listens", type=int, default=100_000)
    parser.add_argument("--json")
    parser.add_argument("--old-side", nargs=3, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    if args.old_side:
        old_side(args.old_side[0], int(args.old_side[1]), args.old_side[2])
        return 0
    now_ms = storage_bench.NOW_MS
    with tempfile.TemporaryDirectory() as folder:
        data = storage_bench.synthetic(args.listens)
        storage_bench.build_old(os.path.join(folder, "music.db"), data).close()
        storage_bench.build_new(os.path.join(folder, "requiem.db"), data).close()
        out = os.path.join(folder, "rust.json")
        env = {**os.environ, "REQUIEM_LISTEN_BENCH_DB": os.path.join(folder, "requiem.db"),
               "REQUIEM_LISTEN_BENCH_OUT": out, "REQUIEM_LISTEN_BENCH_NOW_MS": str(now_ms)}
        rust = ["cargo", "test", "-q", "--release", "-p", "requiem-server", "--lib", "summary_at_scale", "--",
                "--ignored", "--exact", "listening::tests::summary_at_scale"]
        old, new = {}, {}
        # Each period in a fresh process on both sides, so one period's peak never hides the next.
        for period in PERIODS:
            old.update(json.loads(subprocess.run([sys.executable, __file__, "--old-side", folder, str(now_ms // 1000), period],
                                                 check=True, capture_output=True, text=True).stdout))
            subprocess.run(rust, cwd=ROOT, env={**env, "REQUIEM_LISTEN_BENCH_PERIOD": period}, check=True, capture_output=True)
            new.update(json.loads(Path(out).read_text()))
    differences = {p: same(old[p].pop("result"), new[p].pop("result"), p) for p in PERIODS}
    report = {"listens": args.listens, "account_listens": sum(1 for e in data[1] if e["owner"] == "u-ana"),
              "equal": not any(differences.values()),
              "differences": {p: d[:10] for p, d in differences.items() if d},
              "periods": {p: {"0.x": old[p], "1.0": new[p]} for p in PERIODS}}
    text = json.dumps(report, indent=1, ensure_ascii=False)
    if args.json:
        Path(args.json).write_text(text + "\n")
    print(text)
    return 0 if report["equal"] else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
