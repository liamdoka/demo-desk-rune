# Demo Desk

Demo Desk is a native macOS app for writing songs and recording rough takes. The workspace brings
together a song library, a continuous lyric and chord sheet, and a capture console. Trim edits
create new takes that share the original audio file, and menu shortcuts can be rebound in Settings.

![Demo Desk workspace](docs/artifacts/app.png)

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
