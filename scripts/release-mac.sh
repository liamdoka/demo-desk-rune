#!/bin/sh
# Build the macOS app bundle.
#
#   scripts/release-mac.sh --local     host-arch build, signed for this Mac (sandbox + mic), no notarization
#   scripts/release-mac.sh --dry-run   universal build, staged unsigned, prints the release commands
#   scripts/release-mac.sh             universal build, Developer ID signed and notarized
#
# `--local` is the day-to-day path: it signs with your Apple Development identity (or IDENT if set),
# applies the sandbox/mic entitlements, and leaves the app ready to `open`.
#
# Real release environment:
#   IDENT       Developer ID Application identity, e.g. "Developer ID Application: Name (TEAMID)"
#   AC_PROFILE  notarytool keychain profile (xcrun notarytool store-credentials AC_NOTARY ...)
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

NAME="Demo Desk"
EXE="demo-desk"
VERSION="${VERSION:-1.0.0}"
BUILD="${BUILD:-1}"

MODE="release"
case "${1:-}" in
    --local) MODE="local" ;;
    --dry-run) MODE="dry" ;;
    --help | -h)
        sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'
        exit 0
        ;;
    "") ;;
    *)
        printf 'unknown option: %s (try --help)\n' "$1" >&2
        exit 2
        ;;
esac

if [ "$MODE" = "release" ]; then
    if [ -z "${IDENT:-}" ]; then
        printf 'set IDENT to your Developer ID Application identity (or use --local)\n' >&2
        exit 1
    fi
    if [ -z "${AC_PROFILE:-}" ]; then
        printf 'set AC_PROFILE to your notarytool keychain profile (or use --local)\n' >&2
        exit 1
    fi
fi

scripts/check-pins.sh Cargo.toml

# Build. Local keeps one architecture so the loop stays fast; release is universal so the bundle
# runs on Intel and Apple Silicon. `tooling` keeps --snap/--tree/--script in the shipped binary.
if [ "$MODE" = "local" ]; then
    cargo build --release --locked --features tooling,native-file-dialog
    BIN="target/release/$EXE"
else
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        rustup target add "$target" >/dev/null 2>&1 || true
        cargo build --release --locked --target "$target" --features tooling,native-file-dialog
    done
    rm -rf dist
    mkdir -p dist
    lipo -create -output "dist/$EXE" \
        "target/aarch64-apple-darwin/release/$EXE" \
        "target/x86_64-apple-darwin/release/$EXE"
    BIN="dist/$EXE"
    lipo -info "$BIN"
fi

APP="dist/$NAME.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/$EXE"
if [ -f assets/AppIcon.icns ]; then
    cp assets/AppIcon.icns "$APP/Contents/Resources/icon.icns"
fi

python3 scripts/info_plist.py --output "$APP/Contents/Info.plist" \
    --version "$VERSION" --build "$BUILD" --executable "$EXE"
plutil -lint "$APP/Contents/Info.plist" >/dev/null
plutil -lint scripts/DemoDesk.entitlements >/dev/null

if [ "$MODE" = "dry" ]; then
    printf 'dry run: bundled %s (unsigned)\n' "$APP"
    printf '  arch:     %s\n' "$(lipo -archs "$APP/Contents/MacOS/$EXE" 2>/dev/null || echo host)"
    printf '  version:  %s (%s), min macOS 14.0\n' "$VERSION" "$BUILD"
    printf '  would sign: codesign --force --options runtime --timestamp --entitlements scripts/DemoDesk.entitlements --sign "$IDENT" "%s"\n' "$APP"
    printf '  would zip:  ditto -c -k --keepParent "%s" dist/demo-desk.zip\n' "$APP"
    printf '  would notarize: xcrun notarytool submit dist/demo-desk.zip --keychain-profile "$AC_PROFILE" --wait\n'
    printf '  would staple:   xcrun stapler staple "%s"\n' "$APP"
    printf '  would assess:   spctl -a -vvv -t exec "%s"\n' "$APP"
    exit 0
fi

# Local signing defaults to the first Apple Development identity: enough for sandbox + TCC on this
# Mac, and stable across rebuilds while the certificate stays the same.
if [ "$MODE" = "local" ] && [ -z "${IDENT:-}" ]; then
    IDENT=$(security find-identity -v -p codesigning 2>/dev/null \
        | sed -n 's/.*"\(Apple Development: [^"]*\)"/\1/p' | head -1)
    if [ -z "$IDENT" ]; then
        IDENT="-"
        printf 'note: no Apple Development identity found; signing ad hoc (TCC may re-prompt)\n' >&2
    fi
fi

if [ "$MODE" = "local" ]; then
    codesign --force --options runtime --timestamp=none \
        --entitlements scripts/DemoDesk.entitlements --sign "$IDENT" "$APP"
else
    codesign --force --options runtime --timestamp \
        --entitlements scripts/DemoDesk.entitlements --sign "$IDENT" "$APP"
fi
codesign --verify --deep --strict --verbose=2 "$APP" 2>/dev/null
codesign -d --entitlements - "$APP" 2>&1 | grep -q 'com.apple.security.device.audio-input'

if [ "$MODE" = "local" ]; then
    printf 'local: %s\n' "$APP"
    printf '  signed: %s\n' "$IDENT"
    printf '  sandbox + audio-input entitlements applied\n'
    printf '  open with: open "%s"\n' "$APP"
    exit 0
fi

ZIP=(ditto -c -k --keepParent "$APP" "dist/demo-desk.zip")
NOTARY=(xcrun notarytool submit "dist/demo-desk.zip" \
    --keychain-profile "$AC_PROFILE" --wait)
STAPLE=(xcrun stapler staple "$APP")
GATE=(spctl -a -vvv -t exec "$APP")

"${ZIP[@]}"
"${NOTARY[@]}"
"${STAPLE[@]}"
"${GATE[@]}"

printf 'release: %s (universal, signed, notarized)\n' "$APP"
