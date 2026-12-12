# syntax=docker/dockerfile:1

# --- zsign: upstream submodule (zsign/upstream, bumped by Dependabot) + our patch ----------------
FROM debian:bookworm-slim AS zsign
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
FROM python:3.13-slim-bookworm AS wheel
WORKDIR /build
COPY pyproject.toml README.md ./
COPY src ./src
RUN pip wheel --no-cache-dir --no-deps --wheel-dir /wheels .

# Development uses bind-mounted sources. The preview does not build or ship zsign.
FROM python:3.13-slim-bookworm AS dev
WORKDIR /workspace
COPY pyproject.toml README.md ./
COPY src ./src
RUN pip install --no-cache-dir -e ".[dev]" \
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
FROM python:3.13-slim-bookworm AS runtime
LABEL org.opencontainers.image.title="Sideload Signer" \
      org.opencontainers.image.description="Self-hosted iOS app re-signing with working push notifications" \
      org.opencontainers.image.source="https://github.com/JaroxCraft/sideload-signer"
RUN apt-get update \
 && apt-get install -y --no-install-recommends libssl3 zstd \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 1000 --home-dir /data --no-create-home app \
 && mkdir -p /data && chown app /data
COPY --from=zsign /src/bin/zsign /usr/local/bin/zsign
COPY --from=wheel /wheels /wheels
RUN pip install --no-cache-dir /wheels/*.whl && rm -rf /wheels
ENV DATA_DIR=/data ZSIGN=/usr/local/bin/zsign PYTHONUNBUFFERED=1 PORT=8000
USER app
WORKDIR /data
EXPOSE 8000
HEALTHCHECK --interval=60s --timeout=5s --start-period=20s \
  CMD python -c "import urllib.request; urllib.request.urlopen('http://127.0.0.1:8000/healthz', timeout=4)"
CMD ["sideload-signer"]
