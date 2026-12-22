# The installed app

[Plan index](README.md) · Base [#64](https://github.com/davalonie/requiem/issues/64)

One Tauri 2 app for Android, iOS, Linux, Windows and macOS. It carries the Svelte interface
inside, so it opens without a server. It is a base: it shows the server picker and a playback
session with a simulated player. It keeps no account and plays no sound yet. The Android app
people use is still the one in `android/`.

## Pieces

| Path | What it is |
| --- | --- |
| `src-tauri/` | The app: configuration, permissions, icons and its own Cargo workspace, apart from the server's |
| `plugins/tauri-plugin-playback/` | The playback session: [Requiem Core](core.md) and the player behind it |
| `frontend/src/platform/tauri/` | What the interface asks the app |
| `src-tauri/gen/` | Projects Tauri generates for each system. Not committed |

`src-tauri/gen/` is made again in every build. Anything written by hand goes in a plugin, whose
Android library or Swift package is merged into the generated project. A change made inside
`gen/` is lost.

## The session

- It belongs to the app, not to a window. A window that opens again finds the same session, with
  its queue, song and second.
- `plugin:playback|snapshot` answers `{snapshot, simulated}`. `simulated` is true while the
  platform has no engine.
- `plugin:playback|command` takes a command of the [contract](platform-contract.md) and answers
  its acknowledgement.
- `playback://changed` carries the new revision after each change.

Each platform puts its own player behind these names: Media3 in the Android service
([#67](https://github.com/davalonie/requiem/issues/67)), libmpv on computers
([#66](https://github.com/davalonie/requiem/issues/66)) and AVPlayer on iOS
([#55](https://github.com/davalonie/requiem/issues/55)).

## Permissions

The interface may read the session, send it commands and hear its events. Nothing else: no files,
windows, shell or network. `src-tauri/capabilities/` has one file for computers and one for phones.
Add a permission there only for the platform that needs it. The content policy admits only what is
inside the app.

## Commands

```bash
npm ci --prefix frontend && npm ci --prefix src-tauri
cd src-tauri
npx tauri dev                                        # computer
npx tauri android init --ci && npx tauri android dev # phone or emulator
npx tauri ios init && npx tauri ios dev              # needs macOS and Xcode
```

- **Linux** needs `libwebkit2gtk-4.1-dev`, `libxdo-dev` and `librsvg2-dev`. Without them,
  `tools/app/linux.sh` formats, checks and tests in a container, and
  `tools/app/shot.sh runtime/app-linux/login.png` opens the app on a virtual screen and takes a
  picture.
- **Android** needs `ANDROID_HOME`, `NDK_HOME` (r29) and a whole JDK 25. A Java
  runtime without the compiler is not enough. The debug build installs as
  `io.github.davalonie.requiem.tauri`, beside the app people use and without touching its data.
- One heavy build at a time on a small computer. `CARGO_BUILD_JOBS=1` keeps the Android build
  under 3 GB.

## What was checked

| Platform | Evidence |
| --- | --- |
| Linux | Lints and tests in the container. The app opens without a server, shows the server picker and reads the test session |
| Android | Debug build on an API 35 emulator (x86_64), JDK 25. Same screen. When Android made the screen again the page loaded anew and the session kept its identity |
| iOS, Windows, macOS | Not tried here. The workflow `app-build.yml` builds the iOS simulator app on macOS |
