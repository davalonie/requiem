# Android

[Plan index](README.md) · [#67](https://github.com/davalonie/requiem/issues/67) · Lead: davalonie

The [app](../android.md) is Requiem's interface inside [Tauri](app.md), over a Kotlin service with
Media3, the cache, the downloads and Android Auto. The service asks [Requiem Core](core.md) what to
play.

## The session

There is one per process. The interface, the car, the headset and the notification reach the same
one, so it goes on with every screen closed.

| Piece under `android/app/src/main/java/com/requiem/app/` | Role |
| --- | --- |
| `core/NativeCore.kt` | The functions of `crates/requiem-ffi`: JSON in, JSON out |
| `core/PlaybackHost.kt` | The session: sends commands, runs Core's actions, passes on what the player reports. No Android classes, so its tests run on the computer |
| `playback/PlaybackSession.kt` | One host per process: account, file on the phone, suggestions, listens, connection |
| `playback/CoreEngine.kt` | ExoPlayer: the song playing and the one Core prepared, each with its load |
| `playback/CorePlayer.kt` | What the car and the notification see: Core's queue in its play order. Each press becomes a command |
| `playback/MusicPlayer.kt` | What the interface asks and sees |
| `playback/HeadsetReceiver.kt` | A key of the headphones or the car with the app closed: starts the service if a queue is kept |

The queue, shuffle, listen and offline rules Kotlin had are gone, with their tests. The shared
examples of `tests/contracts` run through JNI in every build.

### JNI and not UniFFI

- The service passes the contract's JSON, the same documents as the browser and the tests. UniFFI
  would generate a second set of types to keep in step with the contract.
- UniFFI's Kotlin side needs JNA, another native library in the app. JNI needs none.
- What JNI asks by hand is small: 14 functions with numbers and texts. An error or a panic in Rust
  arrives in Kotlin as an exception.

A long queue does not travel with every report. `view` answers the queue only when it changed.

### Rules of the phone

- **Shuffle.** The button of the player, the notification and the car stays on or off. Ajustes chooses
  between «Clásico» and «Inteligente» ([spacing](core.md)); with shuffle on, what remains is ordered
  again at once.
- **Lost connection.** The same second is tried again after 2, 5 and 10 s. Then Core goes on with
  the next song that is on the phone, and the message says how many were passed over. In airplane
  mode there is one retry only.
- **The server answers with an error.** `SongLoadErrors` decides, for the song that plays and for the one
  loaded ahead. A 4xx is final; 5xx, 408 and 429 are asked for four times at most.
  - Waiting for the song: after 1, 2 and 5 s. With song in hand: after 2, 8 and 18 s, so that a server that
    restarts is not heard.
  - `Retry-After` is obeyed. Further away than the last of those waits, the next song plays at once.
  - A song that failed while it was loaded ahead is passed over when its turn comes, without a silence.
  - Until 1.0.0-rc.3 Media3 and the app tried one on top of the other: 16 requests in 29 s, and no limit ahead.
  - Measured in an emulator by `PlaybackFailuresTest`, with ExoPlayer, Core and a server on the device: 410, one
    request; 503, four in 8 s, or in 28 s ahead; 25–33 ms between the songs around a failed one.
- **Headphones or car gone.** Music pauses. A Play that arrives by itself when they come back is not
  obeyed. Choosing a song in the car is.
- **Another app speaks for a moment.** Music goes on afterwards. If that app keeps the sound, it
  stays paused.
- **Restart.** The session is kept per account in the app's private files. It comes back paused at
  the same second. The queue of earlier versions is carried over once. Signing out forgets it, and
  so does closing the player.
- **App closed by Android.** Play on the headphones goes on at the same second without opening a
  screen. With no queue kept, the key does nothing.

### A newer version of the app

`data/AppUpdate.kt` installs a published version, only when the person presses *Actualizar*. The page says which
version and nothing else: the address is built here, always under this project's releases on GitHub, and without the
session of Requiem. The file is compared with its published SHA-256. Android refuses one with another signature, or an
older one. It needs *Instalar aplicaciones desconocidas*, which Android asks for the first time.

### Differences from 0.9.1

- Next and previous from the car, the headset and the phone follow one rule. Previous restarts the
  song after three seconds.
- Next on the last song waits for similar songs, as on the web.
- Suggestions arrive before the last song.
- Repeat one starts the song again with a short gap instead of joining its end and its start.
- A song that fails is skipped. After five failures in a row playback stops.
- Play on the headphones works after Android closes the app. 0.9.1 lost that key.
- The first start after the update opens Inicio in its default state: the last tab and the search
  source, which the page keeps by itself, were stored under Capacitor's address.
- In airplane mode the app always notices that there is no network. 0.9.1 could keep retrying as if
  there were one, because it asked Android too early.

## The screen

`android/` is Tauri's Android project. There is no generated one: signing, application ID, version
code, services, data and tests stayed where they were, so an update keeps the session, the queue
and the downloads.

| Piece | Role |
| --- | --- |
| `tools/android/build-rust.sh` | Builds `librequiem_app.so` (Tauri with the interface inside) and `librequiem_ffi.so` (Core for the service). Leaves beside them the Kotlin classes Tauri brings, which Gradle compiles with the app's |
| `web/MainActivity.kt` | The only screen. Serves the page its covers and fonts, tells it about the keyboard, the bars and Back |
| `web/DevicePlugin.kt` | Every order the page may give, one function for each. `plugins/tauri-plugin-device` has the same list and lets nothing else through |
| `web/{SignIn,Music,File}Commands.kt` | What each order does |
| `frontend/src/platform/android/` | The page's side of those orders |

### Rules of the screen

- **One page, one account.** The page asks who is signed in before its first line. An order is
  refused when the session is no longer that page's. Signing in or out, or changing account, loads
  the page again.
- **What the page keeps by itself** (last tab, search source) is of one account. Another account
  finds it empty.
- **The music does not depend on the screen.** Tauri would end the process when its last screen
  closes. The app refuses that, and gives a new page to the screen that opens later. The screen
  that closes also closes its page: Tauri lets go of it, but it would go on working unseen.
- **Android takes the page's memory.** The screen makes its page again and the music goes on.

## Upgrade rehearsal

Install a build with test data, then install the new one over it with the same application ID and
signing key and a higher version code. `tools/lab/lab.py` gives a Navidrome with a library made up
for this.

| Step | It must hold |
| --- | --- |
| Update with a queue half played | Same account, songs, order, songs added by hand and second. Pinned music still on the phone |
| Close the screen with music playing, by Back and from the recent apps | The music goes on. The screen that opens later controls the same session, and there is one page only |
| End the process with the phone locked, then press Play on the headset | The same song goes on from its second, with no screen. Next advances one entry |
| Take the page's memory | The music goes on and the page comes back by itself |
| Airplane mode with a queue of songs that are and are not on the phone | It plays those that are, and says that it skips the rest |
| Sign out, sign in with another account and come back | Nothing of the first account is left for the second: neither queue nor what the page keeps |
| Sign in with the browser | The phone comes back to the app, on the one screen it had |
| Pick a playlist cover, and cancel | The cover changes. Cancelling changes nothing |
| Signed out, end the process and open the app, ten times | It shows the sign-in page each time |
| Touch a link out of the app, such as a photo's author | The browser opens it. The app is still on its page |
| `CarLibraryTest` with `-e playlist "'NAME'"` | The car lists, plays and advances |

All of it was tried on 22 and 23 December 2026 with debug builds on an Android 15 emulator, over the last
build with Capacitor. In that emulator the first paint after a cold start came after 4.7 s, and after
5.8 s with Capacitor (medians of four starts).

On 23 December 2026 a debug build signed with the release key was tried on a real phone, against the
1.0 image and with songs from YouTube. By the account of the person who tried it, the music goes on
with the phone locked, passes to the next song, obeys the lock screen and survives closing the app
from the recent apps. The server saw no error, and got the listen once half the song had been heard,
without the pause in the middle. Not tried on a phone: updating over 0.9.1, the release build, which
only accepts HTTPS, and a real car.
