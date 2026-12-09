#!/bin/sh
# Build the macOS app bundle.
#
#   scripts/release-mac.sh --local     host-arch build, signed for this Mac (sandbox + mic), no notarization
#   scripts/release-mac.sh --dry-run   universal build, staged unsigned in a temp dir, prints the release commands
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

case "$MODE" in
    local) IDENTITY_PREFIX="Apple Development:" ;;
    release) IDENTITY_PREFIX="Developer ID Application:" ;;
    *) IDENTITY_PREFIX="" ;;
esac

# Read the keychain once per signing invocation; the helpers below only transform this snapshot.
IDENTITIES_RAW=""
case "$MODE" in
    local | release)
        IDENTITIES_RAW=$(security find-identity -v -p codesigning 2>/dev/null || true)
        ;;
esac

# One record per identity: hash, two spaces, display name. The display name is quoted in
# `security find-identity` output, e.g.
#   1) ABC123 "Apple Development: Name (TEAMID)"
codesigning_records() {
    printf '%s\n' "$IDENTITIES_RAW" \
        | sed -n 's/^[[:space:]]*[0-9][0-9]*) \([0-9A-Fa-f][0-9A-Fa-f]*\) "\(.*\)"[[:space:]]*$/\1  \2/p'
}

codesigning_identities() {
    codesigning_records | sed 's/^[0-9A-Fa-f][0-9A-Fa-f]*  //'
}

identity_name_for_hash() {
    codesigning_records | sed -n "s/^$1  //p"
}

identity_failure() {
    printf 'error: %s\n' "$1" >&2
    printf '  expected identity prefix: %s\n' "$IDENTITY_PREFIX" >&2
    CANDIDATES=$(codesigning_records || true)
    if [ -n "$CANDIDATES" ]; then
        printf '  codesigning identities on this Mac (hash  name):\n' >&2
        printf '%s\n' "$CANDIDATES" | sed 's/^/    /' >&2
    else
        printf '  no codesigning identities found (security find-identity -v -p codesigning)\n' >&2
    fi
    exit 1
}

require_identity_prefix() {
    case "$IDENT" in
        "$IDENTITY_PREFIX"*) ;;
        *)
            identity_failure "IDENT does not have the ${IDENTITY_PREFIX%:} prefix: $IDENT"
            ;;
    esac
}

# IDENT may be a full display name or an exact certificate hash. Either form must resolve to
# exactly one installed valid identity whose display name carries the mode's prefix.
require_identity() {
    case "$IDENT" in
        *[!0-9A-Fa-f]*)
            require_identity_prefix
            MATCHES=$(codesigning_identities | grep -F -x -e "$IDENT" || true)
            COUNT=$(printf '%s\n' "$MATCHES" | grep -c . || true)
            if [ "$COUNT" -eq 0 ]; then
                identity_failure "IDENT is not an installed codesigning identity: $IDENT"
            elif [ "$COUNT" -gt 1 ]; then
                identity_failure "IDENT matches $COUNT installed identities; use the certificate hash instead: $IDENT"
            fi
            ;;
        *)
            HASH=$(printf '%s' "$IDENT" | tr '[:lower:]' '[:upper:]')
            CERT_NAME=$(identity_name_for_hash "$HASH")
            if [ -z "$CERT_NAME" ]; then
                identity_failure "IDENT is not an installed codesigning identity: $IDENT"
            fi
            case "$CERT_NAME" in
                "$IDENTITY_PREFIX"*) ;;
                *) identity_failure "IDENT ($CERT_NAME) does not have the ${IDENTITY_PREFIX%:} prefix" ;;
            esac
            ;;
    esac
}

if [ "$MODE" = "release" ]; then
    if [ -z "${IDENT:-}" ]; then
        printf 'set IDENT to your Developer ID Application identity (or use --local)\n' >&2
        exit 1
    fi
    require_identity
    if [ -z "${AC_PROFILE:-}" ]; then
        printf 'set AC_PROFILE to your notarytool keychain profile (or use --local)\n' >&2
        exit 1
    fi
fi

# Local requires exactly one Apple Development identity. No candidate and several candidates are
# both errors: ad-hoc signing breaks sandbox/TCC, and picking the first can use the wrong team.
if [ "$MODE" = "local" ]; then
    if [ -n "${IDENT:-}" ]; then
        require_identity
    else
        MATCHES=$(codesigning_identities \
            | awk -v prefix="$IDENTITY_PREFIX" 'index($0, prefix) == 1')
        COUNT=$(printf '%s\n' "$MATCHES" | grep -c . || true)
        if [ "$COUNT" -eq 0 ]; then
            identity_failure "no Apple Development identity found"
        elif [ "$COUNT" -eq 1 ]; then
            IDENT=$MATCHES
        else
            identity_failure "found $COUNT Apple Development identities; set IDENT to the one to use"
        fi
    fi
fi

scripts/check-pins.sh Cargo.toml

STAGE=
cleanup() {
    if [ -n "$STAGE" ]; then
        rm -rf "$STAGE"
    fi
}
trap cleanup 0

# Build. Local keeps one architecture so the loop stays fast; release is universal so the bundle
# runs on Intel and Apple Silicon. `tooling` keeps --snap/--tree/--script in the shipped binary.
# A dry run stages into a temporary directory and never writes to dist/.
if [ "$MODE" = "local" ]; then
    cargo build --release --locked --features tooling,native-file-dialog
    BIN="target/release/$EXE"
else
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        rustup target add "$target" >/dev/null 2>&1 || true
        cargo build --release --locked --target "$target" --features tooling,native-file-dialog
    done
    if [ "$MODE" = "dry" ]; then
        STAGE=$(mktemp -d "${TMPDIR:-/tmp}/demo-desk-dry.XXXXXX")
        OUT="$STAGE"
    else
        rm -rf dist
        mkdir -p dist
        OUT="dist"
    fi
    lipo -create -output "$OUT/$EXE" \
        "target/aarch64-apple-darwin/release/$EXE" \
        "target/x86_64-apple-darwin/release/$EXE"
    BIN="$OUT/$EXE"
    lipo -info "$BIN"
fi

# The bundle that a real run leaves behind; the dry run prints these paths but stages elsewhere.
FINAL_APP="dist/$NAME.app"
if [ "$MODE" = "dry" ]; then
    APP="$STAGE/$NAME.app"
else
    APP="$FINAL_APP"
fi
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
    printf 'dry run: staged %s in a temporary directory (unsigned); dist/ was not touched\n' "$NAME.app"
    printf '  arch:     %s\n' "$(lipo -archs "$APP/Contents/MacOS/$EXE" 2>/dev/null || echo host)"
    printf '  version:  %s (%s), min macOS 14.0\n' "$VERSION" "$BUILD"
    printf '  would stage: %s\n' "$FINAL_APP"
    printf '  would sign: codesign --force --options runtime --timestamp --entitlements scripts/DemoDesk.entitlements --sign "$IDENT" "%s"\n' "$FINAL_APP"
    printf '  would zip:  ditto -c -k --keepParent "%s" dist/demo-desk.zip\n' "$FINAL_APP"
    printf '  would notarize: xcrun notarytool submit dist/demo-desk.zip --keychain-profile "$AC_PROFILE" --wait\n'
    printf '  would staple:   xcrun stapler staple "%s"\n' "$FINAL_APP"
    printf '  would assess:   spctl -a -vvv -t exec "%s"\n' "$FINAL_APP"
    exit 0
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

ditto -c -k --keepParent "$APP" "dist/demo-desk.zip"
xcrun notarytool submit "dist/demo-desk.zip" \
    --keychain-profile "$AC_PROFILE" --wait
xcrun stapler staple "$APP"
spctl -a -vvv -t exec "$APP"

printf 'release: %s (universal, signed, notarized)\n' "$APP"
