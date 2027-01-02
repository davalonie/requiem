# Tools

Every script in the repository, what it is for and how to run it. Paths are relative to the root of the clone.

## Server maintenance (`middleware/tools/`)

They repair music files and are not in the image: run them from `middleware/` in a clone, with the Python environment
active. Accounts are managed with the server itself: `requiem-server reset-password` and `bind-oidc`
([access.md](access.md#if-the-only-administrator-forgets-the-password)).

| Tool | Purpose |
| --- | --- |
| `tools.review_recording_album` | Proposes, and then applies exactly, an album edition for a saved song ([library.md](library.md#reviewing-a-saved-songs-album)) |
| `tools.repair_album_artists` | Repairs albums split by collaborators in files imported before that fix; simulate, apply with a backup, restore |

## Development environment

| Tool | Purpose |
| --- | --- |
| `tools/preparar-entorno.sh` | Prepares a workstation: Android SDK, Gradle distribution (checksum verified), Python and web dependencies, lab tracks ([development.md](development.md)) |
| `tools/lock_python.py` | Run in the reviewed development venv to record the resolved dependency graph of 0.X in `middleware/requirements.lock`. The image installs the part the helper needs, `server/helper/requirements.lock`, and a test keeps both equal |

## Android build (`tools/android/`)

| Tool | Purpose |
| --- | --- |
| `tools/android/build_android.py [GRADLE_TASKS…]` | Builds the web, then runs Gradle inside Bubblewrap with the signing key mounted read-only. Default tasks: `:app:testDebugUnitTest :app:assembleRelease`. Outputs go to new folders under `runtime/android/` ([android.md](android.md#building)) |
| `tools/android/build-rust.sh OUT [ABI…]` | The Rust half of the app: the web inside Tauri's library and Requiem Core, for each kind of phone (`arm64-v8a`, `armeabi-v7a`, `x86_64`), Tauri's Kotlin classes, and Core for the computer's unit tests (`host`). Gradle runs it; needs Node and the NDK r29 |
| `tools/android/proxy.py` | Used by the build: the only network inside the sandbox, an HTTPS CONNECT proxy limited to the Google, Maven and Gradle repositories |

## Lab (`tools/lab/`)

| Tool | Purpose |
| --- | --- |
| `tools/lab/lab.py up\|seed\|server\|down` | The isolated lab: its own Navidrome, fictitious library and user `ana`, and the real Requiem on `127.0.0.1:18480` ([development.md](development.md#the-lab)) |
| `tools/lab/server_app.py` | The Requiem app the lab runs, with Spotify and YouTube replaced by fictitious answers |
| `tools/lab/canciones_datos.py` | Fictitious songs the size of real ones (AAC 128 kbit/s, 3:20–4:30, large embedded cover) to measure data use and start times |
| `tools/lab/compare_images.py --new IMAGE [--old 0.9.1] [--youtube]` | What 0.X and 1.0 cost, measured on the published images with invented data: memory, CPU and times ([results](multiplatform/performance.md)). About nine minutes, with nothing else running |
| `tools/lab/core_speed/run.sh` | Time of each step of Requiem Core in Rust, WebAssembly and JNI, with the shared examples |
| `tools/lab/nueva_importacion.py` | A new song tagged the way an import leaves it |
| `tools/lab/import_bench.py list [N]`, `import_bench.py 0x\|rust\|both [BINARY]` | One import of a real playlist, against the real YouTube Music and a fresh Navidrome: times, songs found and memory ([results](multiplatform/server.md#playlist-imports-85)) |
| `tools/lab/import_scale.py 0x\|rust COUNT [BINARY]` | One import of COUNT invented songs, first with an empty cache and then repeated, against the same made-up YouTube Music (`fake_provider.py`): times, CPU, memory, requests, questions and wrong songs as one JSON line ([results](multiplatform/server.md#playlist-imports-85)) |
| `tools/lab/save_sheet_lab.py [chromium\|webkit] [PICTURES]` | *Guardar en una playlist* in a real browser, with the connection cut and answers that are lost ([results](multiplatform/web.md#saving-into-playlists)). Under a minute |
| `tools/lab/recover_lab.py [chromium\|webkit] [PICTURES]` | Losing the whole music folder and recovering it from the page (#101), with a real Navidrome: two people who share songs keep their ids, stars, favourites and playlists. At the server's real pace: about three minutes |
| `tools/lab/home_rows_lab.py [chromium\|webkit] [PICTURES]` | The rows of cards of Inicio and Buscar in a real browser: their arrows with the mouse and the keyboard, and none on a phone. Under a minute |
| `tools/lab/navidrome_update_lab.py FROM TO [ZONE]` | Updates Navidrome under two people who share songs, and goes back: what each one keeps ([results](multiplatform/server.md#navidrome-0660)). Under a minute |
| `tools/lab/real_stack.py` | What these labs share: a real Navidrome with the built server, the page from its sources, and a proxy to cut between them. `NAVIDROME_BINARY` is Navidrome's program, for a computer without containers |
| `tools/lab/camino_lento.py` | A slow, delayed link between the emulator and the lab server (speed and delay read live from `camino-lento.json`) |
| `tools/lab/desktop_audio_lab.py SERVER LISTEN` | The player of computers against a real server and Navidrome: variants, seeking, an outage, a session and a certificate that are not valid ([results](multiplatform/desktop.md#libmpv-on-linux)). About a minute |
| `tools/lab/desktop_app_lab.py SERVER APP [PICTURES [PART]]` | The Linux app or its AppImage, used with keyboard and mouse against a real server and Navidrome: sign in, play, media keys, close, restart, search, download, play and save with the server off, a song that is gone, sign out, close in silence with and without a tray, and the entry of the AppImage in the menu ([results](multiplatform/desktop.md#the-linux-app)). Three parts at the same time, under three minutes |
| `tools/lab/installed_app_lab.py windows SETUP PICTURES` | The installer of Windows, installed and used on GitHub, with its media controls and its tray ([results](multiplatform/desktop.md#windows-and-macos)). `tools/app/lab-windows.sh` prepares the server inside WSL |
| `tools/lab/phone_app_lab.py SERVER APP [PICTURES [PART]]` | The iPhone app in a window of Linux: the queue, the lock screen, a call, mobile data, downloads, an outage and two accounts ([how to build it](multiplatform/ios.md#without-a-mac)). Three parts at the same time, under four minutes |
| `tools/lab/iphone_lab.py APP SERVER [PICTURES]` | The iPhone app in Apple's simulator, on a Mac: AVPlayer, the locked screen, downloads with the app closed and the Keychain. `tools/app/lab-macos.sh` brings what it needs |
| `tools/lab/match_corpus.py`, `tools/lab/match_audio.py select\|fetch\|run\|report` | The songs of the [matching study](multiplatform/matching.md), from MusicBrainz and the Free Music Archive, and its acoustic part |

### Studies (`tools/lab/studies/`)

One-off measurements kept so their results can be reproduced. Each one documents its question and method at the
top of the file; they only use the lab and fictitious data.

| Study | Question |
| --- | --- |
| `comprobar_ahorro.py` | Cover cache headers and the data-saving copy (Opus 64): first request, later ones and ranges |
| `comprobar_baja.py` | The retired 96 kbit/s low-quality copy: content, ranges and timings |
| `comprobar_detalles.py` | Track number, disc and original date on some songs of an album must not split it in Navidrome |
| `comprobar_ligera.py` | The light copy (no embedded cover): identical audio and time to start over fast and slow paths |
| `comprobar_reparacion.py` | What Navidrome 0.64.2 keeps when a file's album artist changes |
| `comprobar_ritmo.py` | Pacing: the start of a song at once and the rest at a steady rate; downloads whole |
| `medir_carga.py` | Time to the first bytes directly from Navidrome versus through Requiem |
| `simular_cola.py` | A slow shared link with a queue and a song skip, as on a poor mobile connection |

## Web driver (`tools/web/`)

| Tool | Purpose |
| --- | --- |
| `tools/web/web.py SCRIPT` | Drives the lab web app with Playwright; the script gets `page(width)`, `shot(page, name)` and `LAB`. Only for the lab |
| `tools/web/recorrido.py` | A short walk through the lab web (sign in, Inicio, Biblioteca) with screenshots |

## Release

| Tool | Purpose |
| --- | --- |
| `tools/release/smoke.py IMAGE` | Starts a built image in a throwaway container without network and checks health, the web app with Requiem Core, SQLite, the converter, FFmpeg, Deno and the helper; that at rest only the server runs; and that it stops cleanly |
| `tools/release/deploy.py` | Updates only the `music` service of a running 1.0 stack |
| `tools/release/assets.py VERSION` | Writes the files to attach to a release: `compose.yaml` with the image pinned to `ghcr.io/davalonie/requiem:VERSION`, plus `compose.minimo.yaml` and `compose.authentik.yaml`, and validates every combination. Also `requiem-backup.sh` in one file |
| `tools/backup/requiem-backup.sh` | Makes [the copy of an installation](installation.md#backing-up) (#102). In a clone it reads `requiem_backup.py`, beside it; `assets.py` puts both in the file that is distributed |
| `tools/release/stack_smoke.py --image IMAGE [--compose FILE]` | The install walk before publishing a beta: in a throwaway project, from an empty folder, creates the administrator, adds a second person from the panel, checks their library, records a listen of theirs, restarts and checks identity, library and history again, and that the Python helper starts, stays, leaves and comes back as each of its three modes says. With `--update-from 0.9.1` it starts from that published version, updates it, and goes back. With `--backup` it makes a copy while music plays, restores it in another empty folder and checks what came back |
| `tools/ci/candidate.py FOLDER VERSION REVISION` | Describes the files of a [release candidate](multiplatform/build-and-release.md#candidate): what each one is, the versions of the tools and the checksums |

`deploy.py` takes the stack directory (`--stack`), every active Compose file in order (`-f`), the new local image tag
(`--image`), the sha256 ID of the image in use (`--expected`) and the exact commit of the new image (`--commit`). The
new image must carry the OCI label `org.opencontainers.image.revision` with that commit, and the stack must select
its image through `MUSIC_IMAGE`. It checks that no download or import is running, stops only `music`, writes an
encrypted backup of its data and configuration to `backups/`, switches the image and checks the result; if that
fails it starts the previous image again. Keep the backup key outside the machine to be able to restore it. Create
it once in the stack folder:

```sh
(umask 077; python3 -c 'import base64, os; print(base64.urlsafe_b64encode(os.urandom(32)).decode())' > secrets/backup.key)
```

Build the image from a clean checkout of the commit you deploy:

```sh
REVISION=$(git rev-parse HEAD)
docker build --build-arg REQUIEM_COMMIT=$REVISION --build-arg REQUIEM_VERSION=1.0.0-rc.5 \
  -f server/Dockerfile -t requiem:local-${REVISION:0:12} .
python tools/release/smoke.py requiem:local-${REVISION:0:12}
```

It compiles Rust in release mode: on a machine with less than 8 GB of memory add `--build-arg CARGO_BUILD_JOBS=2`.

Published images are on the GitHub Container Registry as `ghcr.io/davalonie/requiem:<version>`, and signed APKs are
attached to the [GitHub releases](https://github.com/davalonie/requiem/releases).

Before publishing a beta, once its image is pushed, prepare the Compose files, walk through the install with them
and attach them to the release:

```sh
V=1.0.0-rc.5
python3 tools/release/assets.py $V
NEW="--image ghcr.io/davalonie/requiem:$V --compose runtime/release/$V/compose.yaml"
python3 tools/release/stack_smoke.py $NEW
python3 tools/release/stack_smoke.py $NEW --update-from 0.9.1
python3 tools/release/stack_smoke.py $NEW --backup --script runtime/release/$V/requiem-backup.sh
gh release upload v$V runtime/release/$V/*.yaml runtime/release/$V/requiem-backup.sh
```

A release candidate is created with `gh release create --prerelease`, and its image does not take the `latest` tag:
both stay on the last stable version.
