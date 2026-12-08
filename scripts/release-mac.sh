#!/bin/sh
# Release build for macOS: universal, signed, sandboxed, notarized.
#
# U15 owns this. Rune has no release bundler of its own; `scripts/mac-app` in the Rune repo is a
# dev installer that signs ad hoc and cannot be notarized.
#
# Required environment:
#   IDENT   Developer ID Application identity, e.g. "Developer ID Application: Name (TEAMID)"
#   AC_PROFILE  notarytool keychain profile (omit for --dry-run)
#
# Usage: scripts/release-mac.sh [--dry-run]
set -eu

NAME="Demo Desk"
BUNDLE_ID="liamdoka.demo-desk"
EXE="demo-desk"
VERSION="${VERSION:-0.1.0}"
BUILD="${BUILD:-1}"
DRY_RUN=0
[ "${1:-}" = "--dry-run" ] && DRY_RUN=1

if [ "$DRY_RUN" -eq 0 ] && [ -z "${IDENT:-}" ]; then
    printf 'set IDENT to your Developer ID Application identity\n' >&2
    exit 1
fi

scripts/check-pins.sh Cargo.toml

for target in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target add "$target" >/dev/null 2>&1 || true
    cargo build --release --locked --target "$target" --features tooling,native-file-dialog
done

rm -rf dist
mkdir -p dist
lipo -create -output "dist/$EXE" \
    "target/aarch64-apple-darwin/release/$EXE" \
    "target/x86_64-apple-darwin/release/$EXE"

APP="dist/$NAME.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "dist/$EXE" "$APP/Contents/MacOS/$EXE"
[ -f assets/AppIcon.icns ] && cp assets/AppIcon.icns "$APP/Contents/Resources/icon.icns" || true

# TODO(U15): generate Info.plist (CFBundleVersion, NSMicrophoneUsageDescription,
# LSMinimumSystemVersion=14.0, LSApplicationCategoryType=public.app-category.music) and
# scripts/DemoDesk.entitlements (sandbox, device.audio-input, user-selected read-write).
printf 'release-mac: plist/entitlements generation lands with U15\n' >&2

if [ "$DRY_RUN" -eq 1 ]; then
    printf 'dry run: built %s (unsigned)\n' "$APP"
    exit 0
fi

codesign --force --options runtime --timestamp \
    --entitlements scripts/DemoDesk.entitlements --sign "$IDENT" "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"
ditto -c -k --keepParent "$APP" dist/demo-desk.zip
xcrun notarytool submit dist/demo-desk.zip --keychain-profile "${AC_PROFILE:?set AC_PROFILE}" --wait
xcrun stapler staple "$APP"
spctl -a -vvv -t exec "$APP"
