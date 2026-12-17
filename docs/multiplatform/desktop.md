# Desktop plan

[Plan index](README.md) · [#66](https://github.com/davalonie/requiem/issues/66) · Lead: serbarrherr

Use Tauri 2 and bundled Svelte on Linux, Windows and macOS. Put the Rust adapter in
`plugins/tauri-plugin-playback/src/desktop/`. Keep the queue in [Requiem Core](core.md).

## Start independently

Begin on Linux. Play a local file and a real authenticated stream with libmpv. Seek past
the buffer, pause, disconnect and retry. Record the original, light and data-saving variants
tested. Check how each target will obtain libmpv, codecs and library dependencies. Document
licences and test loading on a clean machine before choosing a distribution format.

## With the contract and Tauri base

After [#61](https://github.com/davalonie/requiem/issues/61) and [#64](https://github.com/davalonie/requiem/issues/64), use the [simulated player scenario](platform-contract.md). Bind events
and errors to Svelte. Closing the window should allow playback to continue. Quitting should
stop the session and release resources. Send tray, media key and shortcut actions through
the same command path as the UI.

| Target | Integration to verify | Candidate packages |
| --- | --- | --- |
| Linux | MPRIS, tray and shortcut handling | AppImage, DEB |
| Windows | System media controls and tray | MSI or NSIS |
| macOS | Now Playing, remote commands and menu bar | DMG |

## With the Core

Connect [#63](https://github.com/davalonie/requiem/issues/63), [#69](https://github.com/davalonie/requiem/issues/69) and [#70](https://github.com/davalonie/requiem/issues/70) as they land. Queue two tracks, minimize the app, press Next,
reopen and compare the entry ID and position. Restart offline and play a completed download.
Report build, installation and playback separately for each platform in [#66](https://github.com/davalonie/requiem/issues/66).
