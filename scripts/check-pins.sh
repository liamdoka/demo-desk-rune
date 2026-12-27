#!/bin/sh
# Fail when the Rune pin is not identical on every Rune dependency.
#
# `rune` and `rune-kit` come from the same git repository and must carry the same URL and rev,
# or the build silently mixes two copies of the stack.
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

if [ "$ENTRIES" -lt 2 ]; then
    printf 'FAIL: expected rune and rune-kit entries, found %s\n' "$ENTRIES"
    exit 1
fi
