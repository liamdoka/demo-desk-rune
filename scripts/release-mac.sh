#!/bin/sh
# Release build for macOS: universal, signed, sandboxed, notarized.
#
# U15 owns this. Rune has no release bundler of its own; `scripts/mac-app` in the Rune repo is a
# dev installer that signs ad hoc, writes a fixed 0.0.1 and cannot be notarized.
#
# Required environment for a real release:
#   IDENT       Developer ID Application identity, e.g. "Developer ID Application: Name (TEAMID)"
#   AC_PROFILE  notarytool keychain profile (xcrun notarytool store-credentials AC_NOTARY ...)
#
# Usage: scripts/release-mac.sh [--dry-run]
#   --dry-run  builds, stages and prints the signing/notarizing commands, but signs nothing and
#              never talks to Apple. This is the CI path.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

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
if [ "$DRY_RUN" -eq 0 ] && [ -z "${AC_PROFILE:-}" ]; then
    printf 'set AC_PROFILE to your notarytool keychain profile\n' >&2
    exit 1
fi
# The dry run prints the real command shapes without credentials.
IDENT="${IDENT:-Developer ID Application: Your Name (TEAMID)}"
AC_PROFILE="${AC_PROFILE:-AC_NOTARY}"

scripts/check-pins.sh Cargo.toml

# Universal build. `tooling` keeps --snap/--tree/--script available in the shipped binary so the
# release can be smoke-tested with the same scene suite as the development build.
for target in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target add "$target" >/dev/null 2>&1 || true
    cargo build --release --locked --target "$target" \
        --features tooling,native-file-dialog
done

rm -rf dist
mkdir -p dist
lipo -create -output "dist/$EXE" \
    "target/aarch64-apple-darwin/release/$EXE" \
    "target/x86_64-apple-darwin/release/$EXE"
lipo -info "dist/$EXE"

APP="dist/$NAME.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "dist/$EXE" "$APP/Contents/MacOS/$EXE"
if [ -f assets/AppIcon.icns ]; then
    cp assets/AppIcon.icns "$APP/Contents/Resources/icon.icns"
fi

python3 scripts/info_plist.py --output "$APP/Contents/Info.plist" \
    --version "$VERSION" --build "$BUILD" --executable "$EXE"
plutil -lint "$APP/Contents/Info.plist"
plutil -lint scripts/DemoDesk.entitlements

SIGN=(codesign --force --options runtime --timestamp \
    --entitlements scripts/DemoDesk.entitlements --sign "$IDENT" "$APP")
ZIP=(ditto -c -k --keepParent "$APP" "dist/demo-desk.zip")
NOTARY=(xcrun notarytool submit "dist/demo-desk.zip" \
    --keychain-profile "$AC_PROFILE" --wait)
STAPLE=(xcrun stapler staple "$APP")
GATE=(spctl -a -vvv -t exec "$APP")

if [ "$DRY_RUN" -eq 1 ]; then
    printf 'dry run: bundled %s (unsigned)\n' "$APP"
    printf '  lipo:      %s\n' "$(lipo -archs "dist/$EXE" 2>/dev/null || true)"
    printf '  version:   %s (%s), min macOS 14.0\n' "$VERSION" "$BUILD"
    printf '  would sign: %s\n' "${SIGN[*]}"
    printf '  would zip:  %s\n' "${ZIP[*]}"
    printf '  would notarize: %s\n' "${NOTARY[*]}"
    printf '  would staple:   %s\n' "${STAPLE[*]}"
    printf '  would assess:   %s\n' "${GATE[*]}"
    exit 0
fi

"${SIGN[@]}"
codesign --verify --deep --strict --verbose=2 "$APP"
codesign -d --entitlements - "$APP" 2>&1 | grep -q 'com.apple.security.device.audio-input'
"${ZIP[@]}"
"${NOTARY[@]}"
"${STAPLE[@]}"
"${GATE[@]}"

printf 'release: %s (universal, signed, notarized)\n' "$APP"
