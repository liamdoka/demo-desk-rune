# U15 — Integration, accessibility, performance, release

**Size** L · **Depends** all · **Owns** `scripts/release-mac.sh`, `scripts/screens.sh` (baselines), `scripts/pixel_diff.py`, `docs/`, cross-cutting fixes

The unit that turns a set of green modules into a shippable app. Runs alone in the final wave.

## 1. Integration

- Full scripted journey on a temp root: create song → type lyrics → add chord → add section → save → record 2 s
  (fake mic) → review → save version → export `.txt` → rename → archive → relaunch restores selection.
- Migration dry run: copy the real `DemoDeskV2.store` to a temp root, import, open every song, compare section and
  take counts against the source, verify the source checksum is unchanged, run the import again (no-op).
- Verify the retired features are absent (no block reorder, no queue, no active-take radio).

## 2. Accessibility

- Every interactive element has role + label; decorative chips/rules are `a11y_hidden`.
- Take rows read as "Chorus (take 3), 0:42, main"; the meter exposes a live range value; trim handles are
  adjustable with 0.5 s steps; the waveform has a summary label.
- Live regions announce: recording started/stopped, take saved, save failed, library empty.
- Keyboard-only pass: reach and operate every control, including the chord lane (select, nudge, edit, delete) and
  trim handles.
- `rt.accessibility_tree()` assertions for the four most important surfaces.

## 3. Performance

- `RUNE_COMMIT_BUDGET_MS=8` during development; `cargo fmt --check` and clippy clean.
- Budgets to record (not hard-fail until measured twice): typing latency on a 2 000-line sheet, live recording with
  meter + waveform (no view commits per audio frame), library with 500 songs, cold start to first frame with a
  50-song library.
- Confirm idle CPU is ~0: no `wake_after` loop when nothing is recording or playing.
- Cache bounds: waveform sidecars, decoded images, theme kits.

## 4. Release

Implement `scripts/release-mac.sh` per `05-verification-and-release.md`:

- universal build (`aarch64` + `x86_64`) with `--features tooling,native-file-dialog`
- hand-written `Info.plist` (real `CFBundleVersion`, mic usage string, category, min OS)
- entitlements: sandbox, `device.audio-input`, `files.user-selected.read-write`
- `codesign --options runtime --timestamp`, `codesign --verify --strict`
- `ditto` zip → `notarytool submit --wait` → `stapler staple` → `spctl -a -vvv`
- a `--dry-run` mode that builds and signs locally without notarizing, for CI

## 5. Docs

- `docs/parity-deviations.md` final: six deliberate fixes, text-scale deviation, native-control deviation, blank-line
  deviation, device-picker status, and anything units reported.
- `docs/data-format.md`: `song.json` schema, sidecars, `.part` lifecycle, migration behaviour, and an explicit "the
  SwiftData store is never modified/deleted" statement.
- `docs/running.md`: toolchain, pin, scenes, scripts, release.

## 6. Acceptance

- Clean user account: install the signed build, TCC prompt shows our copy, record works, migration imports, quit
  mid-record leaves no `.part` after relaunch.
- Full scene suite + `pixel_diff` within tolerance.
- `spctl` reports Notarized Developer ID; `codesign -d --entitlements -` shows the three entitlements.
- Parity doc reviewed by the human.
- Tag `v1.0.0-rune`; keep the Swift app's final build archived alongside.

## Notes

- If Rune's dev pin has moved during the port, do **not** bump here. Release on the pinned rev; schedule the bump as
  its own task.
- Keep the old Swift build available for at least one release cycle as a fallback.
