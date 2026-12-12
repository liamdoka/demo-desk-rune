# Data format

The on-disk library is plain files. Nothing here needs the app to read it: `song.json` is JSON, takes
are audio files, and the peaks files are disposable caches. This document is the contract the store,
the migration and any future re-import rely on.

## Layout

`AppDirs` resolves the data folder inside the sandbox container
(`~/Library/Containers/liamdoka.demo-desk/Data/Library/Application Support/liamdoka.demo-desk/`).
`RUNE_DIRS_ROOT` moves it for tests and headless runs.

```
<data>/
  Songs/
    <SONG-UUID>/                    # uppercase, hyphenated
      song.json
      Takes/
        Take_3_2026-11-30T12-16-07.m4a
        Take_3_2026-11-30T12-16-07.peaks.json
      .part/
        recording.part              # only while a take is in flight
    _orphaned/<SONG-UUID>/          # folders without song.json, quarantined by the sweep
  Backup/
    DemoDeskV2.store.<unix>         # pre-migration copy, never deleted
    DemoDeskV2.store.<unix>-wal
    DemoDeskV2.store.<unix>-shm
  migrated-v2.json                  # written last; its presence means the import finished
  DemoDeskV2.store                  # the SwiftData source, read-only and never modified
```

## `song.json`

One document per song. `schema` is `3`; every other field has a serde default, so an older or
hand-edited document loads even when a field is missing. Schema v1 documents (the `sections`
container tree) and schema 2 documents (without `transpose`) convert in memory on read and are
never rewritten by a read.
A file whose `id` does not match its folder name is reported as corrupt and left untouched.

```json
{
  "schema": 3,
  "id": "00000000-0000-0000-0000-0000000000a0",
  "name": "Half Light",
  "created_at": "2026-11-30T12:16:07Z",
  "archived_at": null,
  "bpm": 88,
  "key": "E",
  "capo": 3,
  "transpose": 0,
  "time_signature": "4/4",
  "notes": "Capo 3. Let the last line hang.",
  "main_take": "00000000-0000-0000-0000-0000000000b2",
  "lines": [
    {
      "id": "00000000-0000-0000-0000-0000000000a5",
      "lyrics": "Did you know when you came out,",
      "chords": [
        { "at": 0, "name": "E/B" },
        { "at": 11, "name": "Amaj7" }
      ],
      "section": {
        "id": "00000000-0000-0000-0000-0000000000a1",
        "kind": "Verse",
        "title": "Verse 1"
      }
    },
    {
      "id": "00000000-0000-0000-0000-0000000000a6",
      "lyrics": "covered in silver,",
      "chords": []
    }
  ],
  "takes": [
    {
      "id": "00000000-0000-0000-0000-0000000000b1",
      "section": "00000000-0000-0000-0000-0000000000a3",
      "section_snapshot": "Chorus",
      "number": 1,
      "created_at": "2026-11-30T12:20:00Z",
      "file": "Takes/Take_1_2026-11-30T12-20-00.m4a",
      "duration": 184.2,
      "trim_start": 2.5,
      "trim_end": 180.0,
      "tags": ["solo"]
    }
  ]
}
```

| Field | Meaning |
|---|---|
| `schema` | Document schema. A bump needs a converter and a fixture; never reuse a number. |
| `id` | Song UUID. Must equal the folder name (uppercase is only the folder's spelling). |
| `name` | Display name. A blank name is committed as `Untitled Song` by the editor. |
| `artist` | Optional performer credit. Absent or `null` means uncredited; the sidebar shows it as a subheading under the name and search matches it. |
| `created_at` | RFC 3339 UTC, used for "Created 2 days ago" and ordering. |
| `archived_at` | `null` for active songs. A non-null stamp means the song is in **Recently Deleted**; it stays on disk for 30 days after this timestamp, then the launch sweep trashes it. |
| `bpm` | `40..=240` when present. |
| `key`, `capo`, `transpose`, `time_signature` | Song details; `capo` is `0..=12`, `transpose` is the display offset in semitones (`-12..=12`), and meter is one of the shipped values. Stored chords remain in the written key. |
| `notes` | Free text. Notes are never part of the lyric flow and export once at the end. |
| `main_take` | A take id, or `null`. The derived main-take rule falls back to the earliest take. |
| `lines[]` | Flat lyric paragraphs in document order (schema v2 and later). At least one line, and the first line always carries a section mark (`Verse 1` is synthesized when a document has none). Empty strings are **real lines**; an empty section is a marked empty line. Schema v1 documents (`sections[]` containers) convert to this shape in memory on read and are never rewritten by a read. |
| `lines[].section` | Optional section mark, present on exactly the line that starts a section: `{id, kind, title}`. `kind` is `Intro`, `Verse`, `Pre-Chorus` (aliases accepted), `Chorus`, `Bridge`, `Outro`, `Custom`. A section runs from its marked line to the line before the next mark. |
| `lines[].chords[]` | Chord anchors. `at` is a **UTF-8 byte offset** into `lines[].lyrics`, clamped to the line. Chords at one offset keep their order. Additional occurrences with the same offset and symbol carry `"repeated": true` so they survive save/reopen. Legacy unmarked duplicates (`at` plus case-insensitive `name`) are normalized away. |

Chord names are stored in the song's written key. `transpose` is a display/input offset: the UI
renders names shifted by it and converts typed chord names back before saving. Transposing does not
rewrite the stored chord names.
| `takes[]` | Recording versions. `section` is nullable: a `null` section means the take covers the **entire song** (`section_snapshot` is `"Entire song"`). Deleting a section also drops the anchor to `null` but keeps the old `section_snapshot`, so the display name survives. |
| `takes[].name` | Optional custom display name. Absent or blank means the derived name: the row title is `Take N`, and menus/accessibility say `"<section_snapshot> (take N)"`. Normalized on write: trimmed, internal whitespace collapsed, control characters removed, at most 80 characters. Renaming never rewrites `section_snapshot` or the audio file. |
| `takes[].number` | Song-wide order, `max + 1`; gaps are never reused. |
| `takes[].file` | Path **relative to the song folder** (`Takes/…`). Store it verbatim; never recompute it. |
| `takes[].duration` | Measured from the finished audio file, not the wall clock. |
| `takes[].trim_start`, `trim_end` | Absolute seconds in the file. `trim_end <= 0` means "to the end". A version shares the file with its source. |
| `takes[].tags` | Free-form labels, normalized on write: trimmed, one leading `#` stripped, lowercased, de-duplicated case-insensitively, at most 12 tags of at most 24 characters. Missing in older documents, which read as `[]`. |

Document writes are atomic: temp file in the same folder → `flush` → `sync_all` → rename → directory
`sync`. A crash therefore leaves either the old document or the new one, never a half-written JSON
file. Lyrics export uses the same temp → `flush` → `sync_all` → rename sequence; a directory-`sync`
failure after the rename is reported as a warning because the new file is already in place.

## Takes

- **File name:** `Takes/Take_<number>_<timestamp>.m4a`. The timestamp uses whole seconds and
  hyphens in the time portion. The take number and timestamp together determine the file path.
- **Format:** AAC/M4A with native capture. Under the fake microphone
  in headless runs the bytes are 16-bit mono WAV even though the path ends `.m4a`; this is a test
  facility only and both the peaks decoder and the player accept it.
- **Shared audio:** "Save as Take N" creates a new row with its own trim and the same `file`. Delete
  only trashes the audio when no remaining take references it (refcount check).
- **Missing file:** a take whose file is gone is badged and cannot play. The sweep counts it but
  never rewrites the document; the row is dropped only when the user edits and saves that song.

## Peaks sidecars

`Takes/<take>.peaks.json` is a derived cache written beside the audio (same basename, `.peaks.json`).

```json
{
  "version": 1,
  "bucket_frames": 8192,
  "sample_rate": 44100,
  "channels": 1,
  "duration": 184.2,
  "size": 4211200,
  "mtime_ns": 1732968000000000000,
  "peaks": [0.12, 0.48, 0.93]
}
```

`peaks` are raw max-per-chunk sample peaks. The UI downsamples them (max per bar) and normalizes to
the loudest bar with a `0.08` floor, so the 28-bar row and 160-bar trim card share one file. The
cache is invalidated by `version`, `size` and `mtime_ns`; a stale or unreadable sidecar is simply
re-measured. Deleting all `.peaks.json` files loses no data.

## `.part` lifecycle

1. `Store::prepare_part` creates `Songs/<id>/.part/` and removes a stale `recording.part`, then the
   recorder starts writing that fixed path.
2. On Stop, the recorder finalises the file and the capture backend **renames it to its final take
   path before measuring** duration and peaks. A `.part` file is never exposed as a take.
3. Cancel and interruption delete the partial; prior takes are untouched.
4. A quit or crash mid-record leaves `.part/recording.part`. The next launch sweep deletes every
   `*.part` (and crashed `*.tmp`), then removes an empty `.part/` folder.
5. The launch sweep also quarantines song folders without `song.json` into `Songs/_orphaned/`, and
   trashes songs that have been in Recently Deleted for more than 30 days. It is best-effort: a
   failure is recorded, never fatal, and it never rewrites a document.

## SwiftData migration

`DemoDeskV2.store` is the SwiftData source. The import runs once, on the launch scan worker, before
the library list is read.

1. If `migrated-v2.json` exists, do nothing (idempotent: a second run is a no-op).
2. Locate the store: `<data>/DemoDeskV2.store`, and (for the real app folder only) its parent.
   Absent means a clean install and the import is skipped.
3. Copy `store{,-wal,-shm}` to `Backup/DemoDeskV2.store.<unix>` **before reading anything**. The
   original is never opened by a writable connection.
4. Read a disposable copy of the backup and convert every row in memory: 16-byte UUID blobs, Core
   Data timestamps (seconds since 2001-01-01 UTC), the `ZDOCUMENTDATA` JSON, and UTF-16 chord
   offsets → UTF-8 byte offsets (property-tested over emoji and combining marks).
5. Write each `song.json` atomically. Audio files stay exactly where they are; song folders keep the
   uppercase UUID. The marker is written **last**.

An error before step 5 writes nothing. An error during step 5 leaves the source and the backup
intact and the marker absent, so the next launch retries.

> **The SwiftData store is never modified or deleted.** It is only ever read through a scratch copy
> of a pre-migration backup, and neither the source nor the backup is removed by the app.

## Preferences

`Prefs` (Rune's `prefs.json`, bundle id `liamdoka.demo-desk`) holds only UI state: last song, last
section, channel mode, text size, Focus Mode. Documents never live there. A file that does not parse
as JSON is moved to `prefs.json.bad` and the store starts empty (Rune quarantines the whole file). A
single value with an older or unexpected type reads as `None` and is rewritten on the next save.
