"""Describes the files of a release candidate (#71): what each one is, for whom, and how to check it.

  candidate.py FOLDER VERSION REVISION   writes candidate.json and SHA256SUMS in FOLDER, over every file already there

`sha256sum -c SHA256SUMS` in that folder says whether a download is complete. Nothing here signs or publishes.
"""
import hashlib
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OURS = ("candidate.json", "SHA256SUMS")
# Each file by its name: what it is, the system it runs on, and what it still lacks to be distributed.
KINDS = (
    (r"requiem-image-.+-amd64\.tar\.gz", "Server image: server, web, Core and Python helper", "linux/amd64", "not pushed to a registry"),
    (r"compose(\.\w+)?\.yaml", "Compose file pinned to this version", "any", None),
    (r"requiem-backup\.sh", "Makes the copy of an installation", "any with Docker", None),
    (r"app-debug\.apk", "Android app", "android arm64, arm, x86_64", "signed with a debug key: it does not update an installed Requiem"),
    (r"requiem-app", "Desktop app for Linux, without an installer", "linux/amd64", "debug build"),
    (r"Requiem_.+_x64-setup\.exe", "Desktop app for Windows, with its installer", "windows/amd64", "not signed: Windows warns before running it"),
    # Only when GitHub had a free Mac before the rest ended.
    (r"Requiem_.+_universal\.dmg", "Desktop app for macOS", "macOS arm64, x86_64", "signed ad hoc: macOS refuses it until the person allows it"),
    (r"Requiem\.ipa", "iPhone app", "iOS arm64", "not signed: each person signs it with their Apple account"),
)


def tools(root=ROOT):
    """The versions this revision fixes, from the files that fix them."""
    def find(path, pattern):
        found = re.search(pattern, (root / path).read_text(), re.MULTILINE)
        if not found:
            raise SystemExit(f"{path}: version not found")
        return found[1]
    return {
        "rust": find("rust-toolchain.toml", r'^channel = "(.+)"'),
        "node": find("server/Dockerfile", r"^FROM node:([\w.]+)"),
        "python": find("server/Dockerfile", r"^FROM python:([\d.]+)"),
        "ffmpeg": find("server/Dockerfile", r"static-ffmpeg:([\d.]+)"),
        "yt-dlp": find("server/helper/requirements.lock", r"^yt-dlp==([\w.]+)"),
        "ytmusicapi": find("server/helper/requirements.lock", r"^ytmusicapi==([\w.]+)"),
        "tauri": find("src-tauri/Cargo.lock", r'^name = "tauri"\nversion = "(.+)"'),
        "gradle": find("android/gradle/wrapper/gradle-wrapper.properties", r"gradle-([\d.]+)-bin"),
        "kotlin": find("android/build.gradle", r"kotlin-gradle-plugin:([\d.]+)"),
        "androidCompileSdk": find("android/app/build.gradle", r"compileSdk = (\d+)"),
    }


def describe(path):
    for pattern, what, system, lacks in KINDS:
        if re.fullmatch(pattern, path.name):
            return {"what": what, "for": system, **({"note": lacks} if lacks else {})}
    raise SystemExit(f"{path.name}: nobody says what this file is")


def digest(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def main(arguments):
    if len(arguments) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    folder, version, revision = Path(arguments[0]), arguments[1], arguments[2]
    if not re.fullmatch(r"\d+\.\d+\.\d+-[0-9A-Za-z.]+", version):
        raise SystemExit("A candidate has a pre-release version, as 1.0.0-rc.1")
    if not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise SystemExit("The revision is a full commit id")
    files = sorted(p for p in folder.iterdir() if p.is_file() and p.name not in OURS)
    if not files:
        raise SystemExit("There are no files to describe")
    listed = [{"name": p.name, "bytes": p.stat().st_size, "sha256": digest(p), **describe(p)} for p in files]
    (folder / "candidate.json").write_text(json.dumps(
        {"version": version, "revision": revision, "tools": tools(), "files": listed}, indent=1) + "\n")
    sums = [(f["sha256"], f["name"]) for f in listed] + [(digest(folder / "candidate.json"), "candidate.json")]
    (folder / "SHA256SUMS").write_text("".join(f"{sha}  {name}\n" for sha, name in sums))
    print("\n".join(f"{f['name']}: {f['what']} ({f['for']}), {f['bytes'] / 1e6:.1f} MB" for f in listed))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
