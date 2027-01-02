#!/bin/bash
# The iPhone app, on a Mac with Xcode: `simulator`, a debug app, or `ipa`, the one people install. The IPA has no
# signature: each person signs it with their own Apple account (docs/multiplatform/ios.md).
set -euo pipefail
cd "$(dirname "$0")/../.."
case ${1-} in
  simulator)
    if [[ $(uname -m) == arm64 ]]; then target=aarch64-sim rust=aarch64-apple-ios-sim; else target=x86_64 rust=x86_64-apple-ios; fi ;;
  ipa) target=aarch64 rust=aarch64-apple-ios ;;
  *) echo "usage: $0 simulator|ipa" >&2; exit 2 ;;
esac
rustup show active-toolchain || rustup toolchain install
rustup target add "$rust"
version=$(awk '/^name = "wasm-bindgen"$/{getline; gsub(/[^0-9.]/,""); print; exit}' Cargo.lock)
[[ $(wasm-bindgen --version 2>/dev/null) == "wasm-bindgen $version" ]] || cargo install wasm-bindgen-cli --version "$version" --locked
npm ci --prefix frontend --ignore-scripts --no-audit --no-fund
npm ci --prefix src-tauri --no-audit --no-fund
cd src-tauri
[[ -d gen/apple ]] || npx tauri ios init --ci --skip-targets-install
# Ours, in the place of Tauri's own. It fills its square: iOS cuts the corners.
npx tauri icon icons/ios.png --output gen/icons
cp gen/icons/ios/*.png gen/apple/Assets.xcassets/AppIcon.appiconset/
if [[ $1 == simulator ]]; then
  npx tauri ios build --debug --target "$target"
  exit
fi
npx tauri ios build --target "$target" --no-sign
find gen/apple/build -name "*.ipa" -exec ls -l {} +
