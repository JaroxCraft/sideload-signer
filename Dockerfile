# --- zsign (pinned upstream commit + local patch) ------------------------------------
FROM debian:bookworm-slim AS zsign
ARG ZSIGN_COMMIT=9299685bab7ef99827e06e5dfda93af747386590
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates git g++ make pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
RUN git clone https://github.com/zhlynn/zsign.git . && git checkout "$ZSIGN_COMMIT"
COPY zsign/*.patch /patches/
RUN git apply /patches/*.patch && cd build/linux && make -j"$(nproc)" && ./../../bin/zsign -v

# --- app ------------------------------------------------------------------------------
FROM python:3.13-slim-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends openssl libssl3 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 1000 --home /app app
COPY --from=zsign /src/bin/zsign /usr/local/bin/zsign
WORKDIR /app
COPY requirements.txt .
RUN pip install --no-cache-dir -r requirements.txt
COPY app ./app
ENV DATA_DIR=/data ZSIGN=/usr/local/bin/zsign PYTHONUNBUFFERED=1
USER app
EXPOSE 8000
HEALTHCHECK --interval=60s --timeout=5s CMD python -c "import urllib.request;urllib.request.urlopen('http://127.0.0.1:8000/healthz',timeout=4)"
CMD ["uvicorn", "app.main:app", "--host", "0.0.0.0", "--port", "8000", "--proxy-headers", "--forwarded-allow-ips", "*"]
