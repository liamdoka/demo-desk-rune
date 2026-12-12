#!/bin/sh
# Fail when the Rune pin is not identical everywhere.
#
# Cargo does not inherit [patch.crates-io] from a dependency, so the `rune` dependency and every
# patch entry must carry the same rev and URL or the build silently mixes two copies.
set -eu

FILE=${1:-Cargo.toml}
REVS=$(grep -o 'rev = "[0-9a-f]\{7,\}"' "$FILE" | sed 's/.*"\(.*\)"/\1/' | sort -u)
COUNT=$(printf '%s\n' "$REVS" | grep -c . || true)

if [ "$COUNT" -ne 1 ]; then
    printf 'FAIL: expected one Rune rev in %s, found %s:\n%s\n' "$FILE" "$COUNT" "$REVS"
    exit 1
fi

REV=$(printf '%s\n' "$REVS")
ENTRIES=$(grep -c 'github.com/anomalyco/rune' "$FILE" || true)
printf 'ok: rev %s across %s entries\n' "$REV" "$ENTRIES"

if [ "$ENTRIES" -lt 7 ]; then
    printf 'FAIL: expected rune + rune-kit + 5 patch entries, found %s\n' "$ENTRIES"
    exit 1
fi
