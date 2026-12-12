# syntax=docker/dockerfile:1
FROM ghcr.io/astral-sh/uv:0.13.15@sha256:9e1afff0fa28872489c48436636abdb8b81f1a7cb4ad2052e73cb28b834f0027 AS uv

# Compile the patched signer without shipping the compiler.
FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS zsign
ARG ZSIGN_VERSION
WORKDIR /src
RUN apt-get update && apt-get install -y --no-install-recommends g++ make libssl-dev pkg-config patch

COPY zsign/upstream/ ./
COPY zsign/*.patch /patches/
RUN <<'SH'
set -eu
test -f build/linux/Makefile || { echo "Run git submodule update --init"; exit 1; }

# The patch and upstream files must use the same line endings on Windows checkouts.
find src build/linux /patches -type f -exec sed -i 's/\r$//' {} +
for file in /patches/*.patch; do
    patch -p1 --forward --batch < "$file"
done
make -C build/linux -j"$(nproc)" ${ZSIGN_VERSION:+VERSION="${ZSIGN_VERSION#v}"}
./bin/zsign -v
SH

# Shared runtime
FROM python:3.14-slim-trixie@sha256:03d49e06b761277805c529646a538515c22d7b1e2240fc62b704b0e027a2ae2e AS base
WORKDIR /workspace
ENV PATH="/opt/venv/bin:$PATH" UV_PROJECT_ENVIRONMENT=/opt/venv UV_NO_CACHE=1
ENV PYTHONUNBUFFERED=1 PYTHONDONTWRITEBYTECODE=1 HOME=/data

RUN apt-get update && apt-get install -y --no-install-recommends curl libssl3t64 zstd \
    && rm -rf /var/lib/apt/lists/*
RUN useradd --system --uid 1000 --user-group --home-dir /data --create-home app
COPY --from=zsign /src/bin/zsign /usr/local/bin/

# Docker creates a missing bind mount as root. Leave existing files alone.
COPY --chmod=755 <<'SH' /usr/local/bin/start
#!/bin/sh
set -e
if [ "$(id -u)" = 0 ]; then
    chown --no-dereference --from=root app /data
    exec setpriv --reuid=app --regid=app --clear-groups "$@"
fi
exec "$@"
SH
ENTRYPOINT ["/usr/local/bin/start"]
EXPOSE 8000
HEALTHCHECK --interval=60s --timeout=5s --start-period=20s CMD curl -fsS http://127.0.0.1:8000/healthz

COPY pyproject.toml uv.lock README.md ./
RUN --mount=from=uv,source=/uv,target=/bin/uv uv sync --locked --no-dev --no-install-project

# Development uses the source mounted by Compose.
FROM base AS dev
RUN --mount=from=uv,source=/uv,target=/bin/uv uv sync --locked --no-install-project
ENV PYTHONPATH=/workspace/src
CMD ["uvicorn", "devserver:create", "--factory", "--host", "0.0.0.0", "--reload", "--reload-dir", "/workspace/src"]

# Production
FROM base AS runtime
RUN --mount=from=uv,source=/uv,target=/bin/uv \
    --mount=type=bind,source=src,target=/workspace/src \
    uv sync --locked --no-dev --no-editable
WORKDIR /data
CMD ["sideload-signer"]
