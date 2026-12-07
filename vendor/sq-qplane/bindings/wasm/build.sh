#!/usr/bin/env bash
# Build sq-qplane to WebAssembly (same recipe as SwiftQuantumIDE_Web/wasm/sq_turbo/build.sh).
# Requires: rustup target add wasm32-unknown-unknown. Optional: wasm-opt.
# OUT_DIR defaults to ./pkg; for the IDE use OUT_DIR=<web>/public/wasm (W4, not done in W1).
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-$HERE/../../target}"
OUT_DIR="${OUT_DIR:-$HERE/pkg}"
cargo build --manifest-path "$HERE/Cargo.toml" --target wasm32-unknown-unknown --release
WASM="$TARGET_DIR/wasm32-unknown-unknown/release/sq_qplane_wasm.wasm"
mkdir -p "$OUT_DIR"
if command -v wasm-opt >/dev/null 2>&1; then
  wasm-opt -O3 "$WASM" -o "$OUT_DIR/sq_qplane.wasm"
else
  cp "$WASM" "$OUT_DIR/sq_qplane.wasm"
fi
echo "staged $(wc -c < "$OUT_DIR/sq_qplane.wasm") bytes at $OUT_DIR/sq_qplane.wasm"
