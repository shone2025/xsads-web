#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright 2026 Bogdan Shapovalov and the Fury authors
#
# The macOS installer of the web console (web/installer/README.md).
#
#   web/installer/macos/build.sh --version 0.8.4 \
#     --agent target/universal/fury-agent --launcher target/universal/fury-web \
#     --out dist
#
# Two component packages in one product archive, so the Docker part can be
# unticked under "Customise": docker.pkg has no payload, only a script that
# installs Docker Desktop when it is not there; app.pkg puts Fury Web.app in
# /Applications and sets up the login item and the desktop icon.
#
# Signing is optional and comes from the environment, as in
# tools/release/sign-shell.sh (an identity in a public tree prints a name):
#   APPLE_SIGNING_IDENTITY    Developer ID Application: … — the binaries and the app
#   APPLE_INSTALLER_IDENTITY  Developer ID Installer: … — the package
#   FURY_NOTARY_KEY, FURY_NOTARY_KEY_ID, FURY_NOTARY_ISSUER, or
#   FURY_NOTARY_PROFILE       notarise and staple the package
# Without them the package is unsigned and Gatekeeper asks the user to allow
# it in System Settings → Privacy & Security.

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
version="" agent="" launcher="" out="$repo/dist"

while [ $# -gt 0 ]; do
  case "$1" in
    --version)  version="${2:?}"; shift 2 ;;
    --agent)    agent="${2:?}"; shift 2 ;;
    --launcher) launcher="${2:?}"; shift 2 ;;
    --out)      out="${2:?}"; shift 2 ;;
    -h|--help)  sed -n '4,22p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
if [ -z "$version" ] || [ ! -f "$agent" ] || [ ! -f "$launcher" ]; then
  echo "usage: build.sh --version X.Y.Z --agent PATH --launcher PATH [--out DIR]" >&2
  exit 2
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"

echo "== Fury Web.app"
root="$work/root"
app="$root/Applications/Fury Web.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 0755 "$launcher" "$app/Contents/MacOS/fury-web"
install -m 0755 "$agent" "$app/Contents/MacOS/fury-agent"
cp "$repo/desktop/src-tauri/icons/icon.icns" "$app/Contents/Resources/icon.icns"
install -m 0755 "$here/uninstall.sh" "$app/Contents/Resources/uninstall.sh"
# LSUIElement: the launcher starts the console and exits, so no Dock icon
# bounces for it.
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>dev.fury.web</string>
  <key>CFBundleName</key><string>Fury Web</string>
  <key>CFBundleDisplayName</key><string>Fury Web</string>
  <key>CFBundleExecutable</key><string>fury-web</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSUIElement</key><true/>
</dict>
</plist>
PLIST

if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
  echo "== signing the app"
  # Inside out: the nested binaries first, then the bundle that seals them.
  for bin in fury-agent fury-web; do
    codesign --force --options runtime --timestamp --sign "$APPLE_SIGNING_IDENTITY" "$app/Contents/MacOS/$bin"
  done
  codesign --force --options runtime --timestamp --sign "$APPLE_SIGNING_IDENTITY" "$app"
  codesign --verify --deep --strict --verbose=2 "$app"
fi

echo "== component packages"
# Not relocatable: with the default, Installer puts the app wherever another
# copy with the same identifier happens to be, and the login item points at
# /Applications.
pkgbuild --analyze --root "$root" "$work/components.plist"
/usr/libexec/PlistBuddy -c "Set :0:BundleIsRelocatable false" "$work/components.plist"
pkgbuild --root "$root" --component-plist "$work/components.plist" \
  --scripts "$here/scripts/app" --identifier dev.fury.web.app --version "$version" \
  --install-location / "$work/app.pkg"
pkgbuild --nopayload --scripts "$here/scripts/docker" --identifier dev.fury.web.docker \
  --version "$version" "$work/docker.pkg"

echo "== product archive"
sed "s/@VERSION@/$version/g" "$here/distribution.xml" > "$work/distribution.xml"
pkg="$out/FuryWeb-$version-macos.pkg"
sign=()
[ -n "${APPLE_INSTALLER_IDENTITY:-}" ] && sign=(--sign "$APPLE_INSTALLER_IDENTITY" --timestamp)
productbuild --distribution "$work/distribution.xml" --resources "$here/resources" \
  --package-path "$work" ${sign[@]+"${sign[@]}"} "$pkg"

if [ -n "${APPLE_INSTALLER_IDENTITY:-}" ]; then
  if [ -n "${FURY_NOTARY_KEY:-}" ] && [ -n "${FURY_NOTARY_KEY_ID:-}" ] && [ -n "${FURY_NOTARY_ISSUER:-}" ]; then
    auth=(--key "$FURY_NOTARY_KEY" --key-id "$FURY_NOTARY_KEY_ID" --issuer "$FURY_NOTARY_ISSUER")
  elif [ -n "${FURY_NOTARY_PROFILE:-}" ]; then
    auth=(--keychain-profile "$FURY_NOTARY_PROFILE")
  else
    auth=()
  fi
  if [ ${#auth[@]} -gt 0 ]; then
    echo "== notarising"
    xcrun notarytool submit "$pkg" "${auth[@]}" --wait
    xcrun stapler staple "$pkg"
  fi
fi

(cd "$out" && shasum -a 256 "$(basename "$pkg")" > "$(basename "$pkg").sha256")
ls -la "$pkg"
