# syntax=docker/dockerfile:1

# Base images are pinned by digest so the same commit always builds the same image; Dependabot
# bumps the digests weekly. Python packages come from uv.lock, installed with hash checking.
FROM ghcr.io/astral-sh/uv:0.13.15@sha256:9e1afff0fa28872489c48436636abdb8b81f1a7cb4ad2052e73cb28b834f0027 AS uv

# --- zsign: upstream submodule (zsign/upstream, bumped by Dependabot) + our patch ----------------
FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS zsign
# The build context has no git metadata; CI passes `git describe` of the submodule.
ARG ZSIGN_VERSION=
RUN apt-get update \
 && apt-get install -y --no-install-recommends g++ make pkg-config libssl-dev patch \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY zsign/upstream/ ./
COPY zsign/*.patch /patches/
# Windows checkouts (core.autocrlf) bring CRLF files; normalise before patching and building.
RUN test -f build/linux/Makefile \
   || { echo 'zsign/upstream is empty: run "git submodule update --init"' >&2; exit 1; } \
 && find src build/linux /patches -type f -exec sed -i 's/\r$//' {} + \
 && for p in /patches/*.patch; do patch -p1 --forward --batch < "$p"; done \
 && make -C build/linux -j"$(nproc)" ${ZSIGN_VERSION:+VERSION="${ZSIGN_VERSION#v}"} \
 && ./bin/zsign -v

# --- Python wheel -------------------------------------------------------------------------------
FROM python:3.14-slim-trixie@sha256:03d49e06b761277805c529646a538515c22d7b1e2240fc62b704b0e027a2ae2e AS wheel
WORKDIR /build
COPY pyproject.toml uv.lock README.md ./
COPY src ./src
RUN --mount=from=uv,source=/uv,target=/usr/local/bin/uv \
    uv export --frozen --no-dev --no-emit-project --format requirements-txt -o /wheels/requirements.txt \
 && pip wheel --no-cache-dir --no-deps --wheel-dir /wheels .

# Development uses bind-mounted sources. The preview does not build or ship zsign.
FROM python:3.14-slim-trixie@sha256:03d49e06b761277805c529646a538515c22d7b1e2240fc62b704b0e027a2ae2e AS dev
WORKDIR /workspace
COPY pyproject.toml uv.lock README.md ./
COPY src ./src
RUN --mount=from=uv,source=/uv,target=/usr/local/bin/uv \
    uv export --frozen --no-emit-project --format requirements-txt -o /tmp/requirements.txt \
 && pip install --no-cache-dir --require-hashes -r /tmp/requirements.txt \
 && pip install --no-cache-dir --no-deps -e . \
 && rm /tmp/requirements.txt \
 && useradd --system --uid 1000 --home-dir /data --no-create-home app \
 && mkdir /data && chown app /data
ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1 PYTHONPATH=/workspace/src
USER app
CMD ["python", "-m", "uvicorn", "devserver:create", "--factory", "--host", "0.0.0.0", "--reload", "--reload-dir", "/workspace/src"]

FROM dev AS dev-signing
COPY --from=zsign /src/bin/zsign /usr/local/bin/zsign
USER root
RUN apt-get update && apt-get install -y --no-install-recommends zstd && rm -rf /var/lib/apt/lists/*
USER app

# --- runtime ------------------------------------------------------------------------------------
FROM python:3.14-slim-trixie@sha256:03d49e06b761277805c529646a538515c22d7b1e2240fc62b704b0e027a2ae2e AS runtime
LABEL org.opencontainers.image.title="Sideload Signer" \
      org.opencontainers.image.description="Self-hosted iOS app re-signing with working push notifications" \
      org.opencontainers.image.source="https://github.com/JaroxCraft/sideload-signer"
RUN apt-get update \
 && apt-get install -y --no-install-recommends libssl3t64 zstd \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 1000 --home-dir /data --no-create-home app \
 && mkdir -p /data && chown app /data
COPY --from=zsign /src/bin/zsign /usr/local/bin/zsign
COPY --from=wheel /wheels /wheels
RUN pip install --no-cache-dir --require-hashes -r /wheels/requirements.txt \
 && pip install --no-cache-dir --no-deps /wheels/*.whl \
 && rm -rf /wheels
ENV DATA_DIR=/data ZSIGN=/usr/local/bin/zsign PYTHONUNBUFFERED=1 PORT=8000
USER app
WORKDIR /data
EXPOSE 8000
HEALTHCHECK --interval=60s --timeout=5s --start-period=20s \
  CMD python -c "import urllib.request; urllib.request.urlopen('http://127.0.0.1:8000/healthz', timeout=4)"
CMD ["sideload-signer"]
