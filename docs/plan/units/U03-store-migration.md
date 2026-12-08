# U03 — Store & migration

**Size** L · **Depends** U00, U02 · **Owns** `src/store/**`

The only module that may read or write document files. Provides paths to the audio modules and hides every
filesystem detail behind a small API.

## Objective

A crash-safe per-song store, a launch scan, housekeeping, and a one-time import of the existing SwiftData
database — all exercised by fixtures, never against the user's real container in tests.

## API

```rust
pub struct Store { root: PathBuf }                  // AppDirs::new("liamdoka.demo-desk").data()
impl Store {
    pub fn open() -> Result<Self, StoreError>;
    pub fn with_root(root: PathBuf) -> Self;        // tests / RUNE_DIRS_ROOT
    pub fn scan(&self) -> Result<Vec<SongSummary>, StoreError>;   // worker thread
    pub fn load(&self, id: SongId) -> Result<Song, StoreError>;
    pub fn save(&self, song: &Song) -> Result<(), StoreError>;    // atomic
    pub fn create(&self, song: &Song) -> Result<(), StoreError>;
    pub fn archive(&self, id: SongId, at: Timestamp) -> Result<(), StoreError>;
    pub fn delete_take_file_if_unreferenced(&self, song: &Song, file: &str) -> Result<(), StoreError>;
    pub fn sweep(&self) -> SweepReport;             // .part, orphans, archive expiry
    pub fn song_dir(&self, id: SongId) -> PathBuf;
    pub fn take_path(&self, id: SongId, file: &str) -> PathBuf;
    pub fn part_path(&self, id: SongId) -> PathBuf;
}
```

`SongSummary { id, name, created_at, archived_at, section_count, take_count }` lets the sidebar render without
loading documents.

## Requirements

1. **Atomic write**: temp in the same dir → `serde_json::to_writer` → `flush` → `sync_all` → `rename` → `sync` dir.
   On any error, remove the temp and keep the old file.
2. **Never write in place**, never truncate the previous file first.
3. **Scan** is read-only and tolerant: a corrupt `song.json` is skipped and reported, not fatal; the rest still load.
4. **Sweep at launch** (worker, from `on_ready`): delete `*.part`; drop takes whose file is missing *from the
   projection only* (don't rewrite unless the user edits); quarantine `Songs/<uuid>/` without `song.json` to
   `Songs/_orphaned/`; delete archived songs older than 30 days (or trash them).
5. **Refcounted delete**: a take file is only trashed when no other `Take.file` in the song matches. Versions share
   one file.
6. **Collision-safe names** live in U04 (`Take_<n>_<ts>.m4a`, `stem 2.ext`); the store must persist exactly the
   path returned, never recompute it.
7. **Prefs** via `rune::prefs::Prefs::open("liamdoka.demo-desk")`: last song, last section, channel mode, text
   size, window frame. Never store documents there.

## Migration (`src/store/migrate.rs`)

Read-only, idempotent, guarded by `migrated-v2.json`:

1. Locate `DemoDeskV2.store` at `AppDirs::new("liamdoka.demo-desk").data()`. If absent, skip silently.
2. Copy `store{,-wal,-shm}` to `Backup/DemoDeskV2.store.<unix>` before reading. **Never** modify the original.
3. Open read-only (`file:…?mode=ro`) with `rusqlite`.
4. Read `ZSONGRECORD` and `ZTAKERECORD` (schemas are enumerated in the finding). Convert:
   - `ZID` 16-byte BE blob → `Uuid::from_bytes`
   - `ZCREATEDAT`/`ZDELETEDAT` Core Data seconds since 2001-01-01 UTC → RFC3339
   - `ZDOCUMENTDATA` UTF-8 JSON → `Song` (same shape)
   - chord `offset` UTF-16 **code units** → UTF-8 bytes (walk `char_indices`, accumulate `len_utf16()`)
   - `ZRELATIVEPATH` (`Takes/Take_5_….m4a`) → `Take.file` unchanged; move no files
5. Write each `song.json` atomically; only then write the marker.
6. Any error: stop, keep the store, keep the backup, show a non-blocking banner, leave the library empty. Never a
   half-import.

## Acceptance

- `write_atomic_survives_partial_write` (simulate a temp left behind; the old file must win).
- `scan_is_tolerant_of_a_corrupt_file`.
- `sweep_removes_part_and_quarantines_orphans` using `TempRoot`.
- `delete_take_file_respects_refcount` (two takes, one delete → file stays; second → trashed/gone).
- `archive_expires_after_30_days` with injected time.
- `migrate_imports_fixture_store` — a small `rusqlite`-built fixture mirroring the real schema, including a song
  with emoji lyrics and a chord after the emoji (proves UTF-16→UTF-8), a take with a path, and an archived song.
- `migrate_is_idempotent` (run twice; second run is a no-op and writes nothing).
- `migrate_never_touches_the_source` (checksum before/after).

## References

Finding `05-platform-persistence-build.md` (paths, atomic pattern, verified schema and epoch), `07-swift-app-inventory.md` §3.
