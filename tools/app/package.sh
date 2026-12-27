#!/usr/bin/env bash
# Builds the Linux app with everything it needs inside (AppImage), and a DEB, in the container of linux.sh:
#   tools/app/package.sh            release; tools/app/package.sh --debug is quicker
# They are left in runtime/app-linux/packages.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd -P)
"$root/tools/app/linux.sh" bash -euc '
  cd ..
  [[ -d frontend/node_modules/vite ]] || npm ci --prefix frontend --ignore-scripts --no-audit --no-fund
  [[ -d src-tauri/node_modules/@tauri-apps ]] || npm ci --prefix src-tauri --no-audit --no-fund
  # The browser module looks for its own target folder, next to the sources.
  env -u CARGO_TARGET_DIR npm run --prefix frontend build -- --mode desktop --outDir dist-desktop
  cd src-tauri
  profile=release; [[ " $* " == *" --debug "* ]] && profile=debug
  made=$CARGO_TARGET_DIR/$profile/bundle
  rm -rf "$made" # Only what this version makes.
  export APPIMAGE_EXTRACT_AND_RUN=1 NO_STRIP=true
  npx tauri build "$@" --config "{\"build\":{\"beforeBuildCommand\":\"\"}}" -- --locked
  out=../runtime/app-linux/packages; mkdir -p "$out"
  bash ../tools/app/whole-appimage.sh "$made"/appimage/*.AppDir "$out/$(basename "$made"/appimage/*.AppImage)"
  cp "$made"/deb/*.deb "$out/"
  ls -lh "$out"
' package "$@"
