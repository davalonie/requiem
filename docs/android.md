# Android app

## How it is built

The app is the same Svelte interface as the web (`frontend/`), built in `android` mode and carried inside
[Tauri](multiplatform/app.md) (`src-tauri/`). Under it, Kotlin does what a web page cannot do well:

| Part | Where | What it does |
| --- | --- | --- |
| Interface | `frontend/src` (shared with the web; phone-only bits behind `mobile` / `.android`) | Every screen, including sign-in |
| Bridge | `android/app/src/main/java/com/requiem/app/web/` | The only screen (`MainActivity`) and the orders the page may give (`DevicePlugin`), in three groups: signing in, music and files ([how](multiplatform/android.md#the-screen)) |
| Playback | `…/playback/` | Media3 player and `MediaLibraryService`: sound, notification and lock-screen controls, data saving |
| Session | `…/core/`, `crates/requiem-ffi` | [Requiem Core](multiplatform/core.md) through JNI: queue, shuffle, listens and what to do without a connection, the same rules as the web ([how](multiplatform/android.md#the-session)) |
| Offline | `…/offline/` | Song cache, Wi-Fi prefill, downloads (Media3 `DownloadService`) |
| Playlists offline | `…/data/lists/` | Answers the page about playlists and favourites when the server cannot, keeps the changes and sends them later (`OfflineLists`, `ListMerge`) |
| Session and data | `…/security/`, `…/data/`, `…/homelab/` | Sign-in, session in Android Keystore, server API clients |
| Android Auto | `…/auto/`, `PlaybackService` | Browse and play from the car through the media library service |

The page opens from the bundled files, also on a cold start without connection. Screens talk to the server through
the native HTTP client with the account's session. The queue, position, audio, downloads, listens and Android Auto
belong to the playback service, so music keeps playing with the interface closed.

Until version 0.7.0 there was also a separate Android interface written in Jetpack Compose. It was removed in
0.8.0; the tags `recuperar-interfaz-compose` and `ultima-app-kotlin` keep it in the history. The phone screens were
ported from it, and comments in the web code that cite files such as `ui/player/QueueSheet.kt` refer to that
interface: `git show ultima-app-kotlin:android/app/src/compose/java/com/armonia/app/ui/player/QueueSheet.kt`.

## Requirements

JDK 25, the Android SDK (platform 37, build-tools 36.0.0), the NDK r29 (`NDK_HOME`), Rust through rustup, Node 24
with npm, and Bubblewrap (`bwrap`) for the sandboxed build. `tools/preparar-entorno.sh` installs the SDK and the web dependencies into `runtime/`; see
[development.md](development.md).

## Signing

Android only installs an update over the app if it is signed with the same key. Keep the keystore and its password
file in [`firma-android/`](../firma-android/README.md) (git only tracks its README) and a ciphered copy off the
machine. Export:

```sh
export MUSIC_KEYSTORE_FILE="$PWD/firma-android/test-signing.jks"
export MUSIC_KEYSTORE_PASSWORD_FILE="$PWD/firma-android/test-signing.password"
export MUSIC_KEY_ALIAS=laboratory   # the alias of your key: keytool -list -keystore firma-android/test-signing.jks
```

If the key entry has its own password, set `MUSIC_KEY_PASSWORD`. Release builds refuse to run without a key.

## Building

```sh
python3 tools/android/build_android.py :app:assembleRelease :app:testDebugUnitTest
```

The script builds the web, Tauri and Requiem Core first (with the system's Node, Rust and NDK), then runs the project's Gradle wrapper inside
Bubblewrap with no network except a proxy limited to the dependency repositories, and the key mounted read-only.
The APK and test reports are copied to new folders under `runtime/android/` (it prints their paths).

On a machine with little memory (7 GiB), add:

```sh
  --max-workers=1 -x :app:lintVitalAnalyzeRelease -Pkotlin.compiler.execution.strategy=in-process \
  '-Dorg.gradle.jvmargs=-Xmx1280m -XX:MaxMetaspaceSize=512m -XX:ActiveProcessorCount=2 -Dfile.encoding=UTF-8'
```

To run Gradle directly (Android Studio, CI): `cd android && ./gradlew :app:assembleDebug` (run `npm ci` in `frontend/`
first). Gradle then runs `tools/android/build-rust.sh`, which builds the web, puts it inside Tauri's library and
builds Requiem Core: both libraries for each kind of phone, and Core for the computer's unit tests. On a small
computer build them before, so that the Rust compiler and Gradle do not run at once:

```sh
CARGO_BUILD_JOBS=1 tools/android/build-rust.sh runtime/android/rust
cd android && ./gradlew :app:testDebugUnitTest -PmusicPrebuiltRust="$PWD/../runtime/android/rust"
```

| Gradle property | Default | Meaning |
| --- | --- | --- |
| `musicApplicationId` | `io.github.davalonie.requiem` | Application ID (debug adds `.debug`) |
| `musicAppName` | `Requiem` | Name under the icon |
| `musicVersionCode` | `10097` (1.0.0-rc.3) | Version code |
| `musicPrebuiltRust` | — | Folder `tools/android/build-rust.sh` already filled |
| `musicAbis` | `arm64-v8a,armeabi-v7a,x86_64` | Kinds of phone to build the Rust libraries for |

## Installing and updating

```sh
adb install -r path/to/app-release.apk
```

`-r` updates in place and keeps the session, the cache and the downloads. Never uninstall to update: it deletes
everything the app keeps on the phone. Requiem 0.9.0 has a new application ID, so it installs next to the old
Armonia app instead of updating it; uninstall Armonia once you have moved.

On first start, enter the HTTPS address of your server (`MUSIC_PUBLIC_ORIGIN`). Release builds only accept HTTPS;
debug builds also accept HTTP, for the lab.

## Android Auto

The car browses the library through the same `MediaLibraryService` and plays with the same player, with the phone's
interface closed. `auto/CarLibrary` holds what there is to browse, search and ask for; `LibrarySessionCallback`, what the
session does with it.

- **Browsing.** Four tabs, the most Android Auto shows: Inicio (recent playlists, the generated ones, new releases and
  albums; the downloads when there is no connection), Recientes, Playlists (favourites first, then Navidrome's and the
  mixed ones) and Biblioteca. Long lists are split by letter. A car returns only the id of the row that was touched, so
  the id names its list (`auto/CarIds`) and the whole list plays from that song.
- **Buttons.** Shuffle, like, repeat and radio beside what is playing; add to queue and radio on each song's row. The
  radio keeps the song playing and replaces what came after it.
- **Heart.** The player's heart likes the song that plays, from the library or from outside it (`auto/CarFavourites`).
  The server keeps the heart and the stars of an outside song together, so they are read again before saving: stars
  given on the phone are kept, and nothing is saved when they cannot be read.
- **Voice.** «Pon … en Requiem» looks in the library and the playlists first and then outside (`auto/CarVoice`). With
  nothing in particular it goes on with the queue, or starts the daily mix. `PlayFromSearchActivity` answers the same
  request made to the phone.
- **Covers.** The car draws them from its own process and cannot sign in to the server. It gets `content://` addresses
  signed for one account and one cover, which `CarCoverProvider` answers from the phone's image cache.
- **After a disconnection** music stays paused, and a Play that arrives by itself when the headphones come back is not
  obeyed. One from Android Auto is, two seconds after the disconnection or later: it comes from the person, or from their
  own setting to start the music in the car. Choosing a song, or pressing Play on the phone, always starts it again.

To see a sideloaded build in the car, enable **Unknown sources** in Android Auto's developer
settings. [Testing media apps in Android Auto](https://developer.android.com/training/cars/testing#unknown-sources)

The instrumentation test `CarLibraryTest` checks the catalogue through Android's classic media browser and playback
through Media3. It needs a signed-in debug app and the name of a playlist:

```sh
cd android && ./gradlew :app:assembleDebug :app:assembleDebugAndroidTest
adb install -r app/build/outputs/apk/debug/app-debug.apk
adb install -r app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
adb shell am instrument -w -e playlist "Playlist name" \
  io.github.davalonie.requiem.debug.test/androidx.test.runner.AndroidJUnitRunner
```

Without `-e playlist` both tests are skipped.

## Measured footprint

Measured on 26-11-2026 in the lab emulator (Android 15, software GPU), release builds of 0.7.0 (Compose) and of the
WebView interface, same account:

| | Compose (0.7.0) | WebView interface |
| --- | --- | --- |
| Memory at rest (PSS) | 79 MB | 163 MB (96 app + 67 WebView) |
| Memory while playing | 89 MB | 175 MB |
| CPU while playing, screen off | 3.4 % | 2.9 % |
| CPU while playing, Home on screen | 4.9 % | 8.7 % |
| Cold start to first frame (median) | 1024 ms | 1163 ms |

The WebView costs about 85–100 MB more memory. Background playback, where most listening happens, costs the same
because it runs in the shared playback service.
