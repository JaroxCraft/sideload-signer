# Measures how long signing takes, next to zsign. Run it with `make benchmark`.
FROM oven/bun:1.5.0-slim@sha256:87bb0c95059d336a4f0eeb75385e4035a6027e7323ac0d91587c2fa83e44123d AS frontend
WORKDIR /build
COPY package.json bun.lock tsconfig.json ./
RUN bun install --frozen-lockfile
COPY frontend/ ./frontend/
RUN bun frontend/build.ts

FROM rust:1-trixie@sha256:d8efef4176c256ac3b3a94cb964ce570e37906df5a818b4e8a0993a886b5932f AS build
WORKDIR /workspace
COPY Cargo.toml Cargo.lock ./
COPY src/ ./src/
COPY certs/ ./certs/
COPY --from=frontend /build/static/ ./static/
COPY examples/ ./examples/
RUN cargo build --release --locked --example sign

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl hyperfine jq openssl unzip
# The official build of the newest zsign
ARG ZSIGN=v1.1.3
RUN curl -fsSL https://github.com/zhlynn/zsign/releases/download/$ZSIGN/zsign-linux-x86_64.tar.gz | tar xz -C /opt \
    && install "$(find /opt -type f -name zsign | head -1)" /usr/local/bin/zsign
COPY --from=build /workspace/target/release/examples/sign /usr/local/bin/sideload-sign
COPY benchmark/run.sh /run.sh
CMD ["bash", "/run.sh"]
