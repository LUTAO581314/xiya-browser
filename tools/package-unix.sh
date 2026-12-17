#!/usr/bin/env bash
set -euo pipefail
root="$PWD"
if [[ "${RUNNER_OS:-}" = macOS ]]; then
  caffeinate -dimsu &
  caffeinate_pid=$!
  trap 'kill "$caffeinate_pid" 2>/dev/null || true' EXIT
fi
version=$(jq -r .version apps/desktop/package.json)
kv=$(jq -r .defaultVersion kernel/manifest.json)
out="$root/release-out"
stage=$(mktemp -d)
mkdir -p "$out"
cd apps/desktop
if [[ "$RUNNER_OS" = Linux ]]; then
  pnpm tauri build --no-bundle
  folder="Xiya-Browser-$version-linux-x64"
  dist="$stage/$folder"
  mkdir -p "$dist"
  cp src-tauri/target/release/xiya-browser "$dist/"
  resources="$dist"
  exe="$dist/xiya-browser"
else
  pnpm tauri build --bundles app
  dist="$stage/Xiya Browser.app"
  ditto 'src-tauri/target/release/bundle/macos/Xiya Browser.app' "$dist"
  plutil -remove LSRequiresCarbon "$dist/Contents/Info.plist" 2>/dev/null || true
  plutil -replace LSMinimumSystemVersion -string "12.0" "$dist/Contents/Info.plist"
  resources="$dist/Contents/Resources"
  exe="$dist/Contents/MacOS/xiya-browser"
fi
cd "$root"
mkdir -p "$resources/kernel"
cp LICENSE THIRD_PARTY_NOTICES.md "$resources/"
cp kernel/manifest.json "$resources/kernel/"
if [[ "$RUNNER_OS" = Linux ]]; then
  cp -a "kernel/$kv" "$resources/kernel/"
  deb="$out/$folder.deb"
  bash tools/build-linux-deb.sh "$dist" "$deb" "$version"
  sudo apt-get install -y "$deb"
  dpkg-query -W xiya-browser
  unset XIYA_KERNEL_DIR
  exe=/opt/xiya-browser/xiya-browser
  browser="/opt/xiya-browser/kernel/$kv/chrome"
  cmp "$exe" "$dist/xiya-browser"
  cmp "$browser" "$dist/kernel/$kv/chrome"
else
  ditto "kernel/$kv" "$resources/kernel/$kv"
  browser="$resources/kernel/$kv/Chromium.app/Contents/MacOS/Chromium"
  lipo "$browser" -verify_arch arm64
  lipo "$exe" -verify_arch arm64
  # codesign rejects Finder info, resource forks, and AppleDouble files
  # copied with the Chromium bundle.
  xattr -cr "$dist"
  dot_clean -m "$dist"
  codesign --force --sign - "$dist"
  codesign --verify --strict --verbose "$dist"
  plutil -extract LSMinimumSystemVersion raw "$dist/Contents/Info.plist" | grep -qx '12.0'
fi
test -x "$exe"
test -x "$browser"
file "$exe" "$browser"
smoke=$(mktemp -d)
export XIYA_DATA_DIR="$smoke/data"
export WEBKIT_DISABLE_DMABUF_RENDERER=1
cd "$smoke"
runner=(env)
if [[ "$RUNNER_OS" = Linux ]]; then runner=(xvfb-run -a dbus-run-session --); fi
# Smoke test only the staged files from outside the checkout.
"${runner[@]}" bash -euc '
  "$1" &
  pid=$!
  trap "kill $pid 2>/dev/null || true" EXIT
  for i in {1..30}; do
    kill -0 "$pid"
    [[ -s "$XIYA_DATA_DIR/state.json" ]] && break
    sleep 1
  done
  sleep 5
  kill -0 "$pid"
  test -s "$XIYA_DATA_DIR/state.key"
  jq -e ".format == \"unix-aes256-gcm-v1\"" "$XIYA_DATA_DIR/state.json"
' smoke "$exe"
echo 'Native startup and private state OK'
if [[ "$RUNNER_OS" = Linux ]]; then
  dpkg-deb --info "$deb"
  sudo apt-get remove -y xiya-browser
else
  ln -s /Applications "$stage/Applications"
  dmg="$out/Xiya-Browser-$version-macos-$(uname -m).dmg"
  hdiutil create -volname 'Xiya Browser' -srcfolder "$stage" -format UDZO "$dmg"
  hdiutil verify "$dmg"
fi
cd "$out"
shasum -a 256 Xiya-*
