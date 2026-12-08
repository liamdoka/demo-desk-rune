# Platform: persistence, filesystem, packaging, testing (findings)

Source: unit U5, against Rune rev `2db19d802aff21b57d92cd106f1931ff0ba22b4d` (`dev`).
Labels: VERIFIED (read source) · INFERRED · MISSING.

## Bottom line

1. Rune ships **paths** (`rune::dirs::AppDirs`) and **settings** (`rune::prefs::Prefs`) and nothing else. No
   store, no DB, no per-item file abstraction. `examples/todo` and `examples/settings` persist nothing.
2. Recommended store: **one `song.json` per song** + directory scan at launch, atomic temp→fsync→rename.
   Cross-check: the Swift store already kept one JSON blob per song (`ZDOCUMENTDATA`), so the shape is proven.
3. `AppDirs::new("liamdoka.demo-desk")` is the Q28-safe replacement for
   `FileManager…applicationSupportDirectory`: it builds from `HOME`, so under sandbox it lands inside
   `~/Library/Containers/<bundle>/Data/Library/Application Support/<id>` **without naming `Containers`**.
   Verified against this machine's real container — the existing `Songs/<uuid>/Takes/` tree is already there.
4. Native **save dialog exists**: `Tx::save_file(FileDialogOptions, cb)` behind feature `native-file-dialog`
   (NSSavePanel), scriptable headlessly. `Tx::open_path` / `Tx::reveal_path` exist. **No trash API** (MISSING).
5. **Packaging is the weakest link**: `scripts/mac-app` is a dev installer — ad hoc signing, version hardcoded
   `0.0.1`, no hardened runtime, no entitlements, states it "cannot be notarized". No release bundler at all.
6. Mic TCC requires a **bundled** app with `NSMicrophoneUsageDescription`; sandbox additionally needs
   `com.apple.security.device.audio-input`. Rune fails cleanly rather than being killed.
7. Testing is strong: headless PNG/tree/script/video on a virtual clock, in-process `App::headless_runtime` for
   `cargo test`, and `FakeMicrophone` (writes real WAV, no device, no permission). Baseline diffing is
   roll-your-own (Rune's own `snap-ui.py` is 12 lines).
8. This machine has `rustup` but **zero toolchains**; `rust-toolchain.toml` pins 1.99.1.

## API inventory (verified)

| Capability | API | Citation |
|---|---|---|
| App folders (config/data/cache/logs) | `AppDirs::{new,from_env,rooted,sibling}` | `rune-core/src/dirs.rs:53-98` |
| Test/CI root override | `RUNE_DIRS_ROOT` | `dirs.rs:35,207-214` |
| macOS data dir | `HOME` + `Library/Application Support` (not `NSSearchPath`) | `dirs.rs:219-233` |
| Settings (atomic JSON kv) | `Prefs::{open,get,set,remove}` | `rune-core/src/prefs.rs:86-140` |
| Atomic write precedent | temp `<pid>.<seq>.tmp` → `sync_all` → `rename` | `prefs.rs:180-198` |
| Threads | `task::{spawn,spawn_after,serve,sleep}` | `rune-core/src/task.rs:152-239` |
| Cross-thread state | `AppHandle::{update,update_if}` | `rune/src/app/handle.rs:147,159` |
| Debounce timers (keyed) | `Tx::{wake_after_key,wake_at_key,cancel_wake}` | `rune/src/el/tx/wake.rs:87-120` |
| No file I/O in frame loop | hard rule | `AGENTS.md:64` |
| Single instance | `rune::single_instance(id)` | `open_url/instance.rs:73` |
| Open-with-app | `App::on_open_files` | `app/hooks.rs:467-473` |
| Save dialog | `Tx::save_file`, `Tx::save_file_with_filter` | `file_dialog.rs:674,681` |
| Scripted dialogs for tests | `FileDialogs::scripted*` | `file_dialog.rs:190-240` |
| Open/reveal | `Tx::open_path`, `Tx::reveal_path` | `open_path.rs:103,125` |
| Headless path assertions | `Runtime::take_path_requests` | `open_path.rs:18-77` |
| Clipboard | `Tx::copy`, `Tx::copy_rich` | `clipboard/tx.rs:117,171` |
| Notifications | `rune_notify::*` (bundled `.app` only on macOS) | `rune-notify/src/lib.rs:1-30` |
| Window chrome | `Tx::set_represented_file`, `Tx::set_document_edited` | `el/tx/window.rs:273,290` |
| Quit/close hooks | `App::on_close_request`, `App::on_quit_cleanup`, `App::on_power` | `app/hooks.rs`, `power.rs` |

Headless flags (all `rune/src/tooling/flags.rs`): `--snap OUT --at T`, `--tree OUT`, `--crop KEY|x,y,w,h`
(repeatable), `--script FILE` + `--frames/--every/--start/--fps`, `--strip OUT --cols N`, `--video OUT.mp4`,
`--out DIR` (frame dump), `--scene`, `--list-scenes`, `--window`, `--theme`, `--size WxH`, `--scale`,
`--settle`. Tree JSON: `{t, viewport, dark_system, elements[{path,role,rect,key,testId,label,text,focusable,focused}],
accessibility}` — element fields cited in `tooling/trace.rs:509-666`.

Script grammar (subset we need): `{"t":0.1,"key":"song-row-3","type":"tap"}`, `{"focus_key":…}`,
`{"type":"type","text":…,"every":0.02}`, `{"type":"drag","key":…,"to":…,"dur":0.4}`,
`{"menu":"File > Export Lyrics…"}`, `{"type":"file-dialog","path":…}`, `{"mark":"exported"}`.

## Toolchain and workspace

```toml
[dependencies]
rune = { git = "https://github.com/anomalyco/rune",
         rev = "2db19d802aff21b57d92cd106f1931ff0ba22b4d",
         features = ["tooling", "native-file-dialog"] }   # tooling keeps --snap/--script in release
serde = { version = "1", features = ["derive"] }
serde_json = "1"
uuid = { version = "1", features = ["v4", "serde"] }
trash = "5"        # only if take-file deletion must be Trash-accurate
```

**Cargo does not inherit `[patch.crates-io]`** — copy all nine entries from Rune's root `Cargo.toml` at the
same `rev` and URL: `winit`, `sctk-adwaita`, `parley_engine`, `wgpu-hal`, `naga`, `accesskit_windows`,
`accesskit_macos`, `accesskit_atspi_common`, `accesskit_unix`. Verify with `scripts/check_rune_pins.py`
(or `rune check --pins-only`).

Setup on a clean machine: `rustup toolchain install` (reads `rust-toolchain.toml` → 1.99.1),
`xcode-select --install`, `[net] git-fetch-with-cli = true`, then `cargo run … -- --snap out/hello.png`.

`rune.toml`: `[dev] patch=["src/view.rs","src/ui/**/*.rs"]`, `bin`, `mode="restart"` (hot patch needs dx).

## On-disk layout (sandbox-safe)

```
<AppDirs::data()>/                     # ~/Library/Application Support/liamdoka.demo-desk
  Songs/<song-uuid>/song.json          # atomic, schema-versioned
  Songs/<song-uuid>/Takes/*.m4a        # existing files stay exactly here
  Songs/<song-uuid>/Takes/*.peaks.json # derived waveform cache, deletable
  Songs/<song-uuid>/.part/             # in-flight recordings, swept at launch
  Backup/DemoDeskV2.store.<unixts>     # pre-migration copy, never deleted
  migrated-v2.json                     # migration marker
<AppDirs::config()>/prefs.json         # last song/section, window frame
```

Keep the shipped `Takes/` folder (not `Blocks/<blockID>/` as the old spec says): `relativePath` already reads
`Takes/Take_5_….m4a`, section membership lives on the take. Renaming folders would move every audio file for
nothing.

## Persistence choice

| Option | Verdict |
|---|---|
| **JSON per song + launch scan** | **Recommended.** Proven shape, no index to desync, undo = snapshot stack, one corrupt file loses one song, 5–60 KB writes, fast scan. |
| Single library JSON | Rejected: whole-library rewrite per keystroke, one bad byte loses everything. |
| SQLite (`rusqlite` bundled) | Only if cross-song queries become real. Adds a C build, WAL triple, sign/notarize surface; audio still files. |
| `sled`/`redb` | Rejected: unversioned binary format, no query story. |

### Migration from SwiftData (one-time, verified against the live store)

1. Store is `AppDirs::new("liamdoka.demo-desk").data()/DemoDeskV2.store` (beside, not inside, `Songs/`).
2. Copy `store{,-wal,-shm}` to `Backup/DemoDeskV2.store.<ts>` first; never delete the original.
3. Read read-only with `rusqlite`. Schema (verified from the real file):
   `ZSONGRECORD(Z_PK, ZNAME, ZCREATEDAT, ZDELETEDAT, ZKEYSIGNATURE, ZCAPO, ZBPM, ZTIMESIGNATURE, ZID BLOB,
   ZMAINTAKEID BLOB, ZDOCUMENTDATA BLOB)`;
   `ZTAKERECORD(Z_PK, ZNUMBER, ZSTARTCHAROFFSET, ZSONG, ZCREATEDAT, ZDURATION, ZTRIMEND, ZTRIMSTART,
   ZRELATIVEPATH, ZSTARTSECTIONSNAPSHOT, ZID BLOB, ZSTARTSECTIONID BLOB)`.
4. `ZDOCUMENTDATA` is UTF-8 JSON of `SongDocument` — `{"notes":…,"sections":[{"id":…,"type":"Verse","title":…,
   "lines":[{"lyrics":…,"chords":[{"offset":…,"name":…}]}]}]}`. Verified by reading a row.
5. UUIDs = 16-byte BE blobs → `Uuid::from_bytes`. Dates = Core Data seconds since **2001-01-01 UTC** → RFC3339.
6. **Convert chord offsets UTF-16 → UTF-8 bytes** by walking `char_indices()` and accumulating `len_utf16()`
   (same for `ZSTARTCHAROFFSET`). Rune's text coordinates are byte offsets.
7. `ZRELATIVEPATH` already reads `Takes/Take_5_….m4a`; write it through unchanged, move nothing.
8. On any error: keep the store, show a non-blocking banner, start empty. Write each `song.json` atomically,
   then the marker — never half-import.

## Autosave pattern

- Edit handler: mark dirty + `tx.wake_after_key(WakeKey::new(1), 1s)` (same key replaces the deadline, so it is
  a true debounce).
- `AppSpec::poll`: if dirty and not writing, snapshot docs, `task::spawn` the writes with `write_song_atomic`,
  and `AppHandle::update` to clear the flag and surface errors.
- Flush points that don't rely on the timer: `on_close_request`, `on_quit_cleanup`, and `on_power(WillSleep)`.
- Never touch `std::fs` from `view` or a handler (`AGENTS.md:64`).

`write_song_atomic`: create temp in the same dir → `serde_json::to_writer` → `flush` → `sync_all` →
`rename` → `sync` the directory.

## Export / reveal / delete

- Export: `Tx::save_file(FileDialogOptions{title, file_name, filters}, cb)` → write on a worker; cancelled =
  `Ok(None)`. Sandbox needs `com.apple.security.files.user-selected.read-write`.
- Reveal: `Tx::reveal_path`.
- Song delete = archive (`archived_at`), delete from list. Take file delete = refcounted (versions share one
  file) then trash. **No trash in Rune** → `trash` crate or a small `objc2` `trashItemAtURL:` bridge.

## Packaging (must be built by us)

`scripts/mac-app` writes only `CFBundleName/DisplayName/Identifier/Executable/IconFile`, `PackageType`,
`ShortVersionString=0.0.1`, `LSMinimumSystemVersion=13.0`, `NSHighResolutionCapable`, optional
`NSMicrophoneUsageDescription`, then ad-hoc `codesign`. Missing for release: `CFBundleVersion`, hardened
runtime, entitlements, notarization, universal binary. Shaders/fonts are **embedded in the executable**
(`scripts/precompile-metal-shaders.sh`), so a `.app` is binary + `Info.plist` + icon.

Release shape: `cargo build --release --target {aarch64,x86_64}-apple-darwin` → `lipo` → hand-rolled
`Info.plist` (add `CFBundleVersion`, real version, mic string, `LSApplicationCategoryType=music`,
`CFBundleDocumentTypes` only if `on_open_files`) → `codesign --options runtime --timestamp --entitlements` →
`ditto -c -k` → `notarytool submit --wait` → `stapler staple` → `spctl -a -vvv`.

Entitlements: `com.apple.security.app-sandbox`, `com.apple.security.device.audio-input`,
`com.apple.security.files.user-selected.read-write`.

## Testing/CI recipe

- **Domain rules**: plain `#[test]`, no GPU, no fs.
- **View/interaction**: `App::headless_runtime((1180.0,760.0), Env::new(true,2.0))`, drive `rt.frame(1/60)`,
  `rt.click("row-3")`, assert on `rt.presented(...)` / `rt.state` (pattern generated by `rune-cli new`).
- **Audio without hardware**: `FakeMicrophone::{sine,silence,samples,wav,permission,answers,unplug_after}`;
  headless always writes **WAV**, so the AAC branch needs one manual Mac check per release.
- **Filesystem**: point `RUNE_DIRS_ROOT` at a temp dir; assert `.part` sweep, orphan quarantine, atomic write.
- **Screens**: `--list-scenes` → per-scene `--snap` + `--tree` at `--size 1180x760 --scale 2 --settle`;
  scripted export as a `--strip` + `--tree-at mark:exported`.
- **No baseline tool** → ~80-line Pillow diff; prefer `--tree` assertions and cropped PNGs over whole-window
  pixels, because font rasterization drifts across macOS versions.

## Gaps + risks

| Gap | Impact | Fallback / cost |
|---|---|---|
| No document/DB abstraction | We own schema, migration, crash safety | JSON-per-song, ~300 lines |
| No release bundler / notarization | Every release is bespoke | hand-rolled script, ~1 day then stable |
| No trash API | Take deletion | `trash` crate or `objc2` bridge |
| No waveform-peaks-from-file API | "Finished waveform measured from the file" | accumulate peaks at record time + decode with symphonia/AVFoundation; cache sidecar |
| Headless recorder writes WAV only | m4a path untested in CI | thin AAC branch + manual check |
| No image-diff tooling | CI gates are ours | small diff script |
| Font rasterization drift | pixel baselines flake | pin fonts; gate on tree + crops |
| `Prefs` last-write-wins, no locking | two instances clobber | single-instance app |
| `--snap` needs a GPU adapter | Linux CI needs lavapipe | macOS runners fine |
| Release drops headless flags | always ship `tooling` | feature flag |
| Pre-release, rev-pinned | bumps move pixels/break build | `check_rune_pins.py`, one rev in 10 places |

## Open questions

Apple-native `trash` vs crate; whether to keep App Sandbox; true minimum macOS (dev script says 13.0, nobody
verified); pixel stability across macOS 14/15/26; whether the old SwiftData store should ever be deleted
(recommendation: never automatically).
