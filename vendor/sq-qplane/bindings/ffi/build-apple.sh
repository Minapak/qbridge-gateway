#!/usr/bin/env bash
# Build the sq_qplane static library for the SwiftQuantum target slices
# (same recipe as SwiftQuantum/Apps/SuperpositionVisualizer/RustEngine/build-rust.sh).
# Set CARGO_TARGET_DIR to keep build products off iCloud-synced folders.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
TARGET_DIR="${CARGO_TARGET_DIR:-$HERE/../../target}"
TARGETS=(${SQP_TARGETS:-aarch64-apple-darwin x86_64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim})
for t in "${TARGETS[@]}"; do
  rustup target add "$t" >/dev/null
  cargo build --manifest-path "$HERE/Cargo.toml" --release --target "$t"
done
if [[ -f "$TARGET_DIR/aarch64-apple-darwin/release/libsq_qplane.a" && -f "$TARGET_DIR/x86_64-apple-darwin/release/libsq_qplane.a" ]]; then
  UNIV="$TARGET_DIR/universal-apple-darwin/release"
  mkdir -p "$UNIV"
  lipo -create -output "$UNIV/libsq_qplane.a" \
    "$TARGET_DIR/aarch64-apple-darwin/release/libsq_qplane.a" \
    "$TARGET_DIR/x86_64-apple-darwin/release/libsq_qplane.a"
  lipo -info "$UNIV/libsq_qplane.a"
fi
