#!/bin/bash
# Builds the Windows and Linux releases and makes the zips and tarballs in dist/.
# Linux builds use cargo-zigbuild so they run on glibc 2.31 and newer (Ubuntu 20.04+, Debian 11+,
# Raspberry Pi OS Bullseye+). Set SKIP_LINUX=1 to make only the Windows and source zips.
# Usage: scripts/package.sh   (run from the project folder)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VER=$(grep -m1 '^version' "$ROOT/Cargo.toml" | cut -d'"' -f2)
WIN_TARGET_DIR=${WIN_TARGET_DIR:-/home/user/target-rrwin}
OUT=${OUT:-$ROOT/dist}
mkdir -p "$OUT"
CARGO_TARGET_DIR=$WIN_TARGET_DIR cargo build --release --target x86_64-pc-windows-gnu --manifest-path "$ROOT/Cargo.toml"
STAGE=$(mktemp -d)
APP="$STAGE/RemoteRust-$VER-windows-x64"
mkdir -p "$APP/licenses"
cp "$WIN_TARGET_DIR/x86_64-pc-windows-gnu/release/remoterust.exe" "$APP/RemoteRust.exe"
x86_64-w64-mingw32-strip "$APP/RemoteRust.exe" || true
cp "$ROOT/README.md" "$APP/README.md"
# The Cloudflare relay for connect by ID (deployed once by the person with wrangler).
cp -a "$ROOT/relay" "$APP/relay"
cp "$ROOT"/assets/fonts/*.txt "$APP/licenses/"
rm -f "$OUT/RemoteRust-$VER-windows-x64.zip"
(cd "$STAGE" && zip -qr "$OUT/RemoteRust-$VER-windows-x64.zip" "RemoteRust-$VER-windows-x64")
if [ -z "${SKIP_LINUX:-}" ]; then
  LIN_TARGET_DIR=${LIN_TARGET_DIR:-/home/user/target-rrlin}
  for pair in "x86_64-unknown-linux-gnu:x64" "aarch64-unknown-linux-gnu:arm64"; do
    T=${pair%%:*}; A=${pair##*:}
    # zig needs a normal working folder, so build from the temp dir.
    (cd "$STAGE" && CARGO_TARGET_DIR=$LIN_TARGET_DIR cargo zigbuild --release --target "$T.2.31" --manifest-path "$ROOT/Cargo.toml")
    L="$STAGE/RemoteRust-$VER-linux-$A"
    mkdir -p "$L/licenses"
    cp "$LIN_TARGET_DIR/$T/release/remoterust" "$L/remoterust"
    cp "$ROOT/assets/icon/remoterust-256.png" "$L/remoterust.png"
    cp "$ROOT/assets/linux/remoterust.desktop" "$ROOT/assets/linux/install.sh" "$L/"
    chmod +x "$L/remoterust" "$L/install.sh"
    cp "$ROOT/README.md" "$L/README.md"
    cp -a "$ROOT/relay" "$L/relay"
    cp "$ROOT"/assets/fonts/*.txt "$L/licenses/"
    rm -f "$OUT/RemoteRust-$VER-linux-$A.tar.gz"
    (cd "$STAGE" && tar -czf "$OUT/RemoteRust-$VER-linux-$A.tar.gz" "RemoteRust-$VER-linux-$A")
  done
fi
SRC="$STAGE/RemoteRust-$VER-source"
mkdir -p "$SRC"
for f in Cargo.toml Cargo.lock build.rs README.md .gitignore src assets scripts relay android .github; do
  [ -e "$ROOT/$f" ] && cp -a "$ROOT/$f" "$SRC/"
done
rm -f "$OUT/RemoteRust-$VER-source.zip"
(cd "$STAGE" && zip -qr "$OUT/RemoteRust-$VER-source.zip" "RemoteRust-$VER-source")
rm -rf "$STAGE"
ls -la "$OUT"
