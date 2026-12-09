# Running Demo Desk (Rune)

## Toolchain and pin

```sh
rustup toolchain install                     # reads rust-toolchain.toml: 1.99.1 + rustfmt/clippy
xcode-select --install                       # clang, Metal, codesign/notarytool
```

Rune is pre-release and pinned by **one revision**. The `rune` dependency and all nine
`[patch.crates-io]` entries in `Cargo.toml` must carry the same URL and `rev`; Cargo does not inherit
patches from a dependency. `scripts/check-pins.sh Cargo.toml` fails if they drift.

Do not bump the pin inside a feature branch: a bump is its own task (rebuild, full scene suite,
review the diff).

## Everyday commands

```sh
cargo run                                   # windowed app
cargo run -- --snap out/shell.png           # headless smoke capture
cargo test                                  # unit + headless interaction tests
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo build --release --features tooling,native-file-dialog
```

`RUNE_DIRS_ROOT` isolates the data folder; the scene and journey commands below set it. No test
writes the real library. `RUNE_TEXT_SCALE` previews the app text-scale preference in captures.

## Scenes

```sh
target/debug/demo-desk --list-scenes
RUNE_DIRS_ROOT=out/dirs target/debug/demo-desk --theme dark --scale 2 --size 1180x760 --settle \
    --scene console-review --snap out/console-review.png --tree out/console-review.json
scripts/screens.sh out                        # every scene → PNG + element tree
```

`screens.sh` renders the registered scenes in both appearances. The default captures land in `out/`
and the light counterparts in `out/light/`; scenes that explicitly select light keep their usual
paths in `out/`. The script uses fresh data roots and exits with the scene name and Rune's diagnostics
if a render fails. Set `BIN` to use an existing app binary instead of building.

`--settle` finishes springs; use `--at 2.0` for timed states. Prefer `--tree` assertions over pixels.
`tests/scripts/journey.json` is the scripted interaction contract; `--tree-at mark:NAME`
dumps the tree at a mark.

## One instance per songs directory

The app locks `<songs>/.demo-desk.lock` before Rune starts, so a second launch against the same
`RUNE_DIRS_ROOT` never runs the `.part` sweep or writes `song.json`. A windowed second launch brings
the owner forward and exits; a headless one exits nonzero with Rune's diagnostics. This is keyed by
the songs directory (not Rune's app id), so it also covers `open -n` on a bundled macOS app and does
not take over an owner that has hung. Use a different `RUNE_DIRS_ROOT` to run side by side.

```sh
scripts/instance-guard.sh                    # headless refusal + active-recording proof
```

## Scripted journey

```sh
scripts/journey.sh out
```

Builds with `--no-default-features` (headless runs use U04's recorder, not U05's native bridge),
creates a song, types lyrics, adds a section and a chord, records two seconds from the fake
microphone, trims, saves a version and exports `out/journey-lyrics.txt`, then checks its content.
`cargo test` runs the same journey (`src/journey.rs`) plus rename and archive, where a static script
cannot press the UUID-keyed archive button.

## Performance checks

```sh
cargo test --release -- --ignored --nocapture perf::tests   # typing, 1 MB paste, 50-song start
cargo test idle_poll_returns_false                           # poll is cheap and arms no wake
RUNE_COMMIT_BUDGET_MS=8 scripts/screens.sh out               # per-commit warnings
```

Numbers and the current budgets live in [`perf.md`](perf.md). `sheet-long` (50 sections × 40 lines)
is the stress scene; normal songs stay sub-millisecond per keystroke.

## Release

Run it as a real app (local, sandbox + microphone):

```sh
scripts/release-mac.sh --local        # host-arch build, signed with your Apple Development identity
open "dist/Demo Desk.app"
```

`--local` applies the sandbox and `audio-input` entitlements but skips notarization, so the app
prompts for the microphone and shares the Swift app's container. On first launch the one-time
SwiftData import runs automatically on the launch worker, before the library scan; there is no
import prompt. It requires an installed `Apple Development:` identity; none or several candidates
fail early with the hash and name of every installed identity. An explicit `IDENT` must match
exactly one installed identity (full display name or certificate hash) and carry the mode's prefix;
`IDENT="…"` pins one. A release build requires an installed `Developer ID Application:` identity.

`cargo run` is the fast UI loop, but a bare binary has no bundle: no usage string, no microphone.

Dry run (no credentials, signs nothing):

```sh
VERSION=1.0.0 BUILD=1 scripts/release-mac.sh --dry-run
```

It checks pins, builds both architectures with `--features tooling,native-file-dialog`, `lipo`s
them, stages the bundle with a generated `Info.plist` in a temporary directory (leaving any existing
`dist/` untouched), and prints the commands it would run.

Real release:

```sh
export IDENT="Developer ID Application: Name (TEAMID)"
export AC_PROFILE=AC_NOTARY                 # xcrun notarytool store-credentials AC_NOTARY --apple-id … --team-id … --password …
VERSION=1.0.0 BUILD=1 scripts/release-mac.sh
```

The script signs inside-out with the hardened runtime + timestamp + entitlements, verifies,
`ditto` zips, submits with `notarytool --wait`, staples and runs `spctl`. It does **not** touch the
SwiftData store.

Manual checks that remain (no CI substitute):

1. Install the signed `.app` on a clean macOS 14 user account; the TCC prompt shows
   “Record quick song-draft takes.”.
2. Record 2 s on the default device; quit mid-record; relaunch and confirm no `.part` remains and
   prior takes still play.
3. Record on a non-default device, and Left/Right produce audibly single-channel files
   (`native-capture` feature, U05).
4. VoiceOver pass over library, sheet, console and the take list.
5. `codesign -d --entitlements -` shows sandbox + audio input + user-selected files;
   `spctl -a -vvv` reports Notarized Developer ID.

## CI

`ci/ci.yml` is the template (the repo token may lack `workflow` scope; copy it to
`.github/workflows/ci.yml` once it has). Jobs: pins on Linux; on `macos-15`, `cargo fmt --check`,
`cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`, and `cargo build`. The
screen job stays opt-in until committed baselines exist.
