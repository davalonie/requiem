#!/usr/bin/env bash
# Brings the libmpv that the Windows and macOS apps carry inside, always the same one, to src-tauri/libmpv:
#   tools/app/libmpv.sh windows | macos
#   export REQUIEM_LIBMPV=$PWD/src-tauri/libmpv      for cargo and npx tauri build
# Linux has its own (libmpv-dev). On Windows it runs in the Bash of Git.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd -P)
out="$root/src-tauri/libmpv"
case ${1:-} in
  windows)
    url=https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip
    sum=8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce ;;
  macos)
    url=https://github.com/media-kit/libmpv-darwin-build/releases/download/v0.7.5/libmpv-libs_v0.7.5_macos-universal-audio-default.tar.gz
    sum=0fa7c3654f91835e1486827f8652c34c6771b869d7910551845967e74689a7e6 ;;
  *) echo "Usage: tools/app/libmpv.sh windows | macos" >&2; exit 64 ;;
esac
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
curl -fsSL --retry 3 -o "$work/libmpv" "$url"
if command -v sha256sum >/dev/null; then got=$(sha256sum <"$work/libmpv"); else got=$(shasum -a 256 <"$work/libmpv"); fi
[[ ${got%% *} == "$sum" ]] || { echo "$url is not the file it was: ${got%% *}" >&2; exit 1; }
rm -rf "$out"; mkdir -p "$out"
if [[ $1 == macos ]]; then
  tar -xzf "$work/libmpv" -C "$out" --strip-components 1
else
  # The Bash of Git has no unzip, and the tar of Windows reads them.
  if command -v unzip >/dev/null; then unzip="unzip -q"; else unzip="$(cygpath "$SYSTEMROOT")/System32/tar.exe -xf"; fi
  ( cd "$work" && $unzip libmpv libmpv-2.dll && mv libmpv-2.dll "$out/" )
  # What links with it asks for mpv.lib, which only has the names that Requiem uses (plugins/…/desktop/ffi.rs).
  { echo "LIBRARY libmpv-2.dll"; echo EXPORTS
    printf '  mpv_%s\n' command command_node create error_string free_node_contents get_property initialize \
      observe_property set_option_string set_property terminate_destroy wait_event; } >"$out/mpv.def"
  host=$(rustc -vV | sed -n 's/^host: //p')
  ( cd "$out" && "$(rustc --print sysroot)/lib/rustlib/$host/bin/rust-lld" -flavor link -lib -def:mpv.def -machine:x64 -out:mpv.lib )
fi
ls -l "$out"
