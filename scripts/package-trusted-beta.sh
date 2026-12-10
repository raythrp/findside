#!/usr/bin/env bash
# Build + package an unnotarized app for trusted testers. No paid services.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${FINDSIDE_VERSION:-0.1.0}"
BUILD="${FINDSIDE_BUILD:-1}"
ARCH="$(uname -m)"
OUT_DIR="${OUTPUT_DIR:-$ROOT/dist}"
OUT="$OUT_DIR/Findside-$VERSION-$BUILD-trusted-macos-$ARCH.zip"

export FINDSIDE_VERSION="$VERSION"
export FINDSIDE_BUILD="$BUILD"
FINDSIDE_COMMIT="${FINDSIDE_COMMIT:-$(git -C "$ROOT" rev-parse --short=12 HEAD 2>/dev/null || echo unknown)}"
export FINDSIDE_COMMIT

# Trusted testing may use ad-hoc or an existing stable identity. Notarization
# is intentionally not required. With ad-hoc, testers need explicit approval.
if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
	make -C "$ROOT" bundle
fi

mkdir -p "$OUT_DIR"
rm -f "$OUT"
# Keep the ZIP portable: avoid AppleDouble/xattr entries that command-line
# `unzip` turns into `._*` files, which make the sealed app fail verification.
ditto -c -k --keepParent --norsrc --noextattr "$ROOT/dist/Findside.app" "$OUT"
codesign --verify --deep --strict "$ROOT/dist/Findside.app"

echo "package: $OUT"
echo "version: $VERSION ($BUILD)"
echo "commit: $FINDSIDE_COMMIT"
echo "architecture: $ARCH"
echo "signing: ${CODESIGN_IDENTITY:-ad-hoc}; notarization intentionally omitted"
