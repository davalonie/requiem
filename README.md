# Requiem

Requiem is a self-hosted music stack with a web app and an Android app (with Android Auto). It has two parts:

- **Navidrome** keeps the accounts and the music libraries.
- **Requiem** (this repository) is the server and the interface: it keeps each user's listening history, suggests
  music from it, and imports from Spotify playlists and YouTube.

![Albums in the web app's library, with the lab's fictitious music](docs/screenshots/web-library.png)

## What you can do

- Browse your library by artist, album or song, play it and arrange the queue (play next, add to the end,
  reorder, shuffle).
- Import a Spotify playlist from its link or from an Exportify CSV/ZIP. Review the matches and pick between
  recordings when there are several versions.
- Search YouTube and YouTube Music, listen without saving, or save authorized recordings into your library.
- Get a daily mix, a weekly list, artist and genre mixes and your artists' new releases from your listening history,
  and keep the music going with similar songs when a queue ends. Start a radio from a song or an artist, and say what
  you do not want recommended. Your history never leaves the server.
- On Android: offline downloads, a song cache that fills on Wi-Fi with what you play most, data saving on mobile
  networks, and playback from Android Auto.

The interface is in English and Spanish: it follows the browser or the phone, or the language chosen in Settings.

![An album playing in the web app](docs/screenshots/web-album.png)

<p>
  <img src="docs/screenshots/phone-home.png" alt="Home in the Android app" width="270">
  <img src="docs/screenshots/phone-player.png" alt="The full player in the Android app" width="270">
</p>

## How it fits together

```text
 Web browser ─┐                            ┌─ Navidrome   accounts, libraries, playlists (Subsonic API)
              ├─ HTTPS ─ Requiem ──────────┤
 Android app ─┘   (Rust server + web UI,   ├─ MusicBrainz, Wikimedia, iTunes…      optional, names and ids only
                   history, suggestions)   └─ YouTube, Spotify   optional, yt-dlp in a helper that sleeps
```

Only Requiem is published; Navidrome lives on an internal Docker network. See
[Architecture](docs/architecture.md).

## Quick start

On Linux with Docker Engine and Compose, in an empty folder (no clone, build or Python needed):

```sh
V=1.0.0-rc.4   # the version you install
curl -fLO "https://github.com/davalonie/requiem/releases/download/v$V/compose.yaml"
docker compose up -d --wait
```

**1.0.0-rc.4 is a release candidate**, to try: 1.0 is not finished ([roadmap](ROADMAP.md)). The stable version is
0.9.1, with [its own installation guide](https://github.com/davalonie/requiem/blob/v0.9.1/docs/installation.md).

Open `http://localhost:8000` and press **Crear cuenta de administrador** with a user name and a password. Do it
before publishing the server: until then, anyone who reaches it can. The single [installation guide](docs/installation.md)
has the options table, HTTPS for the Android app, your own Navidrome, Authentik, development from the code, what to
back up and how to update, also from 0.X.

The Android app is built with `python3 tools/android/build_android.py` and installed with
`adb install -r`. See [Android app](docs/android.md).

## Requiem 1.0 roadmap

The web and Android apps are available today. Those of computers and the iPhone are new.
The [roadmap](ROADMAP.md) tracks the move to shared playback rules and new desktop
and mobile clients. The diagram shows the target design.

```mermaid
flowchart TD
    UI["Shared Svelte interface"] <--> API["Requiem server · Rust"]
    UI <--> T["Tauri 2"]
    UI <--> W["Browser · HTML5 audio"]
    T <--> A["Android · Kotlin and Media3"]
    T <--> I["iOS · Swift and AVPlayer"]
    T <--> D["Linux, Windows and macOS · Rust and libmpv"]
    A & I & D <--> R["Requiem Core · native Rust"]
    W <--> B["Requiem Core · WebAssembly"]
```

| Client | Current status | Planned playback integration |
| --- | --- | --- |
| Browser | Available, with Requiem Core | Rust via WebAssembly |
| Android | Available, with Requiem Core, Tauri 2, Media3 and Android Auto | Done |
| iPhone | To try, signed by each person ([how](docs/iphone.md)) | Tauri 2 with AVPlayer, done |
| Linux, Windows and macOS | To try ([how](docs/computers.md)). Nobody has tried macOS on a real Mac | Tauri 2 with libmpv, done. Requiem Core still runs in the page |

See the [technical plan](docs/multiplatform/README.md), [tracking issue](https://github.com/davalonie/requiem/issues/59)
and [contribution guide](CONTRIBUTING.md).

## Documentation

| Guide | What it covers |
| --- | --- |
| [Architecture](docs/architecture.md) | Services, networks, accounts and where each request goes |
| [Installation](docs/installation.md) | Full stack, options, your own Navidrome, backups and updating from 0.X |
| [Access and files](docs/access.md) | Per-user libraries over one shared copy of each song, ports and backups |
| [Authentik sign-in](docs/authentik.md) | Optional single sign-on with Authentik (OIDC) |
| [Android app](docs/android.md) | How the app is built, signing, installing, Android Auto |
| [On an iPhone](docs/iphone.md) | Installing it with your own Apple account, renewing the signature, what to try |
| [On a computer](docs/computers.md) | Windows, macOS and Linux, and their security warnings |
| [Playback and cache](docs/playback-and-cache.md) | Streaming, light and data-saving copies, server and phone caches, downloads |
| [Library](docs/library.md) | When a song is saved into Navidrome and when it is not |
| [Recommendations](docs/recommendations.md) | Listening history, generated lists, new releases and similar songs |
| [Development](docs/development.md) | Environment, lab, tests and CI |
| [Tools](docs/tools.md) | Every script in `tools/` |

## YouTube and SoundCloud

Download only content whose download the service allows and for which you hold the rights or permission. See
the [YouTube terms of service](https://www.youtube.com/static?template=terms). YouTube features are off until the
administrator enables them with `MUSIC_YOUTUBE_CAPABILITIES` (see [Library](docs/library.md)).

SoundCloud is not a source: its API terms do not allow copying tracks into a library, downloading them to a
phone or caching them ([terms](https://developers.soundcloud.com/docs/api/terms-of-use#caching-and-downloading)).

## Credits

Requiem is a derivative work of Kobser, by Stefan Muri and contributors, distributed under GPL-3.0. Requiem's
changes started in November 2026. [Original project](https://github.com/stefan-muri/kobser).

CSV import accepts Spotify playlists exported with [Exportify](https://github.com/watsonbox/exportify), by
watsonbox.

## License

Requiem is distributed under GPL-3.0. [License text](LICENSE).
