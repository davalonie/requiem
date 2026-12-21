"""Rewrite every frozen 0.X capture from its scenario, each in its own process (#74).

    python -m harness.refresh            # all scenarios
    python -m harness.refresh stream     # one

Review ``git diff captures/`` afterwards: a changed capture is a changed 0.X behaviour.
"""
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent


def main(names: list[str]) -> int:
    scenarios = sorted((HERE / "scenarios").glob("*.json"))
    for scenario in scenarios:
        if names and scenario.stem not in names:
            continue
        out = HERE / "captures" / "0.x" / f"{scenario.stem}.json"
        subprocess.run([sys.executable, "-m", "harness.capture", str(scenario), str(out)], cwd=HERE, check=True,
                       stderr=subprocess.DEVNULL)
        print(f"{scenario.stem}: {out.relative_to(HERE)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
