#!/usr/bin/env bash
# Requiem Core for Android's playback service (#67): the JNI library of each kind of phone under OUT/jniLibs, and the
# computer's under OUT/host for the unit tests. From the same commit as the app, like the browser's module.
#
#   tools/android/build-core.sh OUT [arm64-v8a armeabi-v7a x86_64 host]
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd -P)
out=${1:?where to leave the libraries}
shift
mkdir -p "$out"
out=$(cd "$out" && pwd -P)
[[ $# -gt 0 ]] || set -- arm64-v8a armeabi-v7a x86_64 host
api=26 # minSdk of the app
cd "$root"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}

ndk() {
    local dir
    for dir in "${ANDROID_NDK_HOME:-}" "${NDK_HOME:-}" "${ANDROID_HOME:-/none}"/ndk/29.* "$root/runtime/android-ndk-r29"; do
        [[ -d $dir/toolchains/llvm/prebuilt ]] && { echo "$dir"/toolchains/llvm/prebuilt/*/bin; return; }
    done
    echo "Falta el NDK r29 de Android: indica su carpeta en NDK_HOME." >&2
    exit 1
}

for abi in "$@"; do
    case $abi in
        host)
            cargo build -q -p requiem-ffi --locked
            install -D -t "$out/host" target/debug/librequiem_ffi.so
            continue ;;
        arm64-v8a) target=aarch64-linux-android clang=aarch64-linux-android ;;
        armeabi-v7a) target=armv7-linux-androideabi clang=armv7a-linux-androideabi ;;
        x86_64) target=x86_64-linux-android clang=x86_64-linux-android ;;
        *) echo "No conozco la arquitectura $abi" >&2; exit 2 ;;
    esac
    tools=$(ndk)
    rustup target list --installed | grep -qx "$target" || rustup target add "$target"
    name=${target^^}
    env "CARGO_TARGET_${name//-/_}_LINKER=$tools/$clang$api-clang" CARGO_PROFILE_RELEASE_STRIP=symbols \
        cargo build -q -p requiem-ffi --target "$target" --release --locked
    install -D -t "$out/jniLibs/$abi" "target/$target/release/librequiem_ffi.so"
done
