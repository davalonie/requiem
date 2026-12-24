#!/usr/bin/env bash
# The Rust of the Android app (#67), from the same commit. Leaves in OUT:
#   jniLibs/ABI  librequiem_app.so, the interface with Tauri, and librequiem_ffi.so, Requiem Core for the playback service
#   kotlin       the classes Tauri and its WebView library bring, compiled with the app's own
#   host         Core for the computer's unit tests
#
#   tools/android/build-rust.sh OUT [arm64-v8a armeabi-v7a x86_64 host]
#
# The interface goes inside the library: it is built here first, unless REQUIEM_WEB_PREBUILT is set and
# frontend/dist-android already has it.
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

if [[ $* != host ]]; then
    [[ -n ${REQUIEM_WEB_PREBUILT:-} ]] || npm run --prefix frontend build -- --mode android --outDir dist-android --emptyOutDir
    [[ -f frontend/dist-android/index.html ]] || { echo "Falta la interfaz en frontend/dist-android." >&2; exit 1; }
    # Tauri's own classes, from the version Cargo.lock fixes.
    tauri=$(cargo metadata --format-version 1 --locked --manifest-path src-tauri/Cargo.toml --filter-platform aarch64-linux-android |
        python3 -c 'import json,sys; print(next(p["manifest_path"] for p in json.load(sys.stdin)["packages"] if p["name"] == "tauri"))')
    rm -rf "$out/kotlin"
    mkdir -p "$out/kotlin/generated"
    cp -r "${tauri%/Cargo.toml}/mobile/android/src/main/java/app" "$out/kotlin/app"
fi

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
    name=${name//-/_}
    export "CARGO_TARGET_${name}_LINKER=$tools/$clang$api-clang" TARGET_CC="$tools/$clang$api-clang" TARGET_AR="$tools/llvm-ar"
    CARGO_PROFILE_RELEASE_STRIP=symbols cargo build -q -p requiem-ffi --target "$target" --release --locked
    # The package is the app's identifier: Tauri names the functions Kotlin calls after it. `custom-protocol` takes the
    # interface from inside the library and not from a development server.
    WRY_ANDROID_PACKAGE=io.github.davalonie.requiem WRY_ANDROID_LIBRARY=requiem_app \
        WRY_ANDROID_KOTLIN_FILES_OUT_DIR="$out/kotlin/generated" \
        cargo build -q --manifest-path src-tauri/Cargo.toml --lib --target "$target" --release --locked \
        --features tauri/custom-protocol --config "target.$target.rustflags=['-Clink-arg=-landroid', '-Clink-arg=-llog', '-Clink-arg=-lOpenSLES']"
    install -D -t "$out/jniLibs/$abi" "target/$target/release/librequiem_ffi.so" "src-tauri/target/$target/release/librequiem_app.so"
done
