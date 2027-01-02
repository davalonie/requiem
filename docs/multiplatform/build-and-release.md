# Build and release

[Plan index](README.md) · [#71](https://github.com/davalonie/requiem/issues/71) · Readiness [#72](https://github.com/davalonie/requiem/issues/72)

The workflows are listed in [development](../development.md#continuous-integration). Build,
installation, signing and publication are separate steps: no workflow signs with a distribution
key, pushes an image or creates a release, and none of them knows a secret.

| Target | Build host | Evidence | Today |
| --- | --- | --- | --- |
| API and web | Linux | Server image with matching Vite assets and WASM, clean installation, update from 0.9.1 and back | [Docker image](../../.github/workflows/docker-publish.yml), [candidate](../../.github/workflows/candidate.yml) |
| Core | Linux plus native client builds | Native tests, WASM build and identical fixture results | [Rust](../../.github/workflows/rust-ci.yml) and each client |
| Android | Linux | Debug APK, JVM and device tests, separately signed upgrade rehearsal | [Android](../../.github/workflows/android-build.yml). Device tests and signing by hand |
| iOS | macOS | Simulator result and unsigned device IPA, then a separate signed install on an iPhone | [iOS app](../../.github/workflows/app-ios.yml), both, and not required. The signed install is by hand ([guide](../iphone.md)) |
| Linux | Linux | Clean installation, libmpv loading and media keys | [App](../../.github/workflows/app-build.yml), a debug binary. `tools/app/package.sh` builds the AppImage and the DEB by hand ([#66](https://github.com/davalonie/requiem/issues/66)) |
| Windows | Windows | Installer, dependency loading and tray controls | [App](../../.github/workflows/app-build.yml): the installer, installed and used there. Not signed |
| macOS | macOS | App and DMG checks, signing and distribution status | [macOS app](../../.github/workflows/app-macos.yml), a DMG signed ad hoc, and not required. Not tried on a real Mac |

## Pull request checks

`validate` is the only required result. Two commands of `tools/ci/checks.py` decide it:

- **`select BASE HEAD`** says which checks a change needs. `CHECKS` lists what each one builds or
  reads: a change to the Core or the shared fixtures runs the server, web, Android and app checks;
  one to Svelte, the web and every packaged client; documentation, none. Add a path there when a
  check starts to read it.
- **`require`** fails unless `changes` succeeded, every selected check passed and every other one was
  skipped. A cancelled or missing check does not pass.

The iOS and macOS apps are built in the same cases as the others, but `validate` does not wait for them
(`INFORMATIVE`). GitHub does not always have a free Mac: after 15 minutes in the queue it cancels the
job, which says nothing about the change. Before merging, look at its result. If the job never
started, run it again; if it ran and failed, it is a real error.

`tools/ci/test_checks.py` runs first in every pull request. It tries representative paths, each way a
required check may fail, and that the workflow declares the same checks.

## Candidate

**Actions → Release candidate → Run workflow**, on the branch to try, with a pre-release version such
as `1.0.0-rc.4`. It builds and tests everything of that revision again, and leaves one download for 14
days, `requiem-candidate-<version>`:

| File | How to try it |
| --- | --- |
| `requiem-image-<version>-amd64.tar.gz` | `docker load -i` that file. It keeps the name the Compose files ask for |
| `compose.yaml`, `compose.minimo.yaml`, `compose.authentik.yaml` | In an empty folder, `docker compose up -d` after loading the image ([installation](../installation.md)). Never over the folders of an installation in use: try the update on a copy ([conversion](conversion.md)) |
| `requiem-backup.sh` | Next to the Compose files of an installation, `./requiem-backup.sh` ([copies](../installation.md#backing-up)) |
| `app-debug.apk` | `adb install app-debug.apk`. It carries a debug key, so it does not replace an installed Requiem: Android refuses it until that one is removed, with its downloads. Use a phone or an emulator without it |
| `requiem-app` | `chmod +x requiem-app && ./requiem-app` on Ubuntu 24.04 or later with `libwebkit2gtk-4.1-0`. A debug build, without an installer |
| `Requiem_<version>_x64-setup.exe` | On Windows ([guide](../computers.md#windows)) |
| `Requiem_<version>_universal.dmg`, `Requiem.ipa` | On a Mac ([guide](../computers.md#macos)) and an iPhone ([guide](../iphone.md)). Only here if GitHub had a free Mac in time; otherwise, from the run of their own workflow |
| `candidate.json` | The revision, the versions of the tools it fixes, and each file with its system, size, checksum and what it lacks to be distributed |
| `SHA256SUMS` | `sha256sum -c SHA256SUMS` in the folder says whether the download is complete |

GitHub serves downloads of a run only to a signed-in person. The same can be made on one machine:

```sh
V=1.0.0-rc.4; IMAGE=ghcr.io/davalonie/requiem:$V
python3 tools/release/assets.py $V --out candidate
docker build --build-arg REQUIEM_COMMIT=$(git rev-parse HEAD) --build-arg REQUIEM_VERSION=$V -f server/Dockerfile -t $IMAGE .
python3 tools/release/smoke.py $IMAGE
python3 tools/release/stack_smoke.py --image $IMAGE --compose candidate/compose.yaml
python3 tools/release/stack_smoke.py --image $IMAGE --compose candidate/compose.yaml --update-from 0.9.1
python3 tools/release/stack_smoke.py --image $IMAGE --compose candidate/compose.yaml --backup --script candidate/requiem-backup.sh
docker save $IMAGE | gzip > candidate/requiem-image-$V-amd64.tar.gz
python3 tools/ci/candidate.py candidate $V $(git rev-parse HEAD)
```

## Distribution

Signing and publishing are done by hand, from the revision of an accepted candidate
([release tools](../tools.md#release)). Keep signing credentials outside builds and logs. Verify
packages on clean targets and distinguish unsigned, signed, installed and published artifacts.
For iOS, see [device checks](ios.md) and [Tauri's unsigned IPA support](https://github.com/tauri-apps/tauri/pull/15061).
Record the release decision in [#72](https://github.com/davalonie/requiem/issues/72) before publishing.
