#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 3 ]]; then
  echo "Usage: $0 STAGED_APP_DIR OUTPUT_DEB VERSION" >&2
  exit 2
fi

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
stage=$(cd "$1" && pwd)
output=$(realpath -m "$2")
version=$3
if [[ ! "$version" =~ ^[0-9][A-Za-z0-9.+:~_-]*$ ]]; then
  echo "Invalid Debian package version: $version" >&2
  exit 1
fi
profile="$repo_root/packaging/xiya-browser.apparmor"
icon="$repo_root/apps/desktop/src-tauri/icons/128x128.png"

[[ -f "$stage/xiya-browser" && -f "$stage/kernel/manifest.json" ]] || {
  echo "Staged app must contain xiya-browser and kernel/manifest.json" >&2
  exit 1
}
[[ -f "$profile" && -f "$icon" ]] || {
  echo "AppArmor profile or application icon is missing" >&2
  exit 1
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
package="$work/package"
install -d "$package/DEBIAN" "$package/opt/xiya-browser" \
  "$package/usr/share/applications" "$package/usr/share/icons/hicolor/128x128/apps" \
  "$package/etc/apparmor.d"
cp -a "$stage/." "$package/opt/xiya-browser/"
chmod -R u+rwX,go+rX,go-w "$package/opt/xiya-browser"
chmod 755 "$package/opt/xiya-browser/xiya-browser"
install -m 644 "$icon" "$package/usr/share/icons/hicolor/128x128/apps/xiya-browser.png"
install -m 644 "$profile" "$package/etc/apparmor.d/xiya-browser"

cat > "$package/DEBIAN/control" <<EOF
Package: xiya-browser
Version: $version
Section: web
Priority: optional
Architecture: amd64
Maintainer: Xiya Browser
Depends: libgtk-3-0t64, libwebkit2gtk-4.1-0, libayatana-appindicator3-1, librsvg2-2, libssl3t64, libasound2t64, libnss3, libxss1, libxtst6, libgbm1, libx11-xcb1, libxcomposite1, libxdamage1, libxfixes3, libxrandr2, libxkbcommon0, libcups2t64, libdrm2, libatk-bridge2.0-0t64, libatspi2.0-0t64, libdbus-1-3, libxdo3, xdg-utils, zenity, apparmor
Description: Xiya Browser desktop application
EOF
cat > "$package/DEBIAN/conffiles" <<'EOF'
/etc/apparmor.d/xiya-browser
EOF
cat > "$package/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = configure ] && command -v apparmor_parser >/dev/null 2>&1 && \
   [ -r /sys/module/apparmor/parameters/enabled ] && \
   [ "$(cat /sys/module/apparmor/parameters/enabled)" = Y ]; then
    apparmor_parser -r /etc/apparmor.d/xiya-browser
fi
EOF
cat > "$package/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = remove ] && command -v apparmor_parser >/dev/null 2>&1 && \
   [ -r /sys/module/apparmor/parameters/enabled ] && \
   [ "$(cat /sys/module/apparmor/parameters/enabled)" = Y ] && \
   [ -f /etc/apparmor.d/xiya-browser ]; then
    apparmor_parser -R /etc/apparmor.d/xiya-browser
fi
EOF
chmod 755 "$package/DEBIAN/postinst" "$package/DEBIAN/prerm"
cat > "$package/usr/share/applications/xiya-browser.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Xiya Browser
Exec=/opt/xiya-browser/xiya-browser
Icon=xiya-browser
Categories=Network;WebBrowser;
Terminal=false
EOF
mkdir -p "$(dirname "$output")"
dpkg-deb --root-owner-group --build "$package" "$output"
