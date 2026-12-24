"""Writes import_batches.json: what 0.X's `routes/import_batch.py` makes of each request body and
each Exportify archive, so that `library::imports::batch` can require the Rust batch to read them
the same way.

Run from the repository root with the backend's environment:
`.venv/bin/python server/tests/import_batches.py`.
"""

import base64
import io
import json
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "middleware"))

from fastapi import HTTPException  # noqa: E402
from pydantic import ValidationError  # noqa: E402

from routes import import_batch  # noqa: E402

HEADER = "Track Name,Artist Name(s),Album Name,Duration (ms)\n"


def track(**extra):
    return {"title": "Brisa", "artist": "Faro Sur", **extra}


SPOTIFY = [
    ("plain", {"playlists": [{"name": "Viaje", "tracks": [
        track(album="Costa", artists=["Faro Sur", " Ola Lenta ", "Faro Sur", ""], albumArtist=" Faro Sur ",
              trackNumber=3, discNumber=1, releaseDate="2015-04-02", duration=201.5, isrc="ESA011500001",
              sourceId="aaa"),
        {"title": "  ", "artist": ""},
        {},
    ]}]}),
    ("names trimmed", {"playlists": [{"name": "  Viaje  ", "tracks": [track()]}, {"name": " ", "tracks": [track()]}]}),
    ("empty playlist", {"playlists": [{"name": "Vacía", "tracks": []}]}),
    ("lax numbers", {"playlists": [{"name": "N", "tracks": [
        track(trackNumber="7", discNumber=2.0, duration="200"),
        track(trackNumber=True, duration=1),
        track(duration=0), track(duration=-3), track(duration=86400), track(duration=86400.5),
        track(trackNumber=0, discNumber=100, releaseDate="2015-13"),
        track(trackNumber=1000, discNumber=99, releaseDate=" 1999-12 "),
    ]}]}),
    ("bad float", {"playlists": [{"name": "N", "tracks": [track(duration=2.5, trackNumber=2.5)]}]}),
    ("string number with spaces", {"playlists": [{"name": "N", "tracks": [track(trackNumber=" 5 ")]}]}),
    ("number as title", {"playlists": [{"name": "N", "tracks": [track(title=5)]}]}),
    ("null title", {"playlists": [{"name": "N", "tracks": [track(title=None)]}]}),
    ("null fields", {"playlists": [{"name": "N", "tracks": [track(isrc=None, sourceId=None, releaseDate=None,
                                                                   duration=None, trackNumber=None)]}]}),
    ("unknown keys", {"playlists": [{"name": "N", "extra": 1, "tracks": [track(color="red")]}], "x": 2}),
    ("too long title", {"playlists": [{"name": "N", "tracks": [track(title="t" * 301)]}]}),
    ("longest title", {"playlists": [{"name": "N", "tracks": [track(title="t" * 300, artist="a" * 600)]}]}),
    ("unicode length", {"playlists": [{"name": "ñ" * 150, "tracks": [track(title="😀" * 300)]}]}),
    ("too long name", {"playlists": [{"name": "n" * 151, "tracks": [track()]}]}),
    ("empty name", {"playlists": [{"name": "", "tracks": [track()]}]}),
    ("too many artists", {"playlists": [{"name": "N", "tracks": [track(artists=["a"] * 41)]}]}),
    ("artist not text", {"playlists": [{"name": "N", "tracks": [track(artists=["a", 3])]}]}),
    ("long date", {"playlists": [{"name": "N", "tracks": [track(releaseDate="2015-04-021")]}]}),
    ("no playlists", {"playlists": []}),
    ("missing playlists", {}),
    ("missing tracks", {"playlists": [{"name": "N"}]}),
    ("not an object", [1]),
    ("over the file limit", {"playlists": [{"name": "Larga", "tracks": [track(title=f"T{i}") for i in range(5002)]}]}),
    ("nan duration", {"playlists": [{"name": "N", "tracks": [track(duration="nan"), track(duration="inf")]}]}),
]

# Pydantic's lax numbers, one body each so that a refusal does not hide the others.
PROBES = ["+5", "-5", "5.0", "5.5", "1_000", "0x10", " 5\n", "\uff15", "1e1", "05", True, False, 1e20, 2.0, 2.5,
          -0.0, "", " ", "1.", ".5", 10**20, "10000000000000000000000", "nan", "NaN", "inf", "-inf", "Infinity",
          "-Infinity", " 2.5 ", "1e3", "1_000.5", "1__0", "_1", "1_", "+", "-0", "1.00", "1e400", None]
for at, value in enumerate(PROBES):
    SPOTIFY.append((f"track number {at}", {"playlists": [{"name": "N", "tracks": [track(trackNumber=value)]}]}))
    SPOTIFY.append((f"duration {at}", {"playlists": [{"name": "N", "tracks": [track(duration=value)]}]}))

# Answered as a summary (see `summary`); the Rust test rebuilds the request: one playlist named
# "Larga" whose tracks are track(title=f"T{i}") for i below `titles`.
LONG = {"over the file limit"}

STARTS = [
    {"selected": [0, 2]},
    {"selected": [1], "names": {"1": " Nuevo nombre "}},
    {"selected": [1], "names": {"x": "a"}},
    {"selected": []},
    {"selected": ["1"]},
    {"selected": [1.0]},
    {"selected": [1.5]},
    {"selected": [-1]},
    {"selected": list(range(201))},
    {"selected": [0], "names": {"0": 5}},
    {"selected": [0], "names": None},
    {},
]
STARTS += [{"selected": [v]} for v in PROBES]
STARTS += [{"selected": [0], "names": {k: "a"}} for k in [" 1", "+1", "1.0", "-1", "01", "1_0", "", "1e1"]]
STARTS += [{"selected": [0], "names": {"1": "a", "01": "b"}}]
REMOVES = [{"index": 0}, {"index": "2"}, {"index": -1}, {"index": 1.0}, {}, {"index": None}]
REMOVES += [{"index": v} for v in PROBES]
CONFIGS = [{"clientId": "0123456789abcdef0123456789abcdef"}, {"clientId": ""},
           {"clientId": "0123456789ABCDEF0123456789abcdef"}, {"clientId": "abc"}, {}, {"clientId": None}]

FILENAMES = ["my_playlist.csv", "Exportify/liked_songs.CSV", "_.csv", "a/b/c/ñandú_rock.csv", "x" * 200 + ".csv",
             "ß_sound.csv", "  spaced  .csv", "a.csv.csv", "no-extension"]


def archive(members, *, flag_utf8=True):
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in members:
            info = zipfile.ZipInfo(name)
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, data)
    raw = out.getvalue()
    return raw


def cp437_archive():
    """A name stored without the UTF-8 flag: zipfile reads it as CP437."""
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w") as z:
        z.writestr(zipfile.ZipInfo("lista_x.csv"), HEADER + "Brisa,Faro Sur,Costa,1000\n")
    raw = bytearray(out.getvalue())
    # Replace the "x" of the name (local header and central directory) by byte 0x81: CP437 "ü".
    for at in [i for i in range(len(raw)) if raw[i:i + 11] == b"lista_x.csv"]:
        raw[at + 6] = 0x81
    return bytes(raw)


def stored_archive():
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_STORED) as z:
        z.writestr("stored.csv", HEADER + "Brisa,Faro Sur,Costa,1000\n")
    return out.getvalue()


ZIPS = [
    ("two playlists", archive([("roadtrip.csv", HEADER + "Brisa,Faro Sur,Costa,200000\nMarea,Ola Lenta,,1000\n"),
                               ("liked_songs.csv", "\ufeff" + HEADER + "Luz,Mar,,\n")])),
    ("folders and other files", archive([("Exportify/", ""), ("Exportify/one.CSV", HEADER + "Brisa,Faro Sur,,\n"),
                                         ("readme.txt", "hola"), ("Exportify/sub/", "")])),
    ("unreadable members", archive([("latin.csv", (HEADER + "Canción,Niño,,\n").encode("latin-1")),
                                    ("lines.csv", "solo un titulo\n"),
                                    ("blank.csv", " \n"),
                                    ("header.csv", HEADER)])),
    ("too large member", archive([("big.csv", HEADER + "a" * (4 * 1024**2)), ("ok.csv", HEADER + "B,C,,\n")])),
    ("just under the limit", archive([("edge.csv", HEADER + "B,C,,\n" + " " * (4 * 1024**2 - len(HEADER) - 6))])),
    ("no csv", archive([("readme.txt", "x")])),
    ("empty archive", archive([])),
    ("too many playlists", archive([(f"p{i}.csv", HEADER) for i in range(201)])),
    ("most playlists", archive([(f"p{i}.csv", "B - C\n") for i in range(200)])),
    ("too large unpacked", archive([(f"z{i}.csv", "\n" * (4 * 1024**2)) for i in range(16)] + [("one.csv", "x")])),
    ("cp437 name", cp437_archive()),
    ("stored member", stored_archive()),
    ("not a zip", b"PK\x03\x04 not really"),
    ("text", b"Track Name\nBrisa\n"),
]


def validated(model, body):
    try:
        return {"ok": model.model_validate_json(json.dumps(body)).model_dump()}
    except ValidationError:
        return {"invalid": True}


def summary(parsed):
    """A long playlist as its count, ends and source facts: the whole of it is not kept here."""
    return [{"name": p["name"], "note": p["note"], "count": len(p["tracks"]), "first": p["tracks"][0],
             "last": p["tracks"][-1], "info": {k: v for k, v in (p["playlist"] or {}).items() if k != "tracks"}}
            for p in parsed]


def spotify(body):
    try:
        parsed_body = import_batch.SourceBatch.model_validate_json(json.dumps(body))
    except ValidationError:
        return {"invalid": True}
    original = import_batch._create
    import_batch._create = lambda source, parsed, sess: parsed
    try:
        return {"ok": import_batch.from_spotify(parsed_body, {})}
    finally:
        import_batch._create = original


def parsed_zip(raw):
    try:
        return {"ok": import_batch._parse_zip(raw)}
    except HTTPException as exc:
        return {"status": exc.status_code, "detail": exc.detail}


def main():
    out = {
        "spotify": [{"label": label, "body": body, "answer": spotify(body)} for label, body in SPOTIFY
                    if label not in LONG],
        "spotify_long": [{"label": label, "titles": len(body["playlists"][0]["tracks"]),
                          "summary": summary(spotify(body)["ok"])}
                         for label, body in SPOTIFY if label in LONG],
        "start": [{"body": b, "answer": validated(import_batch.Start, b)} for b in STARTS],
        "remove": [{"body": b, "answer": validated(import_batch.Remove, b)} for b in REMOVES],
        "config": [{"body": b, "answer": validated(import_batch.LoginConfig, b)} for b in CONFIGS],
        "names": [{"file": f, "name": import_batch._display_name(f)} for f in FILENAMES],
        "cp437": bytes(range(256)).decode("cp437"),
        "zips": [{"label": label, "zip": base64.b64encode(raw).decode(), "answer": parsed_zip(raw)}
                 for label, raw in ZIPS],
    }
    path = Path(__file__).with_suffix(".json")
    path.write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n")
    print(f"{sum(len(v) for v in out.values() if isinstance(v, list))} cases and the CP437 table in {path.name}")


if __name__ == "__main__":
    main()
