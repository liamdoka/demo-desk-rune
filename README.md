# Demo Desk

Demo Desk is a native macOS app for writing songs and recording rough takes. The workspace brings
together a song library, a continuous lyric and chord sheet, and a capture console. Trim edits
create new takes that share the original audio file, and menu shortcuts can be rebound in Settings.

![Demo Desk workspace](docs/artifacts/app.png)

## Import a screenshot

Choose **File → Import Screenshot…** (⇧⌘I) or use the **More** menu. Pick a single-column
chord sheet with chords above the lyrics. A resizable window opens over the workspace, so
you can keep editing while recognition runs on your Mac. The bar shows a percentage when
Apple Vision reports progress and animates without a percentage otherwise. Use ⇧⌘I again
to bring the window forward. Closing it discards the draft. Compare the
original with the preview, zoom in as needed, and check the proposed chord positions.

Use **Edit Sheet** to correct the transcription. Write `{Verse}` on a separate line and put
chords before the syllables they belong to, e.g. `[G]Hall [D/F#]light`. A line like
`[G][C][D/F#][G]` keeps an instrumental passage. Use **Preview** to check the result.

Under **Add to**, pick **New Song** to save a new editable song, or **Current Song** to append
the reviewed lines to the song open in the sheet. Appending is how several screenshots build one
song: the incoming lines go after the last line, and leading lines without a heading continue
the current last section. Add a `{Chorus}`-style heading in **Edit Sheet** when the next
screenshot starts a new section. The song’s title and capo are unchanged when appending.
**Cancel** discards the draft. The original screenshot isn’t stored in the library.

## Run locally

Requires macOS 14 or newer and the Xcode command-line tools.

```sh
xcode-select --install
rustup toolchain install
cargo run --locked
```

The toolchain version is pinned in `rust-toolchain.toml`. To run the sandboxed app with microphone
access, follow the local build instructions in the [running guide](docs/running.md).

## Development

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

- [Running, scenes, and release packaging](docs/running.md)
- [Library and audio file formats](docs/data-format.md)
- [Performance measurements](docs/perf.md)
