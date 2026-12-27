# Desktop plan

[Plan index](README.md) · [#66](https://github.com/davalonie/requiem/issues/66) · Lead: serbarrherr

Use Tauri 2 and bundled Svelte on Linux, Windows and macOS. Put the Rust adapter in
`plugins/tauri-plugin-playback/src/desktop/`. Keep the queue in [Requiem Core](core.md).

## Start independently

Begin on Linux. Play a local file and a real authenticated stream with libmpv. Seek past
the buffer, pause, disconnect and retry. Record the original, light and data-saving variants
tested. Check how each target will obtain libmpv, codecs and library dependencies. Document
licences and test loading on a clean machine before choosing a distribution format.

## libmpv on Linux

`plugins/tauri-plugin-playback/src/desktop/` plays one song and prepares the next. The app does not
use it yet: its session still has the simulated player. Tried on 27-12-2026 with libmpv 0.40 of Debian 13,
without a sound device:

```sh
tools/app/linux.sh cargo test --locked -p tauri-plugin-playback
tools/app/linux.sh cargo build --locked -p tauri-plugin-playback --example listen
python tools/lab/desktop_audio_lab.py SERVER runtime/app-linux/target/debug/examples/listen
```

| Tried | Result |
| --- | --- |
| Local file: start at a second, pause, seek, end | Works |
| Original, light and data-saving copies with `X-Session-Id` | All play and seek to 2:30 past what was read, in about 0.5 s (light and original) and 0.01 s (saving) |
| Next song prepared | Follows by itself. libmpv names the entry in each start and end, so a late event is recognised |
| Server gone for 4 s during a seek | It goes on by itself, about 10 s after the seek |
| Certificate nobody vouches for | Refused before sending the request. libmpv accepts any unless `tls-verify` is set |
| System in Spanish | Works. GTK adopts the decimal comma and libmpv refuses it: the player sets `LC_NUMERIC` to `C` |

What the adapter must take care of:

- **A cut connection ends like a song.** libmpv asks again for several seconds and then reports a normal
  end. Compare the position with the duration before telling Core `ended`.
- **Every failure to open looks the same.** 401, 404 and no network are one error. Core needs to tell them
  apart, so the app must ask the server after a failure, or read the song itself.
- **Tell the server the speed.** Without `X-Requiem-Ritmo` it sends 768 kbit/s, less than a FLAC needs: a
  957 kbit/s one stopped to wait. With it, there were no waits after the seek. At the very start a FLAC with
  a large cover can still wait for about a second.

`libmpv2-sys` (LGPL-2.1) links the library of the system. Debian builds it with GPL-2+ parts, compatible with
Requiem's GPL-3.0. A DEB can depend on `libmpv2`, which brings FFmpeg and the codecs. An AppImage has to carry
over 200 libraries. Still to try: a real sound device, installing on a clean machine, Windows and macOS.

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
