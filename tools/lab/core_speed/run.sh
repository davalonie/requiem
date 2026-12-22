#!/usr/bin/env bash
# Requiem Core with the shared examples (tests/contracts/playback) in its three forms, on this computer (#92):
# called from Rust, as the browser's WebAssembly module and from Java through JNI. One after another.
#
#   tools/lab/core_speed/run.sh [rounds]      needs Rust, Node, a JDK in JAVA_HOME and frontend/scripts/build-core.sh run
set -euo pipefail
root=$(cd "$(dirname "$0")/../../.." && pwd -P)
rounds=${1:-300}
examples=$root/tests/contracts/playback
cd "$root"
cargo build -q --release --locked -p requiem-ffi --lib --example speed
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
python3 - "$examples" >"$work/lines" <<'PY'
import json, pathlib, sys
for path in sorted(pathlib.Path(sys.argv[1]).glob("*.json")):
    doc = json.loads(path.read_text())
    print("C", json.dumps(doc["config"]))
    for step in doc["steps"]:
        print("R" if step.get("restart") else "S " + json.dumps(step["input"]))
PY
echo "Rust: $(target/release/examples/speed "$examples" "$rounds")"
echo "WebAssembly: $(node tools/lab/core_speed/wasm.mjs "$examples" "$rounds")"
"${JAVA_HOME:?}/bin/javac" -d "$work" tools/lab/core_speed/NativeCore.java
echo "JNI: $("$JAVA_HOME/bin/java" --enable-native-access=ALL-UNNAMED -Djava.library.path=target/release -cp "$work" \
    com.requiem.app.core.NativeCore "$work/lines" "$rounds")"
