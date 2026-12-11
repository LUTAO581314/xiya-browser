#!/usr/bin/env bash
set -euo pipefail

# Reproducible static Linux x86_64 (musl + crt-static) build for Xiya Team Server.
# Usage: ./deploy/team-server/build-linux-musl.sh [output_dir]

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/../.." && pwd)"
SRC_DIR="${REPO_ROOT}/apps/team-server"
OUT_DIR="${1:-${REPO_ROOT}/dist/team-server}"
VERSION="${VERSION:-0.5.0}"
OUT_BIN="Xiya-Team-Server-${VERSION}-linux-x86_64"

mkdir -p "${OUT_DIR}"

docker run --rm --platform linux/amd64 \
  -v "${SRC_DIR}:/src:ro" \
  -v "${OUT_DIR}:/out" \
  rust:1-alpine sh -euxc "
    apk add --no-cache build-base curl
    cp -r /src /tmp/build
    cd /tmp/build
    CARGO_TARGET_DIR=/tmp/target RUSTFLAGS='-C target-feature=+crt-static' cargo build --release --locked --target x86_64-unknown-linux-musl
    (ldd /tmp/target/x86_64-unknown-linux-musl/release/xiya-team-server || true)
    {
      /tmp/target/x86_64-unknown-linux-musl/release/xiya-team-server &
      pid=\$!
      sleep 2
      curl -fsS http://127.0.0.1:18900/health
      echo ''
      kill \$pid || true
      cp /tmp/target/x86_64-unknown-linux-musl/release/xiya-team-server '/out/${OUT_BIN}'
      chmod 755 '/out/${OUT_BIN}'
    }
  "

ls -lh "${OUT_DIR}/${OUT_BIN}"
