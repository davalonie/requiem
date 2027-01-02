# iOS plan

[Plan index](README.md) · [#55](https://github.com/davalonie/requiem/issues/55) · For people: [Requiem on an iPhone](../iphone.md)

A Tauri 2 app with the phone interface of Android, Requiem Core and a player in Swift over AVPlayer. Nobody of the
project has an iPhone. Say always which of the three was used: the window of Linux, Apple's simulator or an iPhone.

The [prototype](../../ios/) from [PR 56](https://github.com/davalonie/requiem/pull/56), SwiftUI and WKWebView over a server
URL, stays until this app is accepted on an iPhone. It plays from the page, so it stops when iOS puts the page to sleep.

## The pieces

| Path | What it does |
| --- | --- |
| `frontend/src/platform/ios/device.js` | Answers the phone interface with the names of Android's orders, so the screens are the same files |
| `src-tauri/src/phone/player.rs` | The session: Core, the recovery from failures, the listens, sleep timer, and what is kept to come back to. In one thread, out of the page, which iOS puts to sleep |
| `plugins/tauri-plugin-playback/src/live.rs` | Core and its effects, without a phone |
| `plugins/tauri-plugin-playback/ios/Sources/Player.swift` | One `AVQueuePlayer` with the song that plays and the prepared one, the lock screen, calls, headphones and the kind of network. It decides nothing |
| `plugins/tauri-plugin-playback/ios/Sources/Fetcher.swift` | Downloads in a background `URLSession`, only over Wi-Fi. They go on with the app closed |
| `src-tauri/src/home/` | Shared with computers: the account, the answers kept for when there is no server, and what is downloaded |

`Messages.swift` has the two documents that cross between Rust and Swift, `Told` and `Heard`. Each carries the load it
belongs to, so what arrives late about one song never moves another.

- **The session** of the person is in the Keychain. The page never sees it. The player sends it in a header, also in its
  range requests.
- **A cut connection** ends an item of AVPlayer like the end of a song, and lets the next one in. The player compares the
  second with the length, says that it failed, and Core asks for the same song at the same second.
- **The container of an app moves** in each update, so what is kept is the way from it.
- **No paid capability** is used. `UIBackgroundModes: audio` needs none. CarPlay does, and
  [Apple's approval](https://developer.apple.com/documentation/carplay/preparing-your-ios-app-for-carplay-development).

## Without a Mac

The same app opens in a window of Linux, with libmpv in the place of AVPlayer. It is for working, not for using:

```sh
npm run --prefix frontend build -- --mode ios --outDir dist-ios
tools/app/linux.sh npx tauri build --debug --no-bundle --features phone-lab \
  --config '{"identifier":"io.github.davalonie.requiem.phone","build":{"beforeBuildCommand":"","frontendDist":"../frontend/dist-ios"}}'
python tools/lab/phone_app_lab.py target/debug/requiem-server runtime/app-linux/target/debug/requiem-app
```

`REQUIEM_LAB_PORT` opens a local port that says what an iPhone would, in lines such as `{"type":"pressed","button":"next"}`,
`{"type":"interrupted","reason":"focus"}` or `{"type":"network","online":true,"metered":true}`.

## On a Mac

With Xcode, `tools/app/ios.sh simulator` makes the app for the simulator and `tools/app/ios.sh ipa` the IPA without a
signature. The workflow [iOS app validation](../../.github/workflows/app-ios.yml) does both, runs the tests of the player
(`plugins/tauri-plugin-playback/ios/Tests/`) and then `tools/lab/iphone_lab.py`: a program presses the screen of the
simulator, against the real server and a real Navidrome in the same Mac. Its pictures are a download of the run.

