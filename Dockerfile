# QEC engine wheels (2026-12-07): stim and pymatching publish no linux/aarch64
# wheels for Python 3.11; build them in a throw-away stage (g++, git for
# pymatching's CMake fetch) and copy only the wheels into the runtime image.
# sq-qplane (step 5 W5, 2026-12-07): the Rust engine's PyO3 module, built the same
# way as SwiftQuantum_Backend/rust_core. deploy_from_docker.sh uses this repository
# as the build context, so the sources are vendored (vendor/sq-qplane, pinned by
# VENDOR_MANIFEST.sha256 and tests/test_sq_qplane_vendor_manifest.py). bookworm's
# python3 is 3.11 = the runtime's minor version, so the extension ABI matches.
# A build failure fails the image (no `|| true`).
FROM rust:1.82-slim-bookworm AS sq-qplane
RUN apt-get update && apt-get install -y --no-install-recommends python3 python3-dev && rm -rf /var/lib/apt/lists/*
ENV PYO3_PYTHON=python3
WORKDIR /sq
COPY vendor/sq-qplane/ ./
RUN cargo build --release -p sq_qplane_py && \
    mkdir -p /out && cp target/release/libsq_qplane.so /out/sq_qplane.so && ls -l /out

FROM python:3.11-slim AS qec-wheels
RUN apt-get update && apt-get install -y --no-install-recommends g++ git && rm -rf /var/lib/apt/lists/*
RUN pip wheel --no-cache-dir --no-deps -w /wheels "stim>=1.14,<2" "pymatching>=2.2,<3"

FROM python:3.11-slim

WORKDIR /app

COPY --from=qec-wheels /wheels /tmp/qec-wheels
RUN pip install --no-cache-dir /tmp/qec-wheels/*.whl && rm -rf /tmp/qec-wheels

# Copy package files
COPY pyproject.toml requirements.txt ./
COPY gateway_agent/ gateway_agent/

# Install the package
RUN pip install --no-cache-dir .

# sq-qplane extension (stage above); `import sq_qplane` resolves via PYTHONPATH
COPY --from=sq-qplane /out/sq_qplane.so /opt/sq_qplane/sq_qplane.so
ENV PYTHONPATH=/opt/sq_qplane
RUN python -c "import sq_qplane; print('sq_qplane', sq_qplane.__version__)"

# Default config
COPY config.json /app/config.json

EXPOSE 8090

CMD ["qbridge-gateway", "start", "--host", "0.0.0.0", "--port", "8090", "--config", "/app/config.json"]
