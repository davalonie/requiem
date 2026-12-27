#!/usr/bin/env bash
# Runs a command of the installed app's workspace inside the Linux container, as this user:
#   tools/app/linux.sh                                  formats, lints and tests
#   tools/app/linux.sh cargo build                      the debug binary, in runtime/app-linux/target
#   tools/app/linux.sh xvfb-run -a bash some-script.sh  something that needs a screen
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd -P)
image=requiem-app-linux
# Podman answering as Docker, without root: the files must go on being of this user.
export PODMAN_USERNS=${PODMAN_USERNS:-keep-id}
docker build --network host -q -t "$image" -f "$root/tools/app/Dockerfile.linux" "$root/tools/app" >/dev/null
work="$root/runtime/app-linux"
mkdir -p "$work/target" "$work/home" "${CARGO_HOME:-$HOME/.cargo}/registry"
[[ $# -gt 0 ]] || set -- bash -c 'cargo fmt --all --check && cargo clippy --workspace --all-targets --locked -- -D warnings && cargo test --workspace --locked'
# --init: as the first process of the container, xvfb-run would never hear that its screen is ready.
# /etc/passwd: D-Bus refuses a user without a name.
exec docker run --rm --init --network host --user "$(id -u):$(id -g)" \
  -v /etc/passwd:/etc/passwd:ro -v "$root:$root" -v "${CARGO_HOME:-$HOME/.cargo}/registry:/usr/local/cargo/registry" -w "$root/src-tauri" \
  -e HOME="$work/home" -e CARGO_TARGET_DIR="$work/target" -e CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" "$image" "$@"
