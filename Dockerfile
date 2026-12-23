# syntax=docker/dockerfile:1

# Browser assets from the TypeScript and CSS in frontend/.
# compose.dev.yaml runs this stage to rebuild them while you edit.
FROM oven/bun:1.5.0-slim@sha256:87bb0c95059d336a4f0eeb75385e4035a6027e7323ac0d91587c2fa83e44123d AS frontend
WORKDIR /build
COPY package.json bun.lock tsconfig.json ./
RUN bun install --frozen-lockfile
COPY frontend/ ./frontend/
CMD ["bun", "frontend/build.ts", "--watch"]

FROM frontend AS frontend-build
RUN bun frontend/build.ts

FROM rust:1-trixie@sha256:d8efef4176c256ac3b3a94cb964ce570e37906df5a818b4e8a0993a886b5932f AS rust
WORKDIR /workspace

# Everything the container needs to start, shared by development and production.
FROM scratch AS startup
COPY --chmod=755 <<'SH' /usr/local/bin/start
#!/bin/sh
set -e
# Docker creates a missing bind mount as root. Leave existing files alone.
if [ "$(id -u)" = 0 ]; then
    chown --no-dereference --from=root app /data
    exec setpriv --reuid=app --regid=app --clear-groups "$@"
fi
exec "$@"
SH

# Development: compiles the source mounted by Compose and starts it again after every change.
FROM rust AS dev
RUN useradd --system --uid 1000 --user-group --home-dir /data --create-home app
COPY --from=startup / /
COPY --chmod=755 <<'SH' /usr/local/bin/develop
#!/bin/sh
# Compares times instead of waiting for file events, which Docker Desktop does not pass on reliably.
# The logo is part of the program too. Its content counts, as every frontend build writes it again.
changed() { { find src certs Cargo.toml Cargo.lock -type f -printf '%T@ %p\n' | sort; md5sum static/favicon.svg; } | md5sum; }
stop() { kill "$server" 2>/dev/null; wait "$server" 2>/dev/null; }
trap 'stop; exit 0' TERM INT
while true; do
    current=$(changed)
    if cargo build --locked; then
        [ -z "$server" ] || stop
        start "$CARGO_TARGET_DIR/debug/sideload-signer" &
        server=$!
    fi
    while [ "$current" = "$(changed)" ]; do sleep 1; done
done
SH
ENV CARGO_TARGET_DIR=/target HOME=/data
EXPOSE 8000
HEALTHCHECK CMD ["/target/debug/sideload-signer", "healthcheck"]
CMD ["develop"]

FROM rust AS build
# Dependencies change rarely, so they get a layer of their own. The empty program uses none of them,
# which is the only thing cargo could warn about here.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && touch src/lib.rs \
    && CARGO_BUILD_WARNINGS=allow cargo build --release --locked && rm -r src
COPY src/ ./src/
COPY certs/ ./certs/
COPY --from=frontend-build /build/static/ ./static/
RUN touch src/main.rs src/lib.rs && CARGO_BUILD_WARNINGS=deny cargo build --release --locked

# Production
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS runtime
RUN useradd --system --uid 1000 --user-group --home-dir /data --create-home app
COPY --from=startup / /
COPY --from=build /workspace/target/release/sideload-signer /usr/local/bin/
ENV HOME=/data
WORKDIR /data
ENTRYPOINT ["/usr/local/bin/start"]
EXPOSE 8000
HEALTHCHECK --interval=60s --timeout=5s --start-period=20s CMD ["sideload-signer", "healthcheck"]
CMD ["sideload-signer"]
