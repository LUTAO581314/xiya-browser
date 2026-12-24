# Xiya Team Server — 1C1G Linux Deployment Guide

Deploy `xiya-team-server` (`v0.8.2`, static `x86_64-unknown-linux-musl` binary) on a lightweight **1 vCPU / 1 GB RAM** Linux VPS (Ubuntu, Debian, CentOS, Rocky, AlmaLinux, Alibaba Cloud Linux, OpenCloudOS).

## What the 1C1G Optimization Includes

- **Zero-OOM Streaming Snapshots**: Uploads stream directly into a 64 KiB `BufWriter` `.pending` staging file with incremental SHA-256 and early `413 snapshot_too_large` rejection; downloads stream in 64 KiB chunks.
- **Bounded Concurrency**: Argon2id password hashing/verification runs in `spawn_blocking` gated by 2 permits (`<40 MB` peak auth RAM), and snapshot I/O is gated by 3 permits.
- **SQLite 1C1G Pragmas**: `WAL`, `synchronous=NORMAL`, 4 MiB cache (`-4096`), `temp_store=FILE`, 16 MiB journal limit, `mmap_size=0`.
- **Lightweight Tokio Runtime**: Defaults to `XIYA_WORKER_THREADS=2`, `max_blocking_threads=8`, 1 MiB thread stack, and `systemd` memory cgroup bounds (`MemoryHigh=384M`, `MemoryMax=512M`).
- **Auto Swap Guard**: Automatically provisions a 1 GiB `/swapfile` if physical memory is `<1300 MB` and no swap is enabled.

---

## 1. One-Click Installation

Run as `root` or with `sudo`:

```bash
curl -fsSL https://raw.githubusercontent.com/LUTAO581314/xiya-browser/main/deploy/team-server/install-linux-1c1g.sh -o install-linux-1c1g.sh
chmod +x install-linux-1c1g.sh
sudo ./install-linux-1c1g.sh
```

> **Offline / Local Binary Install:** Place `Xiya-Team-Server-0.8.2-linux-x86_64` in the same directory as `install-linux-1c1g.sh` (or your current working directory). The installer detects it automatically and skips downloading from GitHub Releases.

### Installed Paths

| Path | Purpose |
| --- | --- |
| `/usr/local/bin/xiya-team-server` | Static musl server binary |
| `/var/lib/xiya-team` | SQLite DB (`team.db`) + encrypted snapshots (`blobs/`), `0700` owned by `xiya:xiya` |
| `/etc/xiya-team/team-server.env` | Runtime environment variables |
| `/etc/systemd/system/xiya-team-server.service` | `systemd` service unit (`MemoryHigh=384M`, `MemoryMax=512M`) |

Default `/etc/xiya-team/team-server.env`:

```env
XIYA_TEAM_BIND=0.0.0.0:18900
XIYA_TEAM_DATA_DIR=/var/lib/xiya-team
XIYA_MAX_SNAPSHOT_MB=32
XIYA_WORKER_THREADS=2
```

If you change `team-server.env`, restart the service:

```bash
sudo systemctl restart xiya-team-server
```

---

## 2. HTTPS & WebSocket Reverse Relay with Caddy

For production teams and **Reverse Relay** (`wss://` host tunnels + `https://` remote browser access), place Caddy in front of `xiya-team-server`:

1. Point your domain (e.g. `team.example.com`) `A` record to your VPS IP and open ports `80` and `443` in your cloud security group / firewall (`ufw allow 80,443/tcp` or `firewall-cmd --add-service=http --add-service=https --permanent && firewall-cmd --reload`).
2. Install Caddy (see [Caddy docs](https://caddyserver.com/docs/install)).
3. Copy `Caddyfile.example` to `/etc/caddy/Caddyfile` and replace `team.example.com`:

```caddyfile
team.example.com {
    request_body {
        max_size 40MB
    }

    reverse_proxy 127.0.0.1:18900 {
        flush_interval -1
        header_up X-Real-IP {remote_host}
    }
}
```

> Reverse proxies must preserve the `Authorization` header (required for authenticated `/relay/:host_id/remote/*` and `/api/v1/relay/edge/*` endpoints) and forward WebSocket upgrades (`Connection` / `Upgrade`) unmodified for `ws_bin_v2`.

4. Optionally tighten `/etc/xiya-team/team-server.env` to bind only localhost:

```env
XIYA_TEAM_BIND=127.0.0.1:18900
```

5. Reload Caddy and restart `xiya-team-server`:

```bash
sudo systemctl reload caddy
sudo systemctl restart xiya-team-server
```

Verify externally:

```bash
curl -fsS https://team.example.com/health
```

---

## 3. Operations & Backup

- **Service status**: `sudo systemctl status xiya-team-server`
- **Live logs**: `sudo journalctl -u xiya-team-server -f`
- **Backup**: Back up `/var/lib/xiya-team` (for consistent SQLite backup while running, run `sqlite3 /var/lib/xiya-team/team.db ".backup '/tmp/team.db.bak'"` and archive `/var/lib/xiya-team/blobs`).

---

## 4. Upgrading from v0.8.0 / v0.8.1 to v0.8.2

Upgrading to **`v0.8.2`** is **strongly recommended** to enable:
- **`TS-SEC-001`**: Mandatory Bearer auth, forged `x-xiya-team-*` / `x-xiya-relay-*` header stripping, and gateway RBAC on `/relay/:host_id/remote/*` and `/remote/ws/*`.
- **`TS-PERF-001`**: Strict separation of `ws_bin_v2` ordered streams (`256` frames / `8 MiB` FIFO) with WebSocket `1013 ordered_stream_slow` backpressure closing.
- **`K30-SEC-001`**: Restricting `GET /api/v1/audit-logs` to `owner` / `admin` (`viewer` / `operator` receive `403`).

SQLite schema migrations are lossless and idempotent (`profiles.created_by` is backfilled automatically if upgrading from `v0.8.0`). Back up first, then upgrade:

```bash
# 1. Consistent backup
sudo sqlite3 /var/lib/xiya-team/team.db ".backup '/tmp/team.db.bak'"

# 2. Re-run installer (or replace /usr/local/bin/xiya-team-server with Xiya-Team-Server-0.8.2-linux-x86_64)
sudo ./install-linux-1c1g.sh

# 3. Verify health reports "version":"0.8.2"
curl -fsS http://127.0.0.1:18900/health
```
