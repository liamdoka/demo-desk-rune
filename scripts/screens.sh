#!/bin/sh
# Render every scene headlessly: one PNG + one element tree per scene.
#
#   scripts/screens.sh [OUT_DIR]
#
# Uses an isolated data root so a run never touches the real library.
set -eu

OUT=${1:-out}
BIN=${BIN:-target/debug/demo-desk}

if [ ! -x "$BIN" ]; then
    cargo build
fi

mkdir -p "$OUT/trees" "$OUT/dirs"

SCENES=$("$BIN" --list-scenes 2>/dev/null || true)
if [ -z "$SCENES" ]; then
    SCENES="empty library sheet sheet-empty chords console-armed console-review details theme-swatches"
fi

for scene in $SCENES; do
    case "$scene" in
        *" "*) continue ;;
    esac
    printf '  %s\n' "$scene"
    RUNE_DIRS_ROOT="$OUT/dirs" "$BIN" \
        --theme dark --scale 2 --size 1180x760 --settle \
        --scene "$scene" \
        --snap "$OUT/$scene.png" \
        --tree "$OUT/trees/$scene.json" \
        >/dev/null 2>&1 || printf '    (scene %s failed)\n' "$scene"
done

printf 'wrote %s\n' "$OUT"
