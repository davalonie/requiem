# Android

[Plan index](README.md) · [#67](https://github.com/davalonie/requiem/issues/67) · Lead: davalonie

The [current app](../android.md) keeps Media3, the cache, the downloads, Android Auto and its
Capacitor interface. Since #67 its playback service asks [Requiem Core](core.md) what to play. The
second step puts the same service under the [Tauri app](app.md).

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

- **Lost connection.** The same second is tried again after 2, 5 and 10 s. Then Core goes on with
  the next song that is on the phone, and the message says how many were passed over. In airplane
  mode there is one retry only.
- **Headphones or car gone.** Music pauses. A Play that arrives by itself when they come back is not
  obeyed. Choosing a song in the car is.
- **Another app speaks for a moment.** Music goes on afterwards. If that app keeps the sound, it
  stays paused.
- **Restart.** The session is kept per account in the app's private files. It comes back paused at
  the same second. The queue of earlier versions is carried over once. Signing out forgets it, and
  so does closing the player.
- **App closed by Android.** Play on the headphones goes on at the same second without opening a
  screen. With no queue kept, the key does nothing.

### Differences from 0.9.1

- Next and previous from the car, the headset and the phone follow one rule. Previous restarts the
  song after three seconds.
- Next on the last song waits for similar songs, as on the web.
- Suggestions arrive before the last song.
- Repeat one starts the song again with a short gap instead of joining its end and its start.
- A song that fails is skipped. After five failures in a row playback stops.
- Play on the headphones works after Android closes the app. 0.9.1 lost that key.
- In airplane mode the app always notices that there is no network. 0.9.1 could keep retrying as if
  there were one, because it asked Android too early.

## Second step: the Tauri app

| Current behavior | Migration check |
| --- | --- |
| Requiem, RequiemLogin and RequiemImport plugins | Map commands, session expiry, browser sign-in callback and file selection |
| StreamCache and OfflineManager | Preserve variant keys, account scope, LRU and the separate pinned download store |
| PlaybackSession and Android Auto | Read the saved session, browse from the car and resume without opening the phone screen |

## Upgrade rehearsal

Install a signed build with test data, then update in place using the same application ID, signing
identity and a higher version code. Check login, pinned tracks and manual priorities before
enabling the new path.

Turn off connectivity and start from Android Auto. Advance by Bluetooth, then open Svelte
and check that only one entry advanced. Repeat after process recreation. Compare [#69](https://github.com/davalonie/requiem/issues/69)
and [#70](https://github.com/davalonie/requiem/issues/70) against existing listening and cache tests before removing the old bridge.
