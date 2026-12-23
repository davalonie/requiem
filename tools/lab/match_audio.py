"""Acoustic part of the matching study (#93): do Chromaprint fingerprints tell a recording from its other versions?

The audio is music its authors published under Creative Commons in the Free Music Archive, read from the FMA dataset
(https://github.com/mdeff/fma, metadata CC BY 4.0). Nothing comes from Spotify, YouTube or anyone's library. Which
file is which version is what each artist wrote in the title, so the truth does not come from Requiem. Only references
are kept in the repository (`tests/matching/audio.json`: author, title, licence, address, checksum), never the audio.

    .venv/bin/python tools/lab/match_audio.py select   # chooses the families (seeded) from the FMA catalogue
    .venv/bin/python tools/lab/match_audio.py fetch    # reads those files alone from the remote archive, by ranges
    .venv/bin/python tools/lab/match_audio.py run      # derives, fingerprints and compares, then prints the report
    .venv/bin/python tools/lab/match_audio.py report   # prints it again from what `run` measured

`run` takes about two minutes, nearly all of them encoding copies, without network, in a temporary folder. It needs an FFmpeg with the Chromaprint muxer, as
Debian and Ubuntu build it; the one in the server image has none. Nothing sends a fingerprint anywhere.
"""

import csv
import hashlib
import io
import json
import os
import random
import re
import statistics
import subprocess
import sys
import tempfile
import time
import unicodedata
import urllib.request
import zipfile
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from match_corpus import VERSIONS, base

ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / "runtime/match-study/fma"
REFERENCES = ROOT / "tests/matching/audio.json"
ARCHIVE = "https://os.unil.cloud.switch.ch/fma/"
SEED = 93
WORKERS = 6  # about 55 MB each
COARSE = re.compile(r"fuck|shit|bitch|cum+in|nigg|pussy|\bho(e|es)?\b", re.I)
# How many families of each kind of version; one per artist.
WANTED = {"clean": 8, "remaster": 4, "acoustic": 3, "demo": 3, "edit": 3, "live": 5, "instrumental": 5, "remix": 5}
AAC = ["-c:a", "aac", "-aac_coder", "fast", "-b:a", "128k"]  # what Requiem downloads, encoded in half the time
# The same recording and edition, as another file could hold it.
SAME = {
    "aac": ("m4a", AAC),
    "mp3 at 96 kbit/s": ("mp3", ["-c:a", "libmp3lame", "-compression_level", "7", "-b:a", "96k"]),
    "without its first 5 s": ("m4a", ["-ss", "5", *AAC]),
    "3 s of silence before": ("m4a", ["-af", "adelay=3000:all=1", *AAC]),
    "louder and equalised": ("m4a", ["-af", "bass=g=5,treble=g=4,acompressor=threshold=0.1:ratio=6:makeup=4,alimiter", *AAC]),
}
# Another edition made from the same recording: an import that wants one must not take the other.
OTHER = {
    "words silenced": ("m4a", ["-af", "volume=0:enable='" + "+".join(f"between(t,{t},{t}.4)" for t in (21, 34, 47, 58)) + "'", *AAC]),
    "4 % faster": ("m4a", ["-af", "asetrate=44100*1.04,aresample=44100", *AAC]),
}


class Remote(io.RawIOBase):
    """A remote file read by ranges, so that one member of a huge archive can be had without the rest."""

    def __init__(self, url, chunk):
        self.url, self.chunk, self.position, self.parts, self.received = url, chunk, 0, {}, 0
        request = urllib.request.Request(url, method="HEAD", headers={"User-Agent": "match-study/0.1"})
        with urllib.request.urlopen(request, timeout=30) as response:
            self.size = int(response.headers["Content-Length"])

    def seekable(self):
        return True

    def readable(self):
        return True

    def tell(self):
        return self.position

    def seek(self, offset, whence=0):
        self.position = {0: offset, 1: self.position + offset, 2: self.size + offset}[whence]
        return self.position

    def part(self, index):
        if index not in self.parts:
            if len(self.parts) >= 24:
                self.parts.pop(next(iter(self.parts)))
            start = index * self.chunk
            request = urllib.request.Request(self.url, headers={
                "Range": f"bytes={start}-{min(self.size, start + self.chunk) - 1}", "User-Agent": "match-study/0.1"})
            with urllib.request.urlopen(request, timeout=60) as response:
                self.parts[index] = response.read()
            self.received += len(self.parts[index])
        return self.parts[index]

    def readinto(self, buffer):
        index, start = divmod(self.position, self.chunk)
        if self.position >= self.size:
            return 0
        piece = self.part(index)[start:start + len(buffer)]
        buffer[:len(piece)] = piece
        self.position += len(piece)
        return len(piece)


def select():
    WORK.mkdir(parents=True, exist_ok=True)
    catalogue = WORK / "raw_tracks.csv"
    if not catalogue.exists():
        with zipfile.ZipFile(io.BufferedReader(Remote(ARCHIVE + "fma_metadata.zip", 1 << 23), 1 << 20)) as archive:
            catalogue.write_bytes(archive.read("fma_metadata/raw_tracks.csv"))
    csv.field_size_limit(10**9)
    families = defaultdict(list)
    with catalogue.open(newline="") as rows:
        for r in csv.DictReader(rows):
            seconds = sum(int(x) * 60**i for i, x in enumerate(reversed(r["track_duration"].split(":"))))
            key = base(r["track_title"])
            if COARSE.search(r["track_title"]):  # the references are published
                continue
            if "creativecommons.org/licenses" not in r["license_url"] or not 75 <= seconds <= 280 or len(key) < 4 or key.isdigit():
                continue
            plain = unicodedata.normalize("NFKD", r["track_title"]).encode("ascii", "ignore").decode()
            kinds = sorted(k for k, pattern in VERSIONS.items() if re.search(pattern, plain, re.I))
            families[r["artist_id"], key].append({
                "id": int(r["track_id"]), "artist": r["artist_name"], "title": r["track_title"], "album": r["album_title"],
                "seconds": seconds, "kinds": kinds, "licence": r["license_url"], "url": r["track_url"]})
    rng, chosen, used = random.Random(SEED), [], set()
    for kind, count in WANTED.items():
        options = []
        for (artist, _), rows in sorted(families.items()):
            # "Radio edit" may be shorter as well as clean; a clean remix is another recording.
            versions = [r for r in rows if kind in r["kinds"] and set(r["kinds"]) <= {kind, "edit" if kind == "clean" else kind}]
            for version in versions[:1]:
                plain = [r for r in rows if not r["kinds"]]
                plain.sort(key=lambda r: (r["album"] != version["album"], abs(r["seconds"] - version["seconds"]), r["id"]))
                if plain:
                    options.append((artist, plain[0], version))
        rng.shuffle(options)
        taken = 0
        for artist, original, version in options:
            if artist in used or taken == count:
                continue
            used.add(artist)
            chosen.append({"kind": kind, "set": "calibration" if taken % 2 == 0 else "evaluation", "original": original, "version": version})
            taken += 1
    REFERENCES.parent.mkdir(parents=True, exist_ok=True)
    write(chosen)
    print(f"{len(chosen)} families", {k: sum(1 for c in chosen if c["kind"] == k) for k in WANTED})


def write(families):
    REFERENCES.write_text(json.dumps({
        "source": "FMA dataset (https://github.com/mdeff/fma). Each track belongs to its author, under the licence it names.",
        "seed": SEED, "families": families}, ensure_ascii=False, indent=1) + "\n")


def audio(track):
    return WORK / "audio" / f"{track['id']:06d}.mp3"


def fetch():
    families = json.loads(REFERENCES.read_text())["families"]
    wanted = [t for f in families for t in (f["original"], f["version"])]
    remote = Remote(ARCHIVE + "fma_full.zip", 1 << 20)
    with zipfile.ZipFile(io.BufferedReader(remote, 1 << 16)) as archive:
        for track in wanted:
            path = audio(track)
            if not path.exists():
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(archive.read(f"fma_full/{track['id'] // 1000:03d}/{track['id']:06d}.mp3"))
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            if track.setdefault("sha256", digest) != digest:
                sys.exit(f"{path}: not the file the study used")
    write(families)
    print(f"{len(wanted)} files, {sum(audio(t).stat().st_size for t in wanted) >> 20} MiB; {remote.received >> 20} MiB received")


def fingerprint(path):
    """Fingerprint of a whole file, with what it cost: seconds, CPU seconds and peak memory of FFmpeg."""
    started = time.perf_counter()
    process = subprocess.Popen(["ffmpeg", "-v", "error", "-nostdin", "-protocol_whitelist", "file,pipe", "-i", str(path), "-map", "0:a:0",
                                "-f", "chromaprint", "-fp_format", "raw", "-"], stdout=subprocess.PIPE)
    raw = process.stdout.read()
    _, status, usage = os.wait4(process.pid, 0)
    process.returncode = os.waitstatus_to_exitcode(status)
    if process.returncode:
        sys.exit(f"FFmpeg could not read {path}")
    return raw, {"seconds": time.perf_counter() - started, "cpu": usage.ru_utime + usage.ru_stime, "rss": usage.ru_maxrss / 1024}


def compare(left, right):
    """Share of bits that differ at the best alignment (up to 20 s apart), and in its worst 10 seconds."""
    frames = 160  # 0.124 s each
    best = (1.0, 0)
    for offset in range(-frames, frames + 1):
        a, b = left[max(0, offset) * 4:], right[max(0, -offset) * 4:]
        n = min(len(a), len(b)) // 4 * 4
        if n >= 200 * 4:
            different = (int.from_bytes(a[:n], "little") ^ int.from_bytes(b[:n], "little")).bit_count() / (8 * n)
            best = min(best, (different, offset))
    a, b = left[max(0, best[1]) * 4:], right[max(0, -best[1]) * 4:]
    n = min(len(a), len(b)) // 4
    windows = [(int.from_bytes(a[i * 4:(i + 80) * 4], "little") ^ int.from_bytes(b[i * 4:(i + 80) * 4], "little")).bit_count() / 2560
               for i in range(0, max(1, n - 80), 20)]
    return best[0], max(windows)


def percentile(values, q):
    values = sorted(values)
    return values[min(len(values) - 1, round(q * (len(values) - 1)))]


def run():
    families = json.loads(REFERENCES.read_text())["families"]
    costs, prints = [], {}

    def derive(job):
        number, name, folder = job
        source = audio(families[number]["original"])
        extension, options = {**SAME, **OTHER}[name]
        out = Path(folder) / f"{number}-{re.sub('[^a-z0-9]+', '-', name)}.{extension}"
        head = options[:2] if options[0] == "-ss" else []
        subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-y", *head, "-i", str(source), "-map", "0:a:0", "-ar", "44100",
                        *options[len(head):], str(out)], check=True)
        result = fingerprint(out)
        out.unlink()
        return (number, name), result

    def plain(job):
        number, name = job
        return job, fingerprint(audio(families[number][name]))

    started = time.perf_counter()
    with tempfile.TemporaryDirectory(prefix="requiem-match-") as folder, ThreadPoolExecutor(WORKERS) as pool:
        numbers = range(len(families))
        jobs = pool.map(derive, [(n, name, folder) for n in numbers for name in (*SAME, *OTHER)])
        files = pool.map(plain, [(n, name) for n in numbers for name in ("original", "version")])
        for key, (raw, cost) in (*files, *jobs):
            prints[key] = raw
            costs.append(cost)
    # Each pair: the reference, a candidate, and whether an import may take one for the other.
    pairs, compared = [], []

    def add(n, other, truth, kind):
        begin = time.perf_counter()
        mean, worst = compare(prints[n, "original"], prints[other])
        compared.append(time.perf_counter() - begin)
        pairs.append({"family": n, "set": families[n]["set"], "kind": kind, "same": truth, "mean": mean, "worst": worst})

    for n, family in enumerate(families):
        for name in (*SAME, *OTHER):
            add(n, (n, name), name in SAME, name)
        add(n, (n, "version"), family["kind"] == "remaster", "published: " + family["kind"])
        for step in (1, 7, 13):
            add(n, ((n + step) % len(families), "original"), False, "another song")
    (WORK / "measured.json").write_text(json.dumps([pairs, costs, compared, time.perf_counter() - started]))
    report()


def decide(pairs, mean, worst):
    return [p["mean"] <= mean and p["worst"] <= worst for p in pairs]


def limits(pairs):
    """Rules taken from the calibration half alone: the most that accepts nothing wrong, and the least that accepts
    every copy of the same recording."""
    same, wrong = ([p for p in pairs if p["same"] is truth] for truth in (True, False))
    options = [(m, w) for m in sorted({p["mean"] for p in pairs}) for w in sorted({p["worst"] for p in pairs})]
    strict = max((o for o in options if not any(decide(wrong, *o))), key=lambda o: (sum(decide(same, *o)), -o[0], -o[1]))
    return {"nothing wrong": strict, "every copy": (max(p["mean"] for p in same), max(p["worst"] for p in same))}


def report():
    pairs, costs, compared, elapsed = json.loads((WORK / "measured.json").read_text())
    families = json.loads(REFERENCES.read_text())["families"]
    # A remaster is the same recording and another edition: it is shown apart and judges no rule.
    judged = [p for p in pairs if p["kind"] != "published: remaster"]
    out = {"families": len(families), "pairs": len(pairs), "rules": {}, "kinds": {}}
    for name, (mean, worst) in limits([p for p in judged if p["set"] == "calibration"]).items():
        rows = {}
        for half in ("calibration", "evaluation"):
            part = [p for p in judged if p["set"] == half]
            accepted = [p for a, p in zip(decide(part, mean, worst), part, strict=True) if a]
            rows[half] = {"same": sum(p["same"] for p in part), "accepted": sum(p["same"] for p in accepted),
                          "other": sum(not p["same"] for p in part), "wronglyAccepted": sum(not p["same"] for p in accepted),
                          "wrongKinds": dict(Counter(p["kind"] for p in accepted if not p["same"]))}
        out["rules"][name] = {"mean": round(mean, 4), "worst": round(worst, 4), **rows}
    for kind in dict.fromkeys(p["kind"] for p in pairs):
        rows = [p for p in pairs if p["kind"] == kind]
        out["kinds"][kind] = {"pairs": len(rows), "same": rows[0]["same"], **{
            key: [round(f([p[key] for p in rows]), 3) for f in (min, statistics.median, max)] for key in ("mean", "worst")}}
    out["cost"] = {"fingerprints": len(costs), "elapsedSeconds": round(elapsed, 1),
                   **{key: [round(percentile([c[key] for c in costs], q), 2) for q in (0.5, 0.95)] for key in ("seconds", "cpu", "rss")},
                   "compareMs": [round(percentile(compared, q) * 1000, 1) for q in (0.5, 0.95)],
                   "aacBytesPerSong": round(statistics.median(f["original"]["seconds"] for f in families) * 16000)}
    print(json.dumps(out, ensure_ascii=False, indent=1))


if __name__ == "__main__":
    {"select": select, "fetch": fetch, "run": run, "report": report}[sys.argv[1]]()
