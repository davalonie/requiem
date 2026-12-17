# Android migration plan

[Plan index](README.md) · [#67](https://github.com/davalonie/requiem/issues/67) · Lead: davalonie

The [current app](../android.md) uses Capacitor. The target uses Tauri 2 with Kotlin,
Media3, ExoPlayer and Android Auto. Keep the existing app available for comparison.

## Service boundary

Retain `PlaybackService` as a MediaLibraryService that can start without an activity.
A car, headset or lock-screen command must reach the same Core instance as the UI.
Compare UniFFI and JNI for direct calls from Kotlin in that lifecycle. Document the selected
binding and prove a cold service start before replacing the current queue logic.

| Current behavior | Migration check |
| --- | --- |
| Requiem, RequiemLogin and RequiemImport plugins | Map commands, session expiry, browser sign-in callback and file selection |
| MusicPlayer and LibrarySessionCallback | Route decisions through the Core, apply its order to Media3 and reconcile automatic transitions |
| StreamCache and OfflineManager | Preserve variant keys, account scope, LRU and the separate pinned download store |
| SavedQueue and Android Auto | Read old saved state, browse from the car and resume without opening the phone screen |

## Upgrade rehearsal

Use [#62](https://github.com/davalonie/requiem/issues/62) and [#64](https://github.com/davalonie/requiem/issues/64) for the service and [#63](https://github.com/davalonie/requiem/issues/63) for queue integration. Install a signed build with
test data, then update in place using the same application ID, signing identity and a higher
version code. Check login, pinned tracks and manual priorities before enabling the new path.

Turn off connectivity and start from Android Auto. Advance by Bluetooth, then open Svelte
and check that only one entry advanced. Repeat after process recreation. Compare [#69](https://github.com/davalonie/requiem/issues/69)
and [#70](https://github.com/davalonie/requiem/issues/70) against existing listening and cache tests before removing the old bridge.
