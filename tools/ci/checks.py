"""Which checks a pull request needs, and whether all of them passed (#71).

  checks.py select BASE HEAD   prints NAME=true or NAME=false for each check, from what changed between the two commits
  checks.py require            reads GitHub's `needs` from NEEDS and fails unless every selected check passed

A check watches what it builds or reads. Without a change there, its result cannot change.
"""
import json
import os
import subprocess
import sys

RUST = ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "crates")
CHECKS = {
    # 0.X, the web, the frozen reference and the Python helper. The route inventory reads every client's calls.
    "backend": (*RUST, "frontend", "middleware", "server/Dockerfile", "server/helper", "tests/contracts",
                "tests/reference", "android/app/src/main", "ios/Sources", "compose.yaml", "compose.authentik.yaml",
                "tools/backup", "tools/lab", ".github/workflows/middleware-ci.yml"),
    # The server also answers every frozen scenario, and converts data written by 0.X's own code.
    "rust": (*RUST, "server", "middleware", "tests/contracts", "tests/reference", ".github/workflows/rust-ci.yml"),
    "android": (*RUST, "android", "frontend", "plugins", "src-tauri", "tests/contracts", "tools/android",
                ".github/workflows/android-build.yml"),
    # It also starts the builds of macOS and iOS, which are not required: see INFORMATIVE.
    "app": (*RUST, "src-tauri", "plugins", "frontend", "tests/contracts", "tools/app", "tools/lab", ".github/workflows/app-build.yml",
            ".github/workflows/app-ios.yml", ".github/workflows/app-macos.yml"),
    "ios": ("ios", ".github/workflows/ios-ci.yml"),
    # What the Dockerfile copies, and the Compose files with the walks that try them.
    "image": (*RUST, "server", "frontend", ".dockerignore", "compose.yaml", "compose.minimo.yaml", "compose.dev.yaml",
              "compose.authentik.yaml", "tools/backup", "tools/release", ".github/workflows/docker-publish.yml"),
}
# Jobs that run with a check and that `validate` does not wait for: {job: check}.
INFORMATIVE = {"app-ios": "app", "app-macos": "app"}
EVERY = (".github/workflows/pull-request.yml", "tools/ci")


def within(path, places):
    return any(path == place or path.startswith(place + "/") for place in places)


def select(changed):
    """The checks for these changed paths."""
    changed = [path for path in changed if path.rsplit("/", 1)[-1] != "README.md"]
    if any(within(path, EVERY) for path in changed):
        return set(CHECKS)
    return {name for name, places in CHECKS.items() if any(within(path, places) for path in changed)}


def problems(needs):
    """Why these results do not let the change in. Empty when they do."""
    found = []
    changes = needs.get("changes", {})
    if changes.get("result") != "success":
        found.append(f"changes: {changes.get('result', 'missing')}")
    for name in CHECKS:
        wanted = changes.get("outputs", {}).get(name)
        result = needs.get(name, {}).get("result", "missing")
        if wanted not in ("true", "false"):
            found.append(f"{name}: not known whether it is needed")
        elif result != ("success" if wanted == "true" else "skipped"):
            found.append(f"{name}: {result}")
    return found


def main(arguments):
    if len(arguments) == 3 and arguments[0] == "select":
        # Without renames, a file moved out of a place counts as a change in it.
        names = subprocess.run(["git", "diff", "--name-only", "--no-renames", "-z", *arguments[1:], "--"], check=True,
                               capture_output=True, text=True).stdout
        chosen = select(filter(None, names.split("\0")))
        for name in CHECKS:
            print(f"{name}={'true' if name in chosen else 'false'}")
        return 0
    if arguments == ["require"]:
        found = problems(json.loads(os.environ["NEEDS"]))
        print("\n".join(found) or "Every selected check passed.")
        return 1 if found else 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
