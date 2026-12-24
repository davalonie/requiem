# 0.X and 1.0 compared

[Plan index](README.md) · [#92](https://github.com/davalonie/requiem/issues/92)

What an installation costs before and after the update, and how both were compared. Figures of
22-12-2026, version 0.9.1 against this branch.

## Behaviour

| What | How it is compared | Result |
| --- | --- | --- |
| Routes | [Inventory](../../tests/reference/ROUTES.md) of the 102 operations of 0.X | 91 kept or changed, all served by Rust. 11 retired with Aurral |
| Answers, permissions, saved data, ranges | Frozen answers of 0.X replayed against 1.0, with several people and two libraries ([how](../../tests/reference/README.md)) | Equal, except the 27 differences of `differences.json`, each with its reason |
| Converted data | 0.X on its own folder and 1.0 on the converted one, asked the same questions | Equal, with the same list of differences |
| Variants and length of songs | Tests of the server and `tools/lab/audio_cache_lab.py` | The saving copy keeps length and seeking. The low quality is retired |
| Playback decisions | The 13 shared examples (`tests/contracts/playback`), with the same events and seeds, in Rust, WebAssembly and JNI | Same answers in the three |

## Cost of the server

`tools/lab/compare_images.py` installs the published 0.9.1 image from its own Compose file, with
12 songs of four minutes and two people: one with 20,000 listens and one with none. It measures
it, updates it to 1.0 and measures again. Each figure is the median of three whole runs on a
laptop with 8 threads and 6.6 GiB, with nothing else running.

Memory is what the programs ask for (`anon`), unless another kind is named. The system's copy of
files is apart, because the system takes it back when it needs room.

| At rest | 0.9.1 | 1.0 |
| --- | --- | --- |
| Memory of Requiem | 108 MiB | 5.4 MiB |
| Memory of the processes, shared parts included (PSS) | 137 MiB in 3 | 17 MiB in 2 |
| Memory of the system for them (`kernel`) | 3.9 MiB | 1.0 MiB |
| CPU each minute | 3.0 s | 0.02 s |
| Memory of the other containers | Aurral 65 MiB, Navidrome 25 MiB | Navidrome 14 MiB |

| Start and stop | 0.9.1 | 1.0 |
| --- | --- | --- |
| Ready after a cold start | 3.2 s | 1.7 s |
| First song after a cold start | 58 ms | 26 ms |
| Stop with a song playing | 10.6 s | 1.1 s |
| First start of 1.0, with the conversion of the data | — | 31 s |

Songs that start at the same time, each a different one. The first audio is the median of the
batch and, in brackets, the slowest:

| Songs at once | Library, 0.9.1 | Library, 1.0 | From outside, 0.9.1 | From outside, 1.0 |
| --- | --- | --- | --- | --- |
| 1 | 22 ms | 13 ms | 65 ms | 9 ms |
| 3 | 55 ms (56) | 21 ms (21) | 126 ms (146) | 12 ms (15) |
| 5 | 123 ms (157) | 36 ms (42) | 127 ms (231) | 5 ms (21) |
| 10 | 465 ms (516) | 307 ms (359) | 170 ms (379) | 39 ms (90) |
| Memory with 10 | 152 MiB | 14 MiB | 157 MiB | 24 MiB |
| CPU for the 10 | 1.0 s | 0.2 s | 0.4 s | 0.2 s |

- **Seeking.** 38 ms before and 18 ms now in the library, 19 ms and 2 ms in songs from outside.
- **Pauses.** Library songs are sent at a steady pace: the longest wait between two pieces is
  0.2–0.3 s in both, which the player's buffer covers. Songs from outside waited 58 ms at most.

| Requests | 0.9.1 | 1.0 |
| --- | --- | --- |
| Listens of the week, 20,000 kept | 55 ms | 2 ms |
| Listens of all time, 20,000 kept | 243 ms | 35 ms |
| The same for somebody new | 3.8 ms | 1.3 ms |
| Lists of Inicio | 5.6 ms | 1.5 ms |
| Search in the library | 17 ms | 8 ms |
| Sign in | 97 ms | 8 ms |
| Import 12 songs that are in the library | 222 ms | 121 ms |
| Memory while it answers them | 146 MiB | 17 MiB |

The import, the saving copy and its memory have two runs, not three: the tool measured them in
another way in the first.

With one search and one song of the real YouTube, which start the helper:

| YouTube | 0.9.1 | 1.0 |
| --- | --- | --- |
| Search | 0.8 s (0.8–0.9) | 1.2 s (0.4–1.3) |
| First audio | 2.5 s (2.4–4.2) | 2.4 s (1.9–2.5) |
| Memory while it works | 192 MiB | 87 MiB |
| Memory a minute after | 178 MiB | 29 MiB |

YouTube's times change more from one run to the next than from one version to the other. They do
not show that either is faster. The helper closes after a minute without work.

## Requiem Core in its three forms

`tools/lab/core_speed/run.sh` repeats the 13 shared examples, 224 steps, on one computer:

| Called from | Time of each step (median) | 95 % |
| --- | --- | --- |
| Rust | 3.3 µs | 3.6 µs |
| Java, through JNI, as the Android service | 5.1 µs | 6.0 µs |
| WebAssembly in Node, as the browser | 6.1 µs | 8.8 µs |

A step is a press or a report of the player, a few each second. No form is a reason to change a
design. A phone is slower than this computer, and was not measured.

## Budgets

A change that goes over one of these needs a reason. They leave room for a slower computer than
the one measured, and none asks the player to wait more than in 0.9.1.

| What | Budget | Measured |
| --- | --- | --- |
| Memory at rest | 16 MiB | 5.4 MiB |
| Memory with 10 songs at once | 48 MiB | 24 MiB |
| Memory with YouTube and the helper | 128 MiB | 87 MiB |
| Memory a minute after | 48 MiB | 29 MiB |
| CPU each minute at rest | 0.1 s | 0.02 s |
| Ready after a cold start | 3 s | 1.7 s |
| First audio of a library song | 50 ms | 13 ms |
| Slowest first audio of 10 at once | 500 ms | 359 ms |
| Any request of the table above | 100 ms | 35 ms |
| Stop with a song playing | 3 s | 1.1 s |

## What is slower or not known

- **The saving copy takes longer to make the first time**: 1.9 and 2.6 s against 1.5 s, for a song
  of four minutes. Once kept it starts in 4 ms, against 21 ms.
- **Ten library songs at once** start much later than five in both versions. In 1.0 the median went
  from 68 to 308 ms between runs.
- **Memory after use** goes from 5.4 to 29 MiB. The runs last nine minutes, so they do not say
  whether it grows over days.
- **Small library.** 13 songs on the same computer as the server. A large library and a real
  network were not measured.

## Devices

| Platform | Tried | Not tried |
| --- | --- | --- |
| Server | Linux x86-64 | arm64 |
| Browser | Chromium and WebKit through Playwright ([detail](web.md)) | Firefox, Safari on a real iPhone or Mac |
| Android | A real phone; emulator with Android 15, x86-64 ([detail](android.md)) | A real car, Bluetooth headphones |
| Linux app | The base opens in a container ([detail](app.md)) | Playback ([#66](https://github.com/davalonie/requiem/issues/66)) |
| iOS, Windows, macOS | Nothing here | Everything ([#55](https://github.com/davalonie/requiem/issues/55), [#66](https://github.com/davalonie/requiem/issues/66)) |
