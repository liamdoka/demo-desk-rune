#!/bin/sh
# The scripted journey, end to end, through Rune's headless `--script` runner.
#
#   scripts/journey.sh [OUT_DIR]
#
# Creates a song, types lyrics, adds a section and a chord, records two seconds from the fake
# microphone, trims, saves a version and exports .txt — then asserts the exported file.
#
# Built with `--no-default-features` on purpose: U05's native capture is for a real window and a
# real microphone; headless runs use U04's recorder, which the fake microphone drives.
#
# Archive is the one step a static script cannot press: its key carries the new song's UUID.
# `src/journey.rs` runs the same journey (plus rename and archive) as a normal `cargo test`.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

mkdir -p "${1:-out}"
OUT=$(CDPATH= cd -- "${1:-out}" && pwd)
TREE="$OUT/journey"
LYRICS="$OUT/journey-lyrics.txt"
BIN="$ROOT/target/debug/demo-desk"

mkdir -p "$TREE"
rm -f "$LYRICS"

cargo build --no-default-features

# The script's relative export path lands beside this run's artefacts, never in the repo root.
(
    cd "$OUT"
    RUNE_DIRS_ROOT="$TREE/dirs" "$BIN" \
        --theme dark --scale 2 --size 1180x760 --scene empty \
        --script "$ROOT/tests/scripts/journey.json" \
        --tree-at mark:exported --tree "$TREE/exported.json" \
        --snap "$TREE/exported.png" \
        >"$TREE/run.log" 2>&1
)

if [ ! -s "$LYRICS" ]; then
    printf 'journey: %s was not written\n' "$LYRICS" >&2
    tail -20 "$TREE/run.log" >&2 || true
    exit 1
fi

grep -q '^\[Verse 1\]$' "$LYRICS"
grep -q 'Half light, half gone' "$LYRICS"
grep -q '^\[Verse 2\]$' "$LYRICS"
printf 'journey ok: %s\n' "$LYRICS"
