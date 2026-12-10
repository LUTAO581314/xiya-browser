# syntax=docker/dockerfile:1

# ---- build stage ---------------------------------------------------------
FROM rust:1.95.0-slim-bookworm AS builder

WORKDIR /app

# rusqlite uses the bundled SQLite amalgamation, so a C compiler (already in
# the rust image) is enough; pkg-config/libssl-dev are only here so that a
# future TLS dependency keeps building unchanged.
RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock ./
COPY src ./src

RUN cargo build --release --locked

# ---- runtime stage -------------------------------------------------------
FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates wget \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --uid 10001 --shell /usr/sbin/nologin xiya \
    && mkdir -p /data \
    && chown xiya:xiya /data

COPY --from=builder /app/target/release/xiya-team-server /usr/local/bin/team-server

ENV XIYA_TEAM_DATA_DIR=/data \
    XIYA_TEAM_BIND=0.0.0.0:18900

USER xiya

EXPOSE 18900
VOLUME ["/data"]

ENTRYPOINT ["team-server"]
