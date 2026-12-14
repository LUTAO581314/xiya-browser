#!/usr/bin/env bash
set -euo pipefail
version=$(jq -r .defaultVersion kernel/manifest.json)
dest="$PWD/kernel/$version"
if [[ "$RUNNER_OS" = Linux ]]; then key=linux-x64; else key=macos; fi
asset=$(jq -ce --arg v "$version" --arg key "$key" '.versions[] | select(.version==$v) | .platforms[$key]' kernel/manifest.json)
tmp=$(mktemp -d)
curl -fsSL --retry 3 "$(jq -r .url <<<"$asset")" -o "$tmp/archive"
echo "$(jq -r .sha256 <<<"$asset")  $tmp/archive" | shasum -a 256 -c -
mkdir -p "$dest"
if [[ "$key" = macos ]]; then
  mv "$tmp/archive" "$tmp/browser.dmg"
  hdiutil attach "$tmp/browser.dmg" -nobrowse -readonly -mountpoint "$tmp/mount"
  trap 'hdiutil detach "$tmp/mount"' EXIT
  ls -l "$tmp/mount"
  ditto "$tmp/mount/Chromium.app" "$dest/Chromium.app"
  xattr -dr com.apple.quarantine "$dest/Chromium.app" || true
  bin="$dest/Chromium.app/Contents/MacOS/Chromium"
  file "$bin"
  lipo -archs "$bin"
else
  tar -xJf "$tmp/archive" -C "$dest" --strip-components=1
  ls -l "$dest" | head -40 || true
  bin="$dest/chrome"
  if [[ ! -e "$bin" && -x "$dest/chromium" ]]; then ln -s chromium "$bin"; fi
  file "$bin"
  "$bin" --version
  # Run native tests with the same root-owned Chromium path and policy as the deb.
  sudo install -d -m 755 /opt/xiya-browser/kernel
  sudo cp -R kernel/manifest.json "$dest" /opt/xiya-browser/kernel/
  sudo chown -R root:root /opt/xiya-browser
  sudo chmod -R go-w /opt/xiya-browser
  sudo apparmor_parser -r packaging/xiya-browser.apparmor
  echo "XIYA_KERNEL_DIR=/opt/xiya-browser/kernel" >> "$GITHUB_ENV"
fi
test -x "$bin"
