#!/usr/bin/env bash
# Build and install the sq_qplane PyO3 extension from vendor/sq-qplane into the
# active Python (local tests). The Docker image builds the same sources in its
# "sq-qplane" stage (rust:1.82-slim-bookworm, linux/arm64 on ECS).
#   python -m venv .v && . .v/bin/activate && scripts/build_sq_qplane.sh
# Needs cargo >= 1.82 and pip. CARGO_TARGET_DIR defaults to a temp dir so no
# build output lands in the (iCloud-synced) repository.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PY="${PYTHON:-python}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${TMPDIR:-/tmp}/sq-qplane-target}"
"$PY" -m pip install -q "maturin>=1.0,<2.0"
OUT="$(mktemp -d)"
(cd "$HERE/vendor/sq-qplane/bindings/py" && "$PY" -m maturin build --release -i "$PY" -o "$OUT")
"$PY" -m pip install -q --force-reinstall --no-deps "$OUT"/sq_qplane-*.whl
"$PY" -c "import sq_qplane; print('sq_qplane', sq_qplane.__version__, 'installed')"
