"""vendor/sq-qplane is an unmodified copy of ~/Desktop/WORK/sq-qplane (step 5 W5).

The Docker image compiles the PyO3 extension from this copy (deploy_from_docker.sh
uses the repository as build context, so the sources must live here). The copy
is written by sq-qplane/scripts/vendor_into.py together with
VENDOR_MANIFEST.sha256; this test recomputes every hash so a hand edit of the
vendored sources (or a partial re-sync) fails instead of shipping silently.
"""

import hashlib
import os

ROOT = os.path.join(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "vendor", "sq-qplane"
)


def _manifest():
    with open(os.path.join(ROOT, "VENDOR_MANIFEST.sha256"), encoding="utf-8") as fh:
        return [line.split("  ", 1) for line in fh.read().splitlines() if line]


def test_vendored_files_match_manifest():
    entries = _manifest()
    assert entries, "empty manifest"
    for digest, rel in entries:
        with open(os.path.join(ROOT, rel), "rb") as fh:
            assert hashlib.sha256(fh.read()).hexdigest() == digest, rel


def test_no_unlisted_sources():
    listed = {rel for _, rel in _manifest()}
    for d, dirs, files in os.walk(ROOT):
        dirs[:] = [x for x in dirs if x not in ("target", "__pycache__")]
        for f in files:
            rel = os.path.relpath(os.path.join(d, f), ROOT).replace(os.sep, "/")
            if rel == "VENDOR_MANIFEST.sha256" or f == ".DS_Store":
                continue
            assert rel in listed, f"unlisted file in vendor/sq-qplane: {rel}"


def test_python_binding_and_adapters_present():
    listed = {rel for _, rel in _manifest()}
    for rel in (
        "Cargo.toml",
        "Cargo.lock",
        "bindings/py/Cargo.toml",
        "bindings/py/src/lib.rs",
        "bindings/py/src/adapters.rs",
        "crates/statevector/src/lib.rs",
        "crates/uf-decoder/src/lib.rs",
    ):
        assert rel in listed, rel
