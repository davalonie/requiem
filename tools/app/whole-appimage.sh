#!/usr/bin/env bash
# package.sh calls it in the container: whole-appimage.sh APPDIR OUTPUT.
# linuxdeploy leaves out libraries that it expects in every system: sound, text and USB. Here they go in as a reserve,
# one folder each, and only those the system lacks are used: its own ones match its sound server and its fonts.
set -euo pipefail
appdir=$1 output=$2 reserve=$1/usr/lib/reserve
chmod -R u+w "$appdir" # What it copied keeps the permissions of the system.
rm -rf "$reserve"
for name in libasound.so.2 libjack.so.0 libdb-5.3.so libpipewire-0.3.so.0 libusb-1.0.so.0 libudev.so.1 libcap.so.2 \
    libfribidi.so.0 libharfbuzz.so.0 libgraphite2.so.3 libfreetype.so.6 libfontconfig.so.1 libexpat.so.1 \
    libgpg-error.so.0 libcom_err.so.2 libatomic.so.1 libGLESv2.so.2; do
    mkdir -p "$reserve/$name"
    cp -L "/usr/lib/x86_64-linux-gnu/$name" "$reserve/$name/"
done
cat > "$appdir/apprun-hooks/reserve.sh" <<'HOOK'
# The libraries this system lacks, from the package.
have=$(PATH="$PATH:/usr/sbin:/sbin" ldconfig -p 2>/dev/null || true)
for folder in "$this_dir"/usr/lib/reserve/*; do
    [[ $have == *"${folder##*/} "* ]] || LD_LIBRARY_PATH="${LD_LIBRARY_PATH:+$LD_LIBRARY_PATH:}$folder"
done
export LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-}"
HOOK
grep -q reserve.sh "$appdir/AppRun" || sed -i '/^exec /i source "$this_dir"/apprun-hooks/reserve.sh\n' "$appdir/AppRun"
rm -f "$output"
LDAI_OUTPUT="$output" ARCH=x86_64 "$HOME/.cache/tauri/linuxdeploy-plugin-appimage-x86_64/linuxdeploy-plugin-appimage.AppImage" --appdir "$appdir"
