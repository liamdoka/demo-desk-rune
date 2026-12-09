#!/bin/sh
# Render every scene headlessly: one PNG + one element tree per scene.
#
#   scripts/screens.sh [OUT_DIR]
#
# Uses an isolated data root so a run never touches the real library.
set -eu

OUT=${1:-out}
if [ -z "${BIN:-}" ]; then
    cargo build --locked
    BIN=${CARGO_TARGET_DIR:-target}/debug/demo-desk
fi

mkdir -p "$OUT"
stage=$(mktemp -d "$OUT/.screens.XXXXXX")
data_parent=${RUNE_DIRS_ROOT:-$stage}
mkdir -p "$data_parent"
data=$(mktemp -d "$data_parent/screens.XXXXXX")
trap 'rm -rf "$stage" "$data"' EXIT
trap 'exit 1' HUP INT TERM
unset RUNE_PREFS_DIR

if ! scenes=$(RUNE_DIRS_ROOT="$data/list" "$BIN" --list-scenes) || [ -z "$scenes" ]; then
    printf 'screens: failed to list scenes\n' >&2
    exit 1
fi

render() {
    theme=$1
    dest=$2
    mkdir -p "$dest/trees"
    for scene in $scenes; do
        case "$scene" in
            *[!a-z0-9-]*)
                printf 'screens: invalid scene name: %s\n' "$scene" >&2
                exit 1
                ;;
        esac
        # These named scenes explicitly choose light mode; keep their existing output paths.
        case "$theme:$scene" in
            light:light|light:settings-light|light:theme-solarized) continue ;;
        esac
        printf '  %s (%s)\n' "$scene" "$theme"
        png="$dest/$scene.png"
        tree="$dest/trees/$scene.json"
        if ! RUNE_DIRS_ROOT="$data/$theme/$scene" "$BIN" \
            --theme "$theme" --scale 2 --size 1180x760 --settle \
            --scene "$scene" --snap "$png" --tree "$tree" >"$stage/render.log" 2>&1 ||
            [ ! -s "$png" ] || [ ! -s "$tree" ]; then
            printf 'screens: failed to render %s (%s)\n' "$scene" "$theme" >&2
            cat "$stage/render.log" >&2
            exit 1
        fi
    done
}

render dark "$stage"
render light "$stage/light"

mkdir -p "$OUT/trees" "$OUT/light/trees"
for dir in "" /light; do
    mv "$stage$dir"/*.png "$OUT$dir/"
    mv "$stage$dir/trees"/*.json "$OUT$dir/trees/"
done

printf 'wrote %s\n' "$OUT"
