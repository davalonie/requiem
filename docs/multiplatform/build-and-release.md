# Build and release plan

[Plan index](README.md) · [#71](https://github.com/davalonie/requiem/issues/71) · Readiness [#72](https://github.com/davalonie/requiem/issues/72)

See [current CI](../development.md#continuous-integration) for workflows available today.
The matrix below describes the planned outputs. Build, installation, signing and publication
are separate steps.

| Target | Build host | Evidence to collect |
| --- | --- | --- |
| API and web | Linux | Server image with matching Vite assets and WASM, lab smoke test |
| Core | Linux plus native client builds | Native tests, WASM build and identical fixture results |
| Android | Linux | Debug APK, JVM and device tests, separately signed upgrade rehearsal |
| iOS | macOS | Simulator result and unsigned device IPA, then a separate signed install on an iPhone |
| Linux | Linux | Clean installation, libmpv loading and media keys |
| Windows | Windows | Installer, dependency loading and tray controls |
| macOS | macOS | App and DMG checks, signing and distribution status |

## Pull request checks

Keep the single required `validate` result. Update path filters alongside each move.
A change to the Core or shared fixtures needs native and web checks. Svelte affects web
and every packaged client. Changes to a plugin need the relevant platform builds. Check
that an intentionally failing required job prevents merging and that documentation-only
changes still complete validation. Keep costly device and release builds explicit.

## Distribution

Collect revision, tool versions, target architecture, checksums and test results for each
candidate. Keep signing credentials outside pull request builds and logs. Verify packages
on clean targets and distinguish unsigned, signed, installed and published artifacts.
For iOS, see [device checks](ios.md) and [Tauri's unsigned IPA support](https://github.com/tauri-apps/tauri/pull/15061).
Record the release decision in [#72](https://github.com/davalonie/requiem/issues/72) before publishing. No workflow changes are part of this plan.
