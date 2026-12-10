#!/usr/bin/env bash
# Assemble dist/Findside.app around the compiled binary and sign it.
#
# TCC keys permissions to a bundle identity, so Speech only works when the
# binary runs from inside this bundle. PROFILE=debug builds a debug binary.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROFILE="${PROFILE:-release}"
IDENTITY="${CODESIGN_IDENTITY:--}"
BUNDLE_ID="io.github.raythrp.findside"
APP="$ROOT/dist/Findside.app"

case "$PROFILE" in
	release)
		cargo build --release --manifest-path "$ROOT/Cargo.toml"
		BIN="$ROOT/target/release/findside"
		;;
	debug)
		cargo build --manifest-path "$ROOT/Cargo.toml"
		BIN="$ROOT/target/debug/findside"
		;;
	*)
		echo "error: PROFILE must be 'release' or 'debug'" >&2
		exit 1
		;;
esac

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

# The GUI is the bundle's main executable; the CLI stays alongside it as the
# engine. Different names avoid a collision on case-insensitive volumes.
swift build --package-path "$ROOT/gui" -c "$PROFILE"
cp "$ROOT/gui/.build/$PROFILE/FindsideApp" "$APP/Contents/MacOS/FindsideApp"
cp "$BIN" "$APP/Contents/MacOS/findside"
# The app runs this copy as `findside-engine serve`, so its process name does
# not read as a second Findside. The `findside` CLI stays for terminal use.
cp "$BIN" "$APP/Contents/MacOS/findside-engine"
cp "$ROOT/resources/Info.plist" "$APP/Contents/Info.plist"
cp "$ROOT/resources/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"
printf 'APPL????' >"$APP/Contents/PkgInfo"

# Release identity for trusted-beta + crash + diagnostic reports.
VERSION="${FINDSIDE_VERSION:-0.1.0}"
BUILD="${FINDSIDE_BUILD:-1}"
COMMIT="${FINDSIDE_COMMIT:-$(git -C "$ROOT" rev-parse --short=12 HEAD 2>/dev/null || echo unknown)}"
PLIST="$APP/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$VERSION" "$PLIST"
plutil -replace CFBundleVersion -string "$BUILD" "$PLIST"
plutil -replace FindsideCommit -string "$COMMIT" "$PLIST"

# Ad-hoc by default. A stable CODESIGN_IDENTITY keeps TCC grants across rebuilds.
codesign --force --sign "$IDENTITY" --identifier "$BUNDLE_ID.cli" "$APP/Contents/MacOS/findside"
codesign --force --sign "$IDENTITY" --identifier "$BUNDLE_ID.cli" "$APP/Contents/MacOS/findside-engine"
codesign --force --sign "$IDENTITY" "$APP"
codesign --verify --strict "$APP"

echo "bundle: $APP"
codesign -dvv "$APP" 2>&1 | grep -E 'Identifier|Signature|TeamIdentifier|CDHash' || true
