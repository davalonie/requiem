"""Writes import_sources.json: what 0.X's `services/spotify_client.py` answers for each input, so
that `library::imports::source` can require the Rust reader to answer the same.

Run from the repository root with the backend's environment:
`.venv/bin/python server/tests/import_sources.py`.
"""

import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "middleware"))

from services import spotify_client  # noqa: E402
from services.spotify_client import SpotifyError  # noqa: E402

HEADER = "Track Name,Artist Name(s),Album Name,Album Artist Name(s),Duration (ms),ISRC,Track Number,Disc Number,Release Date,Track URI"

EXPORTS = [
    ("exportify", HEADER + "\n"
     "Brisa,Faro Sur,Costa,Faro Sur,200000,ESA011500001,3,1,2015-04-02,spotify:track:aaa\n"
     "\"Luz, otra vez\",\"Ola Lenta, Mar\",Costa,\"Ola Lenta\",245500,,12,2,2015,spotify:track:bbb\n"),
    ("bom and crlf", "\ufeff" + HEADER + "\r\nBrisa,Faro Sur,Costa,,200000,,,,,\r\n"),
    ("escaped comma", "Track Name,Artist Name(s)\nCalle,Tyler\\, the Creator;Kali\n"),
    ("missing title keeps position", "Track Name,Artist Name(s),Duration (ms)\n,,\nBrisa,Faro Sur,0\n,Solo artista,abc\n"),
    ("blank rows skipped", "Track Name,Artist Name(s)\n\n  ,  \nBrisa,Faro Sur\n"),
    ("quoted newline", "Track Name,Artist Name(s)\n\"Dos\nlíneas\",Faro Sur\n"),
    ("quote inside field", "Track Name,Artist Name(s)\nab\"cd,Faro Sur\n\"ab\"cd,Faro Sur\n"),
    ("unterminated quote", "Track Name,Artist Name(s)\nBrisa,\"Faro Sur\n"),
    ("short rows", "Track Name,Artist Name(s),Album Name\nBrisa\nMarea,Faro Sur\n"),
    ("spanish headers", "Nombre de la canción,Nombre(s) del artista,Nombre del álbum,Duración de la canción (ms),URI de la canción\n"
     "Brisa,Faro Sur,Costa,200000,spotify:track:aaa\n"),
    ("header case and spaces", " TRACK NAME , ARTIST ,Duration_ms\nBrisa,Faro Sur,1e5\n"),
    ("odd durations", "Track Name,Artist Name(s),Duration (ms)\nA,B,inf\nC,D,nan\nE,F,-5\nG,H,86400001\nI,J,86400000\nK,L, 1500.5 \nM,N,1_000\n"),
    ("odd details", "Track Name,Artist Name(s),Track Number,Disc Number,Release Date\nA,B,0,100,2015-13\nC,D,999,99,999\nE,F, 07 ,x,2015-02-31\nG,H,1000,1,1999-12\n"),
    ("lines", "Faro Sur - Brisa\n\n  Ola Lenta  -  Luz  \nDJ - Uno - Dos\n"),
    ("lines bad", "Faro Sur - Brisa\nsolo un titulo\n"),
    ("lines dash only", " - Brisa\n"),
    ("long line fields", ("A" * 320) + " - " + ("T" * 320) + "\n"),
    ("only blanks", " \n\t\n"),
    ("separators", "Faro Sur - Brisa\u2028Ola - Luz\x0bMar - Sal\x1cRío - Agua\x85Fin - Uno\r\nÚltimo - Dos"),
    ("header only", HEADER + "\n"),
    ("header after blank line", "\n" + "Track Name,Artist Name(s)\nBrisa,Faro Sur\n"),
    ("unicode spaces", "\u3000Faro Sur\u3000-\u3000Brisa\x1f\n"),
    ("nul", "Track Name,Artist Name(s)\nBri\x00sa,Faro\n"),
    ("not csv header", "Title;Artist\nBrisa;Faro Sur\n"),
]
NAMES = ["Mi lista", "   ", "  Con espacios  ", "x" * 160]


def answer(call):
    try:
        playlist = call()
    except SpotifyError as exc:
        return {"error": str(exc)}
    return {"ok": playlist}


def embed(entity):
    data = {"props": {"pageProps": {"state": {"data": {"entity": entity}}}}}
    return '<html><script id="__NEXT_DATA__" type="application/json">' + json.dumps(data) + "</script></html>"


EMBEDS = [
    ("complete", embed({"name": "Viaje", "totalCount": 2, "trackList": [
        {"title": "Brisa", "subtitle": "Faro Sur", "duration": 200000, "uri": "spotify:track:aaa"},
        {"title": "Luz", "subtitle": "Ola Lenta", "duration": 245500.5, "uri": "spotify:track:bbb", "artists": [{"name": "Ola Lenta"}, {"name": "Mar"}]},
    ]})),
    ("partial", embed({"title": "Sin nombre", "trackCount": 9, "trackList": [{"title": "Brisa", "subtitle": "Faro Sur", "duration": True}]})),
    ("unknown total", embed({"name": "", "totalTracks": 0, "trackList": [{"title": "", "uri": "", "id": "x1"}, {}, "raro"]})),
    ("no tracks", embed({"name": "Vacía", "trackList": []})),
    ("too many", embed({"name": "Grande", "trackList": [{"title": "T"}] * 501})),
    ("no data", "<html></html>"),
    ("bad json", '<script id="__NEXT_DATA__">{oops</script>'),
    ("wrong shape", embed(None)),
]

API_TRACKS = [
    ("full", {"name": "Brisa", "duration_ms": 200000, "uri": "spotify:track:aaa", "type": "track",
              "artists": [{"name": "Faro Sur"}, {"name": ""}, {"x": 1}], "external_ids": {"isrc": "ESA011500001"},
              "track_number": 3, "disc_number": 1,
              "album": {"name": "Costa", "release_date": "2015-04-02", "artists": [{"name": "Faro Sur"}]}}),
    ("episode", {"name": "Charla", "type": "episode", "duration_ms": 1000}),
    ("local file", {"name": "", "id": "y", "track_number": True, "disc_number": 1.0, "album": {"release_date": 2015}}),
    ("null", None),
    ("type null", {"name": "Sin tipo", "type": None}),
]

URLS = ["https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=1", "spotify:playlist:abc123",
        "https://open.spotify.com/intl-es/playlist/AbC", "https://example.com/lista", "", "  playlist/ "]


def main():
    out = {"exports": [], "embeds": [], "api_tracks": [], "ids": []}
    for i, (label, text) in enumerate(EXPORTS):
        name = NAMES[i % len(NAMES)]
        out["exports"].append({"label": label, "text": text, "name": name,
                               "answer": answer(lambda text=text, name=name: spotify_client.parse_export(text, name))})
    for label, html in EMBEDS:
        def read(html=html):
            # The part of _fetch_embed after the download. One deliberate change: 0.X failed with
            # a 500 (AttributeError) when the entity was not an object; 1.0 answers as for a
            # missing entity.
            data = spotify_client._extract_next_data(html)
            if not data:
                raise SpotifyError("Couldn't read playlist data from Spotify (page format may have changed)")
            try:
                entity = data["props"]["pageProps"]["state"]["data"]["entity"]
                entity.get
            except (KeyError, TypeError, AttributeError) as e:
                raise SpotifyError("Couldn't find the tracks — make sure the playlist is public") from e
            name = entity.get("name") or entity.get("title") or "Imported playlist"
            track_list = entity.get("trackList") or []
            if len(track_list) > 500:
                raise SpotifyError("Import is limited to 500 tracks")
            tracks = [spotify_client._track(t, i, embed=True) for i, t in enumerate(track_list)]
            if not tracks:
                raise SpotifyError("Playlist has no tracks, or it isn't public")
            total = next((entity[k] for k in ("totalCount", "trackCount", "totalTracks")
                          if type(entity.get(k)) is int and entity[k] >= len(tracks)), None)
            return spotify_client._result(name, tracks, total, "embed",
                                          None if total == len(tracks) else "embed_partial_or_unknown")
        out["embeds"].append({"label": label, "html": html, "answer": answer(read)})
    for label, track in API_TRACKS:
        out["api_tracks"].append({"label": label, "track": track, "answer": spotify_client._track(track, 7)})
    for url in URLS:
        out["ids"].append({"url": url, "id": spotify_client.parse_playlist_id(url)})
    path = Path(__file__).with_name("import_sources.json")
    path.write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n")
    print(f"{len(out['exports'])} exports, {len(out['embeds'])} embeds, {len(out['api_tracks'])} tracks -> {path.name}")


if __name__ == "__main__":
    main()
