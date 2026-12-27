# The installed app

[Plan index](README.md) · Base [#64](https://github.com/davalonie/requiem/issues/64)

One Tauri 2 app for Android, iOS, Linux, Windows and macOS. It carries the Svelte interface
inside, so it opens without a server. On Android it is the app people use, and its project is
`android/` ([how](android.md#the-screen)). On the others it is a base: it shows the server picker
and a playback session with a simulated player. It keeps no account and plays no sound there yet.

## Pieces

| Path | What it is |
| --- | --- |
| `src-tauri/` | The app: configuration, permissions, icons and its own Cargo workspace, apart from the server's |
| `plugins/tauri-plugin-playback/` | The playback session: [Requiem Core](core.md) and the player behind it. Not on Android |
| `plugins/tauri-plugin-device/` | The orders of the Android app, answered by Kotlin |
| `frontend/src/platform/{tauri,android}/` | What the interface asks the app |
| `src-tauri/gen/` | The iOS project Tauri generates. Not committed |

`src-tauri/gen/` is made again in every build. Anything written by hand goes in a plugin, whose
Swift package is merged into the generated project. A change made inside `gen/` is lost. Android
has no generated project: `npx tauri android` is not used.

## The session

- It belongs to the app, not to a window. A window that opens again finds the same session, with
  its queue, song and second.
- `plugin:playback|snapshot` answers `{snapshot, simulated}`. `simulated` is true while the
  platform has no engine.
- `plugin:playback|command` takes a command of the [contract](platform-contract.md) and answers
  its acknowledgement.
- `playback://changed` carries the new revision after each change.

Each platform puts its own player behind these names: libmpv on computers
([#66](https://github.com/davalonie/requiem/issues/66)) and AVPlayer on iOS
([#55](https://github.com/davalonie/requiem/issues/55)). Android keeps the session in its playback
service, beside the car and the notification ([#67](https://github.com/davalonie/requiem/issues/67)).

## Permissions

The interface may read the session, send it commands and hear its events. Nothing else: no files,
windows, shell or network. `src-tauri/capabilities/` has one file for computers, one for iOS and one for Android.
Add a permission there only for the platform that needs it. The content policy admits only what is
inside the app.

The window never shows another page. On Android, a link out of the app that the person touches opens
in their browser. On computers such a link does nothing yet: opening it is part of
[#66](https://github.com/davalonie/requiem/issues/66).

## Commands

```bash
npm ci --prefix frontend && npm ci --prefix src-tauri
cd src-tauri
npx tauri dev                           # computer
npx tauri ios init && npx tauri ios dev # needs macOS and Xcode
```

- **Linux** needs `libwebkit2gtk-4.1-dev`, `libxdo-dev`, `librsvg2-dev` and `libmpv-dev`. Without them,
  `tools/app/linux.sh` formats, checks and tests in a container, and
  `tools/app/shot.sh runtime/app-linux/login.png` opens the app on a virtual screen and takes a
  picture. `tools/app/package.sh` builds the AppImage and the DEB.
- **Android** is built with Gradle: see [android.md](../android.md#building).
- One heavy build at a time on a small computer. `CARGO_BUILD_JOBS=1` keeps the Android build
  under 3 GB.

## What was checked

| Platform | Evidence |
| --- | --- |
| Linux | Lints and tests in the container. The package signs in, plays and restarts on a clean Debian 13 ([what was tried](desktop.md#the-linux-app)) |
| Android | Debug build on an API 35 emulator (x86_64), JDK 25. Same screen. When Android made the screen again the page loaded anew and the session kept its identity |
| iOS, Windows, macOS | Not tried here. The workflow `app-ios.yml` builds the iOS simulator app on macOS |
