#!/usr/bin/env bash
# Opens the installed app on a virtual screen, without a server, and takes a picture:
#   tools/app/shot.sh runtime/app-linux/login.png [seconds]
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd -P)
picture=$(realpath -m "$1") seconds=${2:-12}
[[ $picture == "$root"/* ]] || { echo 'The picture must be inside the repository, such as runtime/app-linux/.' >&2; exit 1; }
mkdir -p "$(dirname "$picture")"
"$root/tools/app/linux.sh" bash -euc 'cd ..
  [[ -d frontend/node_modules/vite ]] || npm ci --prefix frontend --ignore-scripts --no-audit --no-fund
  env -u CARGO_TARGET_DIR npm run --prefix frontend build -- --mode desktop --outDir dist-desktop >/dev/null'
# `custom-protocol` is what the Tauri command line adds: the interface comes from the binary, not from a dev server.
"$root/tools/app/linux.sh" cargo build --locked --features tauri/custom-protocol
"$root/tools/app/linux.sh" xvfb-run -a -s '-screen 0 1100x760x24' dbus-run-session bash -c '
  "$CARGO_TARGET_DIR/debug/requiem-app" & app=$!
  sleep "$2"
  kill -0 $app || { echo "the app closed by itself" >&2; exit 1; }
  import -window root "$1"
  kill $app' shot "$picture" "$seconds"
echo "$picture"
