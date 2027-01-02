# Development

## Repository layout

| Path | Contents |
| --- | --- |
| `server/` | The server in Rust (Axum, Tokio), the converter from 0.X, the Python helper and the `Dockerfile` of the image |
| `middleware/` | The 0.X server (FastAPI, Python 3.12). It is not in the image: it stays as the reference the Rust server is compared with ([`tests/reference`](../tests/reference/README.md)) |
| `crates/` | Rust workspace members: the playback contract, Requiem Core and its WASM binding |
| `frontend/` | The Svelte web app, also carried inside the Android app (`--mode android`) |
| `android/` | The Android app: the bridge to Tauri and the Kotlin core (one Gradle project, module `app`) |
| `tools/` | Development, lab, build and release tools ([tools.md](tools.md)) |
| `tests/` | `reference/`: frozen 0.X captures and the differential comparator; `contracts/`: shared playback examples |
| `config/` | Example of administrator-authorized sources |
| `docs/` | This documentation |
| `firma-android/` | Your Android signing key (git only tracks its README) |
| `runtime/` | Everything generated locally: SDK, caches, lab data, build outputs (ignored by git) |

## Prepare a Linux x86-64 workstation

Install [rustup](https://rustup.rs), Node 24 with npm, JDK 25, Docker with Compose, Bubblewrap (`bwrap`), FFmpeg, curl
and unzip. Export `JAVA_HOME` pointing to the JDK. For the browser's system packages, Playwright offers
`python -m playwright install-deps chromium webkit`.

Then run, from the clone:

```sh
tools/preparar-entorno.sh
```

If `python3.12` is missing (Ubuntu 26.04 no longer ships it), the script installs uv and its own CPython 3.12 in
`runtime/herramientas/`. rustup installs the compiler pinned in `rust-toolchain.toml`. The script then downloads the
Android tools into `runtime/`, installs the Python and web dependencies, builds the web and creates
44 fictitious tracks for the lab. The SDK may ask you to accept its licences. The Gradle distribution is downloaded
from the URL in `android/gradle/wrapper/gradle-wrapper.properties` and checked against its `distributionSha256Sum`
before it is placed in the Gradle cache.

| Variable | Use | Default |
| --- | --- | --- |
| `PYTHON` | Interpreter that creates the venv | `python3.12` |
| `REQUIEM_VENV` | Absolute path of the Python environment | `.venv` in the clone |
| `JAVA_HOME` | JDK for the Android build | required |
| `ANDROID_HOME` | Local SDK | `runtime/android-sdk` |
| `GRADLE_USER_HOME` | Gradle cache | `runtime/android/gradle-cache` |
| `PLAYWRIGHT_BROWSERS_PATH` | Browser cache | `runtime/browsers` |
| `REQUIEM_CHROMIUM` | Alternative Chromium for the web driver | Playwright's |
| `DOCKER_CONFIG` | Docker configuration for the lab and the release tools | `runtime/docker-config` |

Validated versions (22-11-2026): Android platform 37.0, build-tools 36.0.0, platform-tools 37.0.1, emulator 37.3.8
with an API 35 `default;x86_64` image, Gradle 9.7.1, Python 3.12.3, Node 24.20.0 with npm 11.19.0, Playwright
1.65.0.

## Tests

Activate the venv in each terminal and run from the root of the clone:

```sh
. .venv/bin/activate
(cd middleware && ruff check . && pytest -q tests)
(cd frontend && npm test && npm run build)
python3 tools/android/build_android.py :app:testDebugUnitTest :app:assembleDebug
(cd tests/reference && ruff check . && pytest -q)
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo build -p requiem-wasm --target wasm32-unknown-unknown --release
```

## The lab

The lab is an isolated install with fictitious data: its own Navidrome 0.66.0, the real Requiem server, generated
tracks and covers, and the fictitious user `ana`. It only listens on 127.0.0.1 and never touches a real install.

```sh
python tools/lab/lab.py up       # start the lab's Navidrome
python tools/lab/lab.py seed     # library, playlists and favourites for «ana»
python tools/lab/lab.py server   # Requiem on 127.0.0.1:18480, in the foreground
```

In another terminal, `python tools/web/web.py tools/web/recorrido.py` signs in with Chromium, visits Inicio and
Biblioteca and saves screenshots in `runtime/capturas/`. Stop the server with Ctrl+C and run
`python tools/lab/lab.py down`. The lab data stays in `runtime/lab/`.

To test the Android app against the lab, run it in an emulator and forward the port with
`adb reverse tcp:18480 tcp:18480`; debug builds accept `http://127.0.0.1:18480`. `tools/lab/camino_lento.py` puts a
slow, delayed link between the emulator and the lab server, because the emulator's own network throttling does not
apply.

## Continuous integration

All changes to `main` go through a pull request. Checks run on the pull request and do not repeat after merge.

| Workflow | Runs on | What it does |
| --- | --- | --- |
| [Pull request validation](../.github/workflows/pull-request.yml) | Every pull request | Selects the checks below by path and reports their combined result as the required `validate` check |
| [Backend and web validation](../.github/workflows/middleware-ci.yml) | Pull requests that touch 0.X, the web, the Core, the helper, the captures, or a client whose calls the route inventory reads | Ruff, pytest, web tests and build, reference captures, Python helper |
| [Rust validation](../.github/workflows/rust-ci.yml) | Pull requests that touch the Cargo workspace, `crates/`, `server/`, `middleware/`, `tests/contracts/` or the 0.X captures | rustfmt, clippy, tests, and a WASM build that must not depend on the server |
| [Android validation](../.github/workflows/android-build.yml) | Pull requests that touch `android/`, `src-tauri/`, `plugins/`, `frontend/`, `crates/` or `tests/contracts/` | Requiem Core for Android, debug APK, JVM tests and the instrumentation APK, without signing secrets |
| [iOS validation](../.github/workflows/ios-ci.yml) | Pull requests that touch `ios/` | Checks the package manifest and Swift syntax on Linux |
| [Build iOS for simulator](../.github/workflows/ios-build.yml) | Manual | Builds the Swift package with Xcode on macOS without signing |
| [Validate Docker image](../.github/workflows/docker-publish.yml) | Pull requests that touch the image, the Compose files or `tools/release/`, and manual | Builds the image without pushing, checks it alone and walks through a clean installation and the three modes of the Python helper |
| [Installed app validation](../.github/workflows/app-build.yml) | Pull requests that touch `src-tauri/`, `plugins/`, `frontend/`, `crates/` or `tests/contracts/`, and manual | The Tauri app on Linux, a debug build without signing, and on Windows, with its installer, installed and used against the real server |
| [macOS app validation](../.github/workflows/app-macos.yml) | With the previous one, and manual | The Tauri app on macOS and its DMG. `validate` does not wait for it |
| [iOS app validation](../.github/workflows/app-ios.yml) | With the previous one, and manual | The iPhone app in Apple's simulator, used against the real server, the tests of its player, and the IPA without a signature. `validate` does not wait for it |
| [Release candidate](../.github/workflows/candidate.yml) | Manual | Everything of one revision to install and try, with checksums. It publishes nothing ([how to use it](multiplatform/build-and-release.md#candidate)) |

`CHECKS`, in `tools/ci/checks.py`, is the list of paths of each check. Changes to a validation workflow also trigger its checks. Changes to the pull request workflow run all of
them. For a docs-only pull request, `validate` passes once path selection succeeds. You can also run each
component workflow manually for diagnostics. The iOS syntax check of the prototype does not type-check Apple APIs.
To compile the prototype for the simulator, select **Actions → Build iOS for simulator → Run workflow**.

Publishing the image and the signed APK is a manual operator task; see [tools.md](tools.md#release).
