# iOS plan

[Plan index](README.md) · [#55](https://github.com/davalonie/requiem/issues/55) · Lead: aleamoalo

The [prototype](../../ios/) from [PR 56](https://github.com/davalonie/requiem/pull/56)
uses SwiftUI and WKWebView to open a server URL. Keep it as a reference while moving to
Tauri 2, packaged Svelte and a Swift adapter in `plugins/tauri-plugin-playback/ios/`.

## First prove the device path

1. Record the current server picker, navigation and error behavior. The existing Linux check
   parses Swift. The manual macOS workflow builds for the simulator. Neither proves playback
   on an iPhone.
2. Test a minimal Tauri app on a macOS runner. Use a CLI supporting
   `tauri ios build --no-sign` to produce an unsigned IPA. Separate personal signing and
   installation from CI. Record the device, iOS version, installation route and renewal test.
3. Check authenticated range requests and seek behavior in AVPlayer. Test supported cookie
   handling, session expiry, original and light audio, and the data-saving format separately.
4. Lock the screen, change tracks, interrupt audio and reconnect headphones. Document
   failures before coupling the player to the shared queue.

The experimental xtool path from Linux is independent. Check the [Tauri CLI host requirements](https://v2.tauri.app/reference/cli/#ios),
[xtool limitations](https://github.com/xtool-org/xtool/releases/tag/2.0.0-beta.1) and
[Apple SDK terms](https://www.apple.com/legal/sla/docs/xcode.pdf) before evaluating it.
Record the actual outcome of any AltKeeper renewal test separately from installation.

## Integrate in stages

After [#61](https://github.com/davalonie/requiem/issues/61) and [#64](https://github.com/davalonie/requiem/issues/64), test the Swift plugin with a simulated queue. Use AVAudioSession,
background audio, MPRemoteCommandCenter and MPNowPlayingInfoCenter. Let background
URLSession transfers resume through system callbacks. Persist enough state to recover
after suspension without requiring Svelte to be active.

Connect the real queue after [#63](https://github.com/davalonie/requiem/issues/63) and the remaining policies after [#69](https://github.com/davalonie/requiem/issues/69) and [#70](https://github.com/davalonie/requiem/issues/70). Verify
cold launch without network, a completed download, account switching and recovery after
interruption. Keep CarPlay separate pending [Apple approval](https://developer.apple.com/documentation/carplay/preparing-your-ios-app-for-carplay-development).
