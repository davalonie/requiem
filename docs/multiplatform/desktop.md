# Desktop plan

[Plan index](README.md) · [#66](https://github.com/davalonie/requiem/issues/66) · Lead: serbarrherr

Use Tauri 2 and bundled Svelte on Linux, Windows and macOS. Put the Rust adapter in
`plugins/tauri-plugin-playback/src/desktop/`. Keep the queue in [Requiem Core](core.md).

## Start independently

Begin on Linux. Play a local file and a real authenticated stream with libmpv. Seek past
the buffer, pause, disconnect and retry. Record the original, light and data-saving variants
tested. Check how each target will obtain libmpv, codecs and library dependencies. Document
licences and test loading on a clean machine before choosing a distribution format.

## The Linux app

A first version to try, with the interface of the web. `src-tauri/src/desktop/` has the parts of the system:

- `server.rs` signs in and keeps the session in the keyring, or in a private file without one. The page is at
  `requiem://localhost`. What it asks of `/api/` goes to the server with the session, which the page never sees.
- `audio.rs` plays with libmpv. `frontend/src/platform/desktop/audio.js` gives it the shape of the `<audio>` that the
  web player already uses, so queue, history and retries are the same code.
- `media.rs` is MPRIS: media keys and the player of the desktop. `tray.rs` is the icon of the tray, without
  libraries of the system. GNOME shows it only with an extension.
- `downloads.rs` keeps the playlists, albums, artists, favourites or songs the person chooses, as they are stored on
  the server, in `~/.local/share/io.github.davalonie.requiem/downloads`. Nothing goes to the
  downloads folder of the person. Only the person removes them. They stay after
  signing out, for the same account. A kept playlist takes its new songs when it is opened. Songs that are not in the
  library, such as those of YouTube, are not kept.
- `answers.rs` keeps the last answers of the library, up to 64 MB, until the person signs out.

When the server does not answer, the app says so, shows those answers and asks again every 5 seconds. Core receives
the songs that are kept and plays only those. Listens wait in the page and are sent afterwards.

Closing the window hides it, whatever plays, and the tray icon or opening the app again shows it. «Salir» in the tray or
Ctrl+Q leave. In a desktop without a tray, such as GNOME without extensions, it only hides while something plays or
downloads, and otherwise the app closes: nobody would find it. Space pauses, Ctrl+arrows change song and Ctrl+F searches.

```sh
tools/app/package.sh   # AppImage and DEB in runtime/app-linux/packages
```

The AppImage has WebKitGTK, libmpv and the codecs inside. `whole-appimage.sh` adds the libraries that linuxdeploy expects
in every system, used only where they are missing. It needs the glibc of Debian 13 or newer. The DEB asks `apt` for them.

An AppImage installs nothing, so the system has neither an entry in its menu nor an icon for the window. Settings offers
it, «En el menú de aplicaciones»: `menu.rs` writes `~/.local/share/applications/Requiem.desktop` and the icon, and takes
them away when it is turned off. The entry opens the file where it is. If the file moves, or is replaced by a newer one
with another name, opening it once puts the entry right. An entry with that name that Requiem did not write is not touched.

`tools/lab/desktop_app_lab.py` uses the AppImage as a person would, on a Debian 13 without WebKitGTK or libmpv, with
FLAC of 1.4 Mbit/s. Tried on 27-12-2026 against 1.0 and the 0.9.1 image, without a sound device. On 02-01-2027 the
debug build also passed with Navidrome 0.66.0, a list with a song YouTube no longer has, and *Guardar en una playlist*
with the server off: what was ticked is sent once, after closing the app and opening it again. So did closing in silence,
the tray and the entry in the menu, with a tray made for the test that receives what a real one would. The icon in the
dock of a real GNOME on Wayland has only been seen with the DEB.

The design follows the web's on purpose. Missing: Core still runs in the page (WebAssembly) instead of the process, so
there is no gapless playback. Also signing in with Authentik and measuring the speed: the server is told 8000 kbit/s
always.

## libmpv on Linux

`plugins/tauri-plugin-playback/src/desktop/` plays one song and prepares the next. Tried on 27-12-2026 with libmpv 0.40 of Debian 13,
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
  libmpv itself asks once whatever the error is (404, 410, 502 and 503 tried). A song that is gone costs two requests
  and one question to YouTube: the server remembers the answer. The next song starts about a second later.
- **Tell the server the speed.** Without `X-Requiem-Ritmo` it sends 768 kbit/s, less than a FLAC needs: a
  957 kbit/s one stopped to wait. With it, there were no waits after the seek. At the very start a FLAC with
  a large cover can still wait for about a second.

`libmpv2-sys` (LGPL-2.1) links the library of the system. Debian builds it with GPL-2+ parts, compatible with
Requiem's GPL-3.0. A DEB can depend on `libmpv2`, which brings FFmpeg and the codecs. The AppImage carries
over 300 libraries. Still to try: a real sound device, Windows and macOS.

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
