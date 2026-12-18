# Roadmap

Working backlog for Demo Desk. This file is for work that has **not** started yet. Once an item
is picked up, open a GitHub issue or PR and link it from its heading; active work lives in GitHub,
not here. Keep entries short enough to reorder, and move details into an issue when work starts.

## Networking and URL import

Goal: paste a chord-sheet URL into Demo Desk, review the translated sheet in the existing import
draft, and create a new song or append it to the current one.

### Outbound networking foundation

- Add `com.apple.security.network.client` to `scripts/DemoDesk.entitlements`. The shipped app is
  sandboxed; `cargo run` is not, so URL fetching will appear to work in dev while release builds
  fail until this is signed into the bundle.
- Pick an HTTP client: either a native `NSURLSession` bridge alongside the existing Objective-C
  helpers or a Rust crate (for example `ureq` with rustls). HTTPS needs no ATS exception in
  `scripts/info_plist.py`; adding plain HTTP later would.
- Fetch off the UI thread with the same spawned-worker/update pattern as screenshot import, with
  a timeout, cancellation when the draft closes, a response-size cap, and clear errors for
  network failures and HTTP 403/challenge responses.
- Update the release checklist and verification so a signed build is checked for the entitlement.

### Import from URL

- Add a URL entry point (menu action and editable field) that skips OCR and lands in the existing
  review stage with the draft markup already parsed.
- Reuse `import::parse`, or construct `Line`/`Chord` directly, so the existing review, validation,
  undo and Create Song/append paths stay the single writer.
- Review needs a non-image source state: the current review pane assumes a screenshot `Pixels`.
  Add a source label/placeholder and register any new visual state in `SCENES` in `src/main.rs`.
- Prefill title and artist when the source provides them; keep capo editable when it does not.

### Ultimate Guitar chord tabs

First concrete source. A public chord page can be fetched without JavaScript or login: the full
sheet is embedded in `<div class="js-store" data-content="...">` JSON.

- Parse `store.page.data.tab_view.wiki_tab.content`; take song name/artist from
  `store.page.data.tab_view.headerMeta`.
- Translate section headers (`[Verse]`, `[Chorus]`, `[Hook]`, `[Interlude]`, `[Outro]`, …) to
  DemoDesk section marks. Unknown headings stay `Custom` with their title.
- Strip `[ch]…[/ch]` and `[tab]…[/tab]` wrappers. Each `[tab]` block is a chord row above a lyric
  row: measure chord columns on rendered text, trim leading lyric indentation, map character
  columns to `Chord.at` **UTF-8 byte** offsets, and keep chord order when several share an offset.
- Decide what to do with UG's `*` one-strum suffix (DemoDesk chord names reject it today) and
  how chord-only rows become empty lyric lines with chords.
- Keep a saved-page/HTML-file or bookmarklet/Shortcuts handoff as an offline fallback; it needs no
  network entitlement and still works if the page changes or puts a challenge in front of
  automated requests.
- Open questions to settle before shipping this source: the `js-store` payload is an internal web
  shape, not a public API; Pro-only or blocked tabs may have no usable content; and importing
  user-contributed lyrics raises copyright and site-terms questions.

### Offline markup handoff (independent of networking)

- Add an import path for DemoDesk markup text, either pasted or opened as a file through the
  existing user-selected file dialog. This also gives the URL translator a no-network fallback
  and makes hand-authored/imported sheets testable without a server.

## Local-first features (no network needed)

The rest of this section comes from the monetization/competitor brainstorm with OnSong, Ultimate
Guitar Pro, Chordify, forScore, MasterWriter, Lyric Genie, Hookpad and BandLab. Transpose/capo
shipped after that discussion, so only the remaining gaps are listed here.

### Transpose and chord tools

- **Simplify to easy shapes**: suggest a more playable voicing for a chord and optionally show a
  simplified progression alongside the written one. Display-only; stored chords stay as written.
- **Capo suggestions**: given key and progression, suggest capo/fret positions that make the
  shapes easier.
- **Chord diagrams / library**: show fingering diagrams for guitar/ukulele and let the user pick
  from a chord library when adding or editing a chord. Local data, no account.

### Export, print and interchange

- **PDF lead sheets**: export a song or setlist with lyrics, chord lane, title/artist/notes and
  the current transpose/capo view. Printing uses the same layout.
- **ChordPro and plain-text import/export**: chord charts are the common interchange format;
  text export already exists and should stay lossless for lyrics/chords/sections.
- **Structured chart export**: a machine-readable (MusicXML-ish/JSON) representation for other
  tools; decide the smallest format that carries sections, chords and byte offsets.
- **Take bounce**: export trimmed takes as WAV/MP3 (and later stems), not just the internal files.
  Trims and shared-file versions already exist, so this is mostly a render path.

### Setlists and performance mode

- **Setlists**: named, ordered lists of songs/sections. Handle missing/changed song files the way
  the library already handles missing takes.
- **Performance view**: large-type lyric/chord teleprompter with autoscroll at the song's BPM,
  page/section navigation and foot-pedal page turns. A Mac mode can come before the mobile
  companion.
- **Loop practice**: loop a section or trimmed take range at a chosen speed; metronome/click
  already exists in the capture console.

### Lyric craft (manual and offline)

- **Named lyric snapshots**: save/compare/restore lyric versions per song. Takes already version
  audio; this fills the same gap for words, without a server.
- **Rhyme and meter aids**: rhyme-family lookup, syllable counts and a meter map per line aligned
  against chord changes, using local dictionaries. Keep these as optional reference tools in the
  sheet/details, not automatic rewrites.

### Tuner

- **Built-in tuner**: a simple input-pitch tuner (uses the existing microphone permission) for
  quick tuning before a take. Keep it separate from recording so it never captures a take.

## Sync, mobile and sharing (network)

These need the outbound networking foundation above plus decisions about accounts and file
access.

### Folder-based sync

- **iCloud Drive / Dropbox folder sync**: the library is already plain folders (`song.json` +
  takes), so syncing the songs directory is the lowest-cost path to multi-device use. Decide the
  sandbox mechanism (iCloud container or persisted user-selected folder/bookmark) and define
  conflict handling for `song.json` edits and take files before writing a server.
- **Conflict and version history**: surface sync conflicts explicitly; never merge song documents
  silently, and keep audio take versions immutable.

### Mobile companion

- **iPhone/iPad viewer and performance app**: read the synced library for setlist order,
  autoscroll at BPM, foot-pedal turns and large-type lyrics/chords. Start read/perform-only;
  editing can remain Mac-only until sync conflicts are proven.
- **Official cloud backup / sync**: add managed sync only if folder sync proves demand; it needs
  account, conflict resolution and version history.

### Sharing and collaboration (later)

- **Share links and comments**: read-only chart links or shared takes, then comments/co-writing on
  specific lines or takes. Server-cost feature; keep local-first editing usable without it.
- **Setlist/PDF sharing**: export or send a setlist with its PDFs/charts before building live
  collaboration.

## Audio detection and AI (later, cost-sensitive)

- **Audio-to-chord detection on your own takes**: analyse a trimmed take, align detected chords
  to the waveform and let the user review/drag them onto the sheet. This is the differentiated
  version of Chordify's business: detection runs against the user's own recording and existing
  trim/version system. Decide whether analysis is local, a metered service, or both; do not write
  detected chords into the document without review.
- **AI co-writer**: in-context rhyme, meter, next-line and chord suggestions using the lyric,
  chord and take context already in the document. Treat as an optional add-on after the local
  manual tools exist; accuracy and per-use running cost are the main risks.

### Local co-writer exploration (line endings only)

First experiment: suggest only how to finish the current line, with words that rhyme and fit the
song's context. Keep the model local and small; never rewrite whole verses or auto-insert.

- Split the job: deterministic phonetics/rhyme and meter checks (CMUdict phonemes, syllable
  counts) plus a tiny local LLM that proposes 2–4 short end-of-line candidates. Validate every
  candidate against the rhyme/meter rules and drop repeats before showing it.
- Prototype on macOS 26+ with Apple Foundation Models through a small Swift bridge: no model
  download, no API cost, but Apple Silicon + Apple Intelligence availability must be checked.
- Fallback for macOS 14–15/Intel or if prompts need more control: an opt-in 1–2B instruction
  model (for example Qwen3-1.7B or Gemma 3 1B, 4-bit GGUF) via llama.cpp/Metal. Budget ~1–2 GB
  disk/RAM per model and review model licences before shipping.
- UI: ghost/inline suggestion at the line end (Tab to accept, arrows to cycle, Esc to dismiss),
  generated on a background worker; no document mutation until accepted. Register any new visual
  state in `SCENES` and log acceptance/latency for evaluation.

## Effort and cost matrix

Rough solo-developer estimates for the items above. `S` = 1–3 days, `M` = 1–2 weeks, `L` = 3–6
weeks, `XL` = 2+ months. Costs are approximate 2026 USD and exclude developer time and the Mac
already in use. Signing/distributing the app requires the Apple Developer Program ($99/year,
already needed for notarization); Apple Silicon + the developer's current macOS are assumed
unless noted.

| Item | Difficulty | Build effort | Running / cash cost | Main dependencies or risks |
|---|---|---|---|---|
| Offline markup import (paste/file) | S | 1–2 days | $0 | Reuses file dialog and `import::parse` |
| Capo suggestions | S | 1–2 days | $0 | Existing key/capo fields |
| Networking foundation + entitlement | S | 2–4 days | $0; Apple Developer $99/yr | Release checks, HTTP client choice |
| URL import + Ultimate Guitar parser | M | 1–2 weeks | $0 | Brittle site payload, anti-bot/legal review |
| Simplify-to-easy chord shapes | S–M | 3–5 days | $0 | Small voicing/chord-shape rule set |
| Chord diagrams / chord library | M | 1–2 weeks | $0 | Bundled fingering data + picker UI |
| ChordPro / plain-text interchange | S–M | 3–6 days | $0 | Spec edge cases; round-trip tests |
| PDF lead sheets + print | M | 1–2 weeks | $0 | Native PDF/print pipeline, pagination |
| Structured chart export (JSON/MusicXML-ish) | M | 2–5 days (JSON) / L (full MusicXML) | $0 | Schema design; scope the first format |
| Take bounce to WAV/MP3 | M | 1–2 weeks | $0 | Native audio encode/render; MP3 availability check |
| Named lyric snapshots | S–M | 3–5 days | $0 | Schema/sidecar decision, compare/restore UI |
| Manual rhyme + meter aids | M | 1–2 weeks | $0 | CMUdict/phoneme data and UI; no LLM needed |
| Built-in tuner | M | 1–2 weeks | $0 | Pitch detection + existing mic permission |
| Setlists | M | 1–2 weeks | $0 | New on-disk collection and reorder UI |
| Performance view | M–L | 2–4 weeks | $0 | Autoscroll, large type, page turns/pedal input |
| Loop practice | M | 1–2 weeks | $0 | Playback loop bounds; slow-down adds M–L |
| Folder sync (iCloud Drive / Dropbox) | M–L | 2–5 weeks | User's own iCloud/Dropbox quota; Apple Developer $99/yr | Sandbox bookmark/iCloud entitlement, conflict handling |
| Conflict + version history | M–L | 2–4 weeks | $0 (small files) | Depends on folder sync; never silent merge |
| Mobile companion (viewer/performance) | XL | 1–3 months | Apple Developer $99/yr; user's iCloud storage | Second codebase, sync tests, device matrix |
| Official cloud backup/sync | L–XL | 2–4+ months | ~$5–$50/mo early hosting; grows with storage/users | Auth, payments, conflict resolution |
| Share links / comments / collaboration | L–XL | 2–4+ months | ~$10–$100+/mo early; grows with usage | Realtime backend, auth, moderation |
| Audio-to-chord detection | XL | 1–3 months | Local: $0 compute; hosted: roughly $0.02–$0.20 per song-minute | Model integration, tuning accuracy, review UX |
| AI co-writer — Apple Foundation Models | M | 1–2 weeks | $0 | macOS 26+, Apple Silicon, Apple Intelligence enabled; Swift bridge |
| AI co-writer — opt-in local 1–2B model | L | 3–6 weeks | $0 API; ~1–2 GB download/RAM per model | Model licence, download/manager, Metal runtime, QA |
| AI co-writer — hosted API | M | 1–2 weeks after networking | Well under $0.01 per tiny suggestion; ~$0.05–$0.50 per light active user/mo | Network entitlement, privacy, per-user rate limits |
| Official AI add-on / metering | M–L | 2–4 weeks | Payment fees (~2.9% + $0.30/txn); API costs above | Only if charging; auth + entitlement checks |

## Sequencing

Build local-first items first because they need no new entitlements or servers: PDF/ChordPro
export, chord diagrams, simplify-to-easy/capo suggestions, lyric snapshots, setlists/performance
mode and take bounce. Then validate folder sync with the mobile viewer, and leave audio detection
and AI for last, when the accuracy and cost model are clear.
