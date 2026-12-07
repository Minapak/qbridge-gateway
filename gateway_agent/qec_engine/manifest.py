"""Integrity manifest for the two copies of this engine.

bridge-service (``app/qec_engine``) and qbridge-gateway
(``gateway_agent/qec_engine``) carry byte-identical copies. ``MANIFEST.sha256``
lists the SHA-256 of every engine file; each repository's tests recompute it,
so editing one copy without re-syncing both fails CI.

    python -m app.qec_engine.manifest --write     # after changing the engine
"""

from __future__ import annotations

import hashlib
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
MANIFEST = os.path.join(HERE, "MANIFEST.sha256")


def engine_files() -> dict[str, str]:
    out = {}
    for root, _dirs, files in os.walk(HERE):
        if "__pycache__" in root:
            continue
        for name in files:
            if not name.endswith((".py", ".json")):
                continue
            path = os.path.join(root, name)
            rel = os.path.relpath(path, HERE).replace(os.sep, "/")
            with open(path, "rb") as fh:
                out[rel] = hashlib.sha256(fh.read()).hexdigest()
    return dict(sorted(out.items()))


def render() -> str:
    return "".join(f"{h}  {rel}\n" for rel, h in engine_files().items())


def check() -> bool:
    with open(MANIFEST, "r", encoding="utf-8") as fh:
        return fh.read() == render()


if __name__ == "__main__":
    if "--write" in sys.argv:
        with open(MANIFEST, "w", encoding="utf-8") as fh:
            fh.write(render())
        print(f"wrote {MANIFEST}")
    else:
        print("OK" if check() else "MISMATCH")
        sys.exit(0 if check() else 1)
