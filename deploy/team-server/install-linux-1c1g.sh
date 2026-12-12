#!/usr/bin/env bash
set -euo pipefail

VERSION="0.6.0"
BINARY_NAME="Xiya-Team-Server-${VERSION}-linux-x86_64"
RELEASE_BASE="https://github.com/LUTAO581314/xiya-browser/releases/latest/download"
INSTALL_BIN="/usr/local/bin/xiya-team-server"
DATA_DIR="/var/lib/xiya-team"
ENV_DIR="/etc/xiya-team"
ENV_FILE="${ENV_DIR}/team-server.env"
SERVICE_FILE="/etc/systemd/system/xiya-team-server.service"
SERVICE_USER="xiya"

log() {
  printf '[xiya-team-server] %s\n' "$*"
}

fail() {
  printf '[xiya-team-server] ERROR: %s\n' "$*" >&2
  exit 1
}

if [[ "$(uname -s)" != "Linux" ]]; then
  fail "This installer only supports Linux."
fi

if [[ "$(uname -m)" != "x86_64" ]]; then
  fail "Unsupported architecture: $(uname -m). Only x86_64 is supported by ${BINARY_NAME}."
fi

if [[ "$(id -u)" -ne 0 ]]; then
  if command -v sudo >/dev/null 2>&1; then
    exec sudo -E bash "$0" "$@"
  fi
  fail "Please run this script as root or with sudo."
fi

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
CALLER_PWD="$(pwd)"

detect_distro() {
  if [[ -r /etc/os-release ]]; then
    # shellcheck disable=SC1091
    source /etc/os-release
    echo "${ID:-unknown} (${PRETTY_NAME:-linux})"
  else
    echo "unknown"
  fi
}

install_prereqs() {
  local need_curl=0
  local need_sha256=0
  command -v curl >/dev/null 2>&1 || need_curl=1
  command -v sha256sum >/dev/null 2>&1 || need_sha256=1

  if [[ "$need_curl" -eq 0 && "$need_sha256" -eq 0 ]]; then
    return
  fi

  log "Installing required tools (curl / ca-certificates / coreutils)..."
  if command -v apt-get >/dev/null 2>&1; then
    apt-get update -y
    apt-get install -y curl ca-certificates coreutils
  elif command -v dnf >/dev/null 2>&1; then
    dnf install -y curl ca-certificates coreutils
  elif command -v yum >/dev/null 2>&1; then
    yum install -y curl ca-certificates coreutils
  else
    fail "Missing curl or sha256sum and no supported package manager (apt-get/dnf/yum) found."
  fi
}

ensure_swap_on_1c1g() {
  local mem_total_kb swap_total_kb
  mem_total_kb="$(awk '/^MemTotal:/ {print $2}' /proc/meminfo 2>/dev/null || echo 0)"
  swap_total_kb="$(awk '/^SwapTotal:/ {print $2}' /proc/meminfo 2>/dev/null || echo 0)"

  # 1300 MB = 1331200 KiB
  if [[ "$mem_total_kb" -gt 0 && "$mem_total_kb" -lt 1331200 && "$swap_total_kb" -eq 0 ]]; then
    if [[ -e /swapfile ]]; then
      log "/swapfile already exists; enabling if inactive."
      chmod 0600 /swapfile
      mkswap /swapfile >/dev/null 2>&1 || true
      swapon /swapfile || true
    else
      log "Detected <1300 MB RAM (${mem_total_kb} KiB) with no swap; creating 1 GiB /swapfile..."
      if ! fallocate -l 1G /swapfile 2>/dev/null; then
        dd if=/dev/zero of=/swapfile bs=1M count=1024 status=progress
      fi
      chmod 0600 /swapfile
      mkswap /swapfile
      swapon /swapfile
    fi

    if ! grep -qE '^/swapfile[[:space:]]' /etc/fstab 2>/dev/null; then
      printf '/swapfile none swap sw 0 0\n' >> /etc/fstab
    fi
    log "Swap configured: $(swapon --show --noheadings 2>/dev/null || echo '/swapfile active')"
  fi
}

resolve_binary() {
  local local_candidate=""
  if [[ -f "${SCRIPT_DIR}/${BINARY_NAME}" ]]; then
    local_candidate="${SCRIPT_DIR}/${BINARY_NAME}"
  elif [[ -f "${CALLER_PWD}/${BINARY_NAME}" ]]; then
    local_candidate="${CALLER_PWD}/${BINARY_NAME}"
  fi

  if [[ -n "$local_candidate" ]]; then
    log "Installing local binary from ${local_candidate}..."
    install -m 0755 "$local_candidate" "$INSTALL_BIN"
    return
  fi

  local tmp_dir
  tmp_dir="$(mktemp -d)"
  trap 'rm -rf -- "$tmp_dir"' RETURN

  log "Downloading ${BINARY_NAME} and SHA256SUMS.txt from GitHub Releases..."
  curl -fsSL "${RELEASE_BASE}/${BINARY_NAME}" -o "${tmp_dir}/${BINARY_NAME}"
  curl -fsSL "${RELEASE_BASE}/SHA256SUMS.txt" -o "${tmp_dir}/SHA256SUMS.txt"

  log "Verifying SHA-256 checksum..."
  (
    cd "$tmp_dir"
    local expected
    expected="$(grep -E "[[:space:]](\./)?${BINARY_NAME}$" SHA256SUMS.txt | head -n 1 | awk '{print $1}')"
    if [[ -z "$expected" ]]; then
      fail "Entry for ${BINARY_NAME} not found in SHA256SUMS.txt"
    fi
    printf '%s  %s\n' "$expected" "$BINARY_NAME" | sha256sum -c -
  )

  install -m 0755 "${tmp_dir}/${BINARY_NAME}" "$INSTALL_BIN"
}

ensure_user_and_dirs() {
  local nologin_shell="/usr/sbin/nologin"
  if [[ ! -x "$nologin_shell" && -x /sbin/nologin ]]; then
    nologin_shell="/sbin/nologin"
  fi

  if ! id -u "$SERVICE_USER" >/dev/null 2>&1; then
    log "Creating system user '${SERVICE_USER}'..."
    useradd --system --no-create-home --shell "$nologin_shell" "$SERVICE_USER"
  fi

  mkdir -p "$DATA_DIR" "$ENV_DIR"
  chown -R "${SERVICE_USER}:${SERVICE_USER}" "$DATA_DIR"
  chmod 0700 "$DATA_DIR"
  chmod 0755 "$ENV_DIR"

  if [[ ! -f "$ENV_FILE" ]]; then
    log "Writing default environment file to ${ENV_FILE}..."
    cat > "$ENV_FILE" <<'EOF'
XIYA_TEAM_BIND=0.0.0.0:18900
XIYA_TEAM_DATA_DIR=/var/lib/xiya-team
XIYA_MAX_SNAPSHOT_MB=32
XIYA_WORKER_THREADS=2
EOF
    chown "root:${SERVICE_USER}" "$ENV_FILE"
    chmod 0640 "$ENV_FILE"
  else
    log "Keeping existing ${ENV_FILE}."
  fi
}

write_systemd_service() {
  log "Writing systemd unit ${SERVICE_FILE}..."
  cat > "$SERVICE_FILE" <<EOF
[Unit]
Description=Xiya Team Server (1C1G Optimized)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=${SERVICE_USER}
Group=${SERVICE_USER}
EnvironmentFile=${ENV_FILE}
WorkingDirectory=${DATA_DIR}
ExecStart=${INSTALL_BIN}
Restart=always
RestartSec=3
LimitNOFILE=16384
MemoryHigh=384M
MemoryMax=512M
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ReadWritePaths=${DATA_DIR}

[Install]
WantedBy=multi-user.target
EOF
  chmod 0644 "$SERVICE_FILE"
}

start_and_verify() {
  if ! command -v systemctl >/dev/null 2>&1; then
    fail "systemctl not found; systemd is required."
  fi

  systemctl daemon-reload
  systemctl enable --now xiya-team-server
  systemctl restart xiya-team-server

  log "Verifying http://127.0.0.1:18900/health ..."
  local attempt=0
  local response=""
  while [[ "$attempt" -lt 15 ]]; do
    if response="$(curl -fsS http://127.0.0.1:18900/health 2>/dev/null)"; then
      log "Health check passed: ${response}"
      return
    fi
    attempt=$((attempt + 1))
    sleep 1
  done

  systemctl status xiya-team-server --no-pager || true
  fail "xiya-team-server failed health check on http://127.0.0.1:18900/health"
}

print_nginx_snippet() {
  cat <<'EOF'

[xiya-team-server] Recommended Nginx reverse-proxy snippet (Relay & Media Pool):
server {
    listen 443 ssl http2;
    server_name team.example.com;

    client_max_body_size 128m;

    location / {
        proxy_pass http://127.0.0.1:18900;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_buffering off;
        proxy_request_buffering off;
        proxy_read_timeout 3600s;
    }
}
EOF
}

main() {
  log "Detected Linux distro: $(detect_distro)"
  install_prereqs
  ensure_swap_on_1c1g
  resolve_binary
  ensure_user_and_dirs
  write_systemd_service
  start_and_verify

  log "Installation complete!"
  log "Service: systemctl status xiya-team-server"
  log "Logs:    journalctl -u xiya-team-server -f"
  log "Config:  ${ENV_FILE}"
  print_nginx_snippet
}

main "$@"
