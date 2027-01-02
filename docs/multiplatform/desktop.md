# Desktop plan

[Plan index](README.md) · [#66](https://github.com/davalonie/requiem/issues/66) · For people: [Requiem on a computer](../computers.md)

One Tauri 2 app for Linux, Windows and macOS, with the interface of the web and libmpv. The adapter is in
`plugins/tauri-plugin-playback/src/desktop/`.

## The app

`src-tauri/src/home/` has what the iPhone shares, and `src-tauri/src/desktop/` the parts of a computer:

- `home/server.rs` signs in and keeps the session in the keyring, or in a private file without one. The page is at
  `requiem://localhost`, which on Windows is `http://requiem.localhost`. What it asks of `/api/` goes to the server with the session, which the page never sees.
- `audio.rs` plays with libmpv. `frontend/src/platform/desktop/audio.js` gives it the shape of the `<audio>` that the
  web player already uses, so queue, history and retries are the same code.
- `media.rs` is the media keys and the player of the system: MPRIS, the media controls of Windows or Now Playing. `tray/` is
  the icon of the tray or the menu bar. On Linux it needs no libraries of the system, and GNOME shows it only with an
  extension.
- `home/downloads.rs` keeps the playlists, albums, artists, favourites or songs the person chooses, as they are stored on
  the server, in the `downloads` folder of the app's data: `~/.local/share/io.github.davalonie.requiem` on Linux,
  `%APPDATA%\io.github.davalonie.requiem` on Windows. Nothing goes to the
  downloads folder of the person. Only the person removes them. They stay after
  signing out, for the same account. A kept playlist takes its new songs when it is opened. Songs that are not in the
  library, such as those of YouTube, are not kept.
- `home/answers.rs` keeps the last answers of the library, up to 64 MB, until the person signs out.

When the server does not answer, the app says so, shows those answers and asks again every 5 seconds. Core receives
the songs that are kept and plays only those. Listens wait in the page and are sent afterwards.

Closing the window hides it, whatever plays, and the tray icon or opening the app again shows it. «Salir» in the tray or
Ctrl+Q leave. In a desktop without a tray, such as GNOME without extensions, it only hides while something plays or
downloads, and otherwise the app closes: nobody would find it. Space pauses, Ctrl+arrows change song and Ctrl+F searches.

### Linux packages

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

### Windows and macOS

`tools/app/libmpv.sh windows|macos` brings a fixed libmpv, checked by its SHA-256, and the package carries it inside with its
licence (`src-tauri/licenses/`). Both are LGPL builds, linked as libraries.

| | Windows | macOS |
| --- | --- | --- |
| libmpv | The official 0.42.0 of mpv, LGPL | 0.36, for audio only, built by media-kit for both processors |
| Who vouches for a server | The certificates of Windows | The keychain: this libmpv reads none, so `authorities.rs` gives it the list |
| Package | NSIS, for one person, without an administrator | DMG, universal, signed ad hoc |
| Built and tested by | `app-build.yml`, on GitHub | `app-macos.yml`, on GitHub. `validate` does not wait for it |

On GitHub, `tools/lab/installed_app_lab.py` installs the Windows package as a person would and uses it, against the real
server and Navidrome inside WSL: the media controls of Windows pause, pass songs and move them, closing leaves it in the
tray, and the session is in the Credential Manager. Then it downloads a playlist, plays it with the server off, signs out
and uninstalls. There is no sound device there.

**macOS has not been tried on a real Mac**, by anybody. With an ad hoc signature each version is another app for the keychain
and for the permission of the local network, so an update may ask for both again.

The webview of macOS and iOS shows neither `confirm()` nor `alert()`. The page asks with its own dialog in every client
(`frontend/src/lib/ask.js`).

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
over 300 libraries. Still to try: a real sound device.
