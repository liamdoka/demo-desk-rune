# Spike assets

`IBMPlexMono-Regular.ttf` is copied from the Rune repository (`crates/rune/assets/`), where it is
bundled as the default mono family. IBM Plex Mono is licensed under the SIL Open Font License 1.1;
see `IBMPlexMono-LICENSE.txt` alongside it.

The app does not depend on this file. It exists only so the mono-fallback measurement in U01 is
reproducible; bundling a mono face for the app is a separate decision (see U07/U15 notes).
