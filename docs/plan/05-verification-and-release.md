# 05 — Verification and release

## 1. Commands

```sh
# toolchain (once)
rustup toolchain install            # reads rust-toolchain.toml → 1.99.1
xcode-select --install

cargo run -- --snap out/shell.png                     # smoke: shell renders headlessly
cargo test                                            # pure + headless runtime tests
cargo clippy --all-targets -- -D warnings
cargo build --release --features tooling,native-file-dialog
scripts/screens.sh out                                # every scene → PNG + tree
scripts/app-audit .                                   # Rune's own anti-pattern greps
```

## 2. Scenes (the contract for "done")

`main.rs` owns the registry; each module provides its builder. Minimum set:

| Scene | Represents |
|---|---|
| `empty` | no songs: guided empty state, New Song |
| `library` | 6 songs, one selected, search focused |
| `library-archived` | archived footer with a count |
| `sheet` | song with 4 sections, lyrics, chords, take flags |
| `sheet-empty` | new song: `Verse 1`, caret after the anchor |
| `chords` | chip focused, inline editor open, palette popover |
| `console-armed` | record key, BPM row, input popover closed |
| `console-recording` | fake mic, meter at −12 dB, live waveform mid-take |
| `console-review` | take with trim handles, Save as Take 2 enabled |
| `details` | Song Details popover with key/tempo/capo/time/notes |
| `error-mic-denied` | permission callout with "Open Settings" |
| `error-missing-file` | take row with missing badge |

Each scene must be reachable via `--scene NAME` and listed by `--list-scenes`.

## 3. Headless verification

### Screens

```sh
BIN=target/debug/demo-desk
RUNE_DIRS_ROOT="$OUT/dirs" $BIN --theme dark --scale 2 --size 1180x760 --settle \
    --scene console-review --snap "$OUT/console-review.png" --tree "$OUT/console-review.json"
```

Rules:

- Always `--settle` for scenes with springs; `--at 2.0` for timed states.
- Prefer `--tree` assertions over pixels. Pixels drift with macOS font rasterization.
- Golden `--snap` comparisons are limited to **cropped, font-stable regions** (`--crop KEY` or `--crop x,y,w,h`)
  compared by `scripts/pixel_diff.py` with a documented tolerance.

### Scripted interaction

```json
[
  {"t":0.1,"key":"new-song","type":"tap"},
  {"t":0.2,"focus_key":"lyrics"},
  {"t":0.3,"type":"type","text":"Half light, half gone","every":0.02},
  {"t":1.5,"menu":"File > Save"},
  {"t":1.7,"key":"record-key","type":"tap"},
  {"t":3.0,"key":"record-key","type":"tap"},
  {"t":3.4,"key":"save-version","type":"tap"},
  {"t":3.8,"menu":"File > Export Lyrics…"},
  {"t":4.0,"type":"file-dialog","path":"/tmp/lyrics.txt"},
  {"t":4.4,"mark":"exported"}
]
```

Assert with `--tree-at mark:exported --tree out/export.json`, plus a shell check that the file exists and contains
the expected section headers. This one script exercises create, type, save, record, review, version and export —
make it the integration gate.

### In-process tests

```rust
let mut rt = App::headless_runtime((1180.0, 760.0), Env::new(true, 2.0));
rt.frame(1.0 / 60.0);
rt.click("new-song");
assert_eq!(rt.state.selected_song_count(), 1);
let rect = rt.presented("record-key").expect("record key mounted");
```

Use `rt.presented(key)` for motion assertions, `rt.accessibility_tree()` for a11y assertions, and
`Runtime::take_path_requests` for `reveal_path`.

### Audio without hardware

```rust
FakeMicrophone::sine(440.0, 0.5).install();
// drive frames, then:
let recording = recorder.stop().unwrap();
assert!(recording.duration > 0.1);
FakeMicrophone::silence().permission(MicPermission::Denied).install();   // banner scene
FakeMicrophone::sine(440.0, 0.5).unplug_after(0.2).install();            // interrupted path
```

Headless recorders write **WAV**, so U04's AAC branch needs one manual Mac check per release. U05's own writer is
covered in CI without hardware: write 3 s of 440 Hz, then assert with `mp4parse` (ftyp brand, `stsd/mp4a` + `esds`,
143 packets, `stts = (143,1024)`), duration in `[3.000, 3.000 + 2432/rate]`, `iTunSMPB` present, and `symphonia`
decode RMS ±10 % with the first 2112 samples ≈ silent. Assert the abort path too: dropping without `finish()` must
leave an unplayable `.part` that cleanup deletes.

### Filesystem tests

`RUNE_DIRS_ROOT` per test; assert atomic write, `.part` sweep, orphan quarantine, refcounted delete, archive
expiry, and migration idempotency (run twice; second run is a no-op).

## 4. CI

```yaml
name: ci
on: [push, pull_request]
jobs:
  pins:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v5
      - run: ./scripts/check-pins.sh          # one rev across Cargo.toml + all patches

  test:
    runs-on: macos-15
    timeout-minutes: 45
    steps:
      - uses: actions/checkout@v5
      - uses: Swatinem/rust-cache@v2
      - run: rustup toolchain install
      - run: cargo test --locked
      - run: cargo clippy --all-targets --locked -- -D warnings
      - run: cargo fmt --check
      - run: scripts/screens.sh out
      - run: python3 scripts/pixel_diff.py baselines out --max-mean-diff 0.6
      - uses: actions/upload-artifact@v4
        if: always()
        with: { name: screens, path: out }
```

Notes: pin the runner image (fonts!), keep baselines in-repo, and treat a screen diff as a reviewable artefact,
not an automatic failure on first run.

## 5. Build and release

Rune has no release bundler. `scripts/mac-app` is a dev installer only (ad hoc signing, fixed `0.0.1`, says it
"cannot be notarized"). Ship our own:

```sh
# universal build
cargo build --release --locked --target aarch64-apple-darwin --features tooling,native-file-dialog
cargo build --release --locked --target x86_64-apple-darwin  --features tooling,native-file-dialog
lipo -create -output dist/demo-desk target/*/release/demo-desk
```

`Info.plist` must include `CFBundleIdentifier=liamdoka.demo-desk`, `CFBundleExecutable`,
`CFBundleShortVersionString`, `CFBundleVersion`, `CFBundlePackageType=APPL`,
`LSMinimumSystemVersion=14.0` (decision D3), `NSHighResolutionCapable`,
`NSMicrophoneUsageDescription` (verbatim product copy), `LSApplicationCategoryType=public.app-category.music`.

Entitlements:

```
com.apple.security.app-sandbox                     true
com.apple.security.device.audio-input              true
com.apple.security.files.user-selected.read-write  true   # Export Lyrics…
```

Sign inside-out, then notarize:

```sh
codesign --force --options runtime --timestamp \
         --entitlements scripts/DemoDesk.entitlements --sign "$IDENT" "dist/Demo Desk.app"
codesign --verify --deep --strict --verbose=2 "dist/Demo Desk.app"
ditto -c -k --keepParent "dist/Demo Desk.app" dist/demo-desk.zip
xcrun notarytool submit dist/demo-desk.zip --keychain-profile AC_NOTARY --wait
xcrun stapler staple "dist/Demo Desk.app"
spctl -a -vvv -t exec "dist/Demo Desk.app"
```

Shaders and fonts are embedded in the executable; nothing else needs bundling besides the icon.

## 6. Release checklist

- [ ] Pins clean; no "Patch … was not used" warnings.
- [ ] `cargo test`, clippy, fmt green; screen suite within tolerance.
- [ ] `lipo -info` lists both architectures.
- [ ] `codesign -d --entitlements -` shows sandbox + audio input; `spctl` says Notarized Developer ID.
- [ ] Clean user account: launch, TCC prompt shows our string, record 2 s, `.m4a` lands in the container.
- [ ] Quit mid-recording → `.part` swept next launch; prior takes intact.
- [ ] Migration: backup written, every song opens, SwiftData store byte-identical afterwards.
- [ ] Export Lyrics writes; Reveal in Finder works; archive + relaunch restores last song.
- [ ] VoiceOver pass over library, sheet, console, take list.
- [ ] `docs/parity-deviations.md` up to date.

## 7. Definition of done (per unit)

1. Compiles with no warnings; clippy clean for its files.
2. Pure logic has tests named after the behaviour; no test touches the real container.
3. At least one scene registered; `--snap` and `--tree` artefacts produced.
4. Primary flow covered by a headless interaction test or script.
5. A11y: roles/labels present; decorative elements hidden.
6. No perf-audit findings in its files; `poll` returns `false` when idle.
7. Outside-path needs reported, not patched.
8. Parity deviation logged if user-visible.
