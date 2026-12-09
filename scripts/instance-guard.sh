#!/bin/sh
# Headless proof of the #57 instance guard.
#
# Holds the songs-directory lock the way a running app does, launches the app against that same
# root, and checks that the second launch refuses before its launch sweep can touch a live take.
# Then releases the lock and checks that the next launch is accepted. No window or microphone is
# opened, so this runs in CI and on a developer machine.
#
#   scripts/instance-guard.sh
#
# Set BIN to use an existing binary; otherwise this builds with the current Cargo settings.
set -eu

if [ -z "${BIN:-}" ]; then
    cargo build --locked
    BIN=${CARGO_TARGET_DIR:-target}/debug/demo-desk
fi
if [ ! -x "$BIN" ]; then
    printf 'instance-guard: no executable at %s\n' "$BIN" >&2
    exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
    printf 'instance-guard: python3 is required to hold the lock\n' >&2
    exit 1
fi

root=$(mktemp -d "${TMPDIR:-/tmp}/demo-desk-instance.XXXXXX")
holder=
trap 'kill ${holder:-} 2>/dev/null || true; rm -rf "$root"' EXIT
unset RUNE_PREFS_DIR

# RUNE_DIRS_ROOT/data/<bundle id>/Songs is the production songs root under an isolated base.
songs="$root/data/liamdoka.demo-desk/Songs"
part="$songs/CE7715B4-5100-4A05-B5A0-DE57FA4BD554/.part/recording.part"
mkdir -p "$(dirname "$part")"
printf 'active take\n' >"$part"

ready="$root/held"
release="$root/release"
python3 - "$songs/.demo-desk.lock" "$ready" "$release" <<'PY' &
import fcntl, os, sys, time

lock, ready, release = sys.argv[1:4]
with open(lock, "a+b") as file:
    fcntl.flock(file, fcntl.LOCK_EX)
    open(ready, "w").close()
    while not os.path.exists(release):
        time.sleep(0.05)
PY
holder=$!

tries=0
while [ ! -f "$ready" ] && [ "$tries" -lt 100 ]; do
    tries=$((tries + 1))
    sleep 0.05
done
if [ ! -f "$ready" ]; then
    printf 'instance-guard: the lock holder did not start\n' >&2
    exit 1
fi

if RUNE_DIRS_ROOT="$root" "$BIN" --list-scenes >"$root/second.out" 2>"$root/second.err"; then
    printf 'instance-guard: a second launch claimed an owned songs directory\n' >&2
    exit 1
fi
if ! grep -q 'songs directory is in use' "$root/second.err"; then
    printf 'instance-guard: second launch failed for the wrong reason\n' >&2
    cat "$root/second.err" >&2
    exit 1
fi
if [ ! -f "$part" ]; then
    printf 'instance-guard: the refused launch deleted an active recording\n' >&2
    exit 1
fi

touch "$release"
wait "$holder"
holder=

if ! RUNE_DIRS_ROOT="$root" "$BIN" --list-scenes >"$root/third.out" 2>"$root/third.err"; then
    printf 'instance-guard: the launch after release was refused\n' >&2
    cat "$root/third.err" >&2
    exit 1
fi
if ! grep -q '^empty$' "$root/third.out"; then
    printf 'instance-guard: the accepted launch did not list scenes\n' >&2
    cat "$root/third.out" >&2
    exit 1
fi

printf 'instance-guard: refused the second launch and kept the active recording\n'
