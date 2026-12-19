#!/usr/bin/env bash
# Makes dist/RemoteRust-<version>-macos.dmg from the two release builds (run on a Mac).
# The app is signed ad hoc only (no paid Apple developer account), so the first time
# people open it with right-click > Open.
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
APP=dist/RemoteRust.app
rm -rf "$APP" dist/dmg && mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" dist/dmg

lipo -create -output "$APP/Contents/MacOS/RemoteRust" \
  target/aarch64-apple-darwin/release/remoterust target/x86_64-apple-darwin/release/remoterust

# Icon: every size macOS wants, from the 512 px logo.
ICONSET=dist/RemoteRust.iconset
rm -rf "$ICONSET" && mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon/remoterust-512.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2)); [ $d -le 512 ] && sips -z $d $d assets/icon/remoterust-512.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
cp assets/icon/remoterust-512.png "$ICONSET/icon_256x256@2x.png"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/RemoteRust.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>RemoteRust</string>
  <key>CFBundleDisplayName</key><string>RemoteRust</string>
  <key>CFBundleIdentifier</key><string>app.remoterust</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleExecutable</key><string>RemoteRust</string>
  <key>CFBundleIconFile</key><string>RemoteRust</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>RemoteRust finds your other PCs on this Wi-Fi.</string>
</dict></plist>
PLIST

codesign --force --deep --sign - "$APP"
cp -R "$APP" dist/dmg/
ln -s /Applications dist/dmg/Applications
hdiutil create -volname "RemoteRust" -srcfolder dist/dmg -ov -format UDZO "dist/RemoteRust-${VERSION}-macos.dmg"
rm -rf dist/dmg "$ICONSET"
echo "made dist/RemoteRust-${VERSION}-macos.dmg"
