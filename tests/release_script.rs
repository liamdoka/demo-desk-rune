//! Regression tests for `scripts/release-mac.sh`.
//!
//! Each test runs the real script the way a person does, with the toolchain commands replaced by
//! fakes on `PATH`. Nothing touches a certificate, the real `dist/`, or the network.

#![cfg(target_os = "macos")]

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const ONE_APPLE_DEVELOPMENT: &str = r#"  1) AAAA "Apple Development: Only Dev (TEAM1)"
     1 valid identities found
"#;

const APPLE_DEVELOPMENT_AND_DEVELOPER_ID: &str = r#"  1) AAAA "Apple Development: Only Dev (TEAM1)"
  2) BBBB "Developer ID Application: Release (TEAM1)"
     2 valid identities found
"#;

const TWO_APPLE_DEVELOPMENT: &str = r#"  1) AAAA "Apple Development: Wrong Team (TEAM2)"
  2) BBBB "Apple Development: Right Team (TEAM1)"
     2 valid identities found
"#;

const ONLY_DEVELOPER_ID: &str = r#"  1) BBBB "Developer ID Application: Release (TEAM1)"
     1 valid identities found
"#;

const DUPLICATE_APPLE_DEVELOPMENT: &str = r#"  1) AAAA "Apple Development: Same Name (TEAM1)"
  2) BBBB "Apple Development: Same Name (TEAM1)"
     2 valid identities found
"#;

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
    bin: PathBuf,
    security_output: PathBuf,
    codesign_log: PathBuf,
    cargo_log: PathBuf,
}

impl Fixture {
    fn new() -> io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "demo-desk-release-test-{}-{nanos}-{sequence}",
            std::process::id()
        ));
        let scripts = root.join("scripts");
        fs::create_dir_all(root.join("assets"))?;
        fs::create_dir_all(&scripts)?;
        fs::create_dir_all(root.join("tmp"))?;

        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        for name in [
            "release-mac.sh",
            "check-pins.sh",
            "info_plist.py",
            "DemoDesk.entitlements",
        ] {
            fs::copy(manifest.join("scripts").join(name), scripts.join(name))?;
        }
        fs::copy(manifest.join("Cargo.toml"), root.join("Cargo.toml"))?;

        let bin = root.join("fake-bin");
        fs::create_dir_all(&bin)?;
        write_exec(
            &bin.join("cargo"),
            r#"#!/bin/sh
if [ -n "${FAKE_CARGO_LOG:-}" ]; then
    printf '%s\n' "$*" >> "$FAKE_CARGO_LOG"
fi
out="target/release/demo-desk"
previous=""
for arg in "$@"; do
    if [ "$previous" = "--target" ]; then
        out="target/$arg/release/demo-desk"
    fi
    previous=$arg
done
mkdir -p "$(dirname "$out")"
printf 'fake binary\n' > "$out"
"#,
        )?;
        write_exec(
            &bin.join("rustup"),
            r#"#!/bin/sh
exit 0
"#,
        )?;
        write_exec(
            &bin.join("lipo"),
            r#"#!/bin/sh
case "${1:-}" in
    -create)
        shift
        [ "${1:-}" = "-output" ] && shift
        out=$1
        mkdir -p "$(dirname "$out")"
        printf 'fake fat binary\n' > "$out"
        ;;
    -info)
        printf 'Architectures in the fat file: %s are: x86_64 arm64\n' "$2"
        ;;
    -archs)
        printf 'x86_64 arm64\n'
        ;;
esac
"#,
        )?;
        write_exec(
            &bin.join("python3"),
            r#"#!/bin/sh
out=""
previous=""
for arg in "$@"; do
    if [ "$previous" = "--output" ]; then
        out=$arg
    fi
    previous=$arg
done
mkdir -p "$(dirname "$out")"
printf 'fake plist\n' > "$out"
"#,
        )?;
        write_exec(
            &bin.join("plutil"),
            r#"#!/bin/sh
exit 0
"#,
        )?;
        write_exec(
            &bin.join("security"),
            r#"#!/bin/sh
cat "$FAKE_SECURITY_OUTPUT"
"#,
        )?;
        write_exec(
            &bin.join("codesign"),
            r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_CODESIGN_LOG"
case " $* " in
    *" --entitlements - "*) printf 'com.apple.security.device.audio-input\n' ;;
esac
exit 0
"#,
        )?;
        write_exec(
            &bin.join("ditto"),
            r#"#!/bin/sh
exit 0
"#,
        )?;
        write_exec(
            &bin.join("xcrun"),
            r#"#!/bin/sh
exit 0
"#,
        )?;
        write_exec(
            &bin.join("spctl"),
            r#"#!/bin/sh
exit 0
"#,
        )?;

        let security_output = root.join("security.txt");
        let codesign_log = root.join("codesign.log");
        let cargo_log = root.join("cargo.log");
        Ok(Self {
            root,
            bin,
            security_output,
            codesign_log,
            cargo_log,
        })
    }

    fn set_identities(&self, output: &str) -> io::Result<()> {
        fs::write(&self.security_output, output)
    }

    fn run(&self, arguments: &[&str], environment: &[(&str, &str)]) -> io::Result<Output> {
        let mut path = self.bin.clone().into_os_string();
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        let mut command = Command::new("sh");
        command
            .arg(self.root.join("scripts/release-mac.sh"))
            .args(arguments)
            .current_dir(&self.root)
            .env("PATH", path)
            .env("TMPDIR", self.root.join("tmp"))
            .env("FAKE_SECURITY_OUTPUT", &self.security_output)
            .env("FAKE_CODESIGN_LOG", &self.codesign_log)
            .env("FAKE_CARGO_LOG", &self.cargo_log)
            .env_remove("IDENT")
            .env_remove("AC_PROFILE")
            .env_remove("VERSION")
            .env_remove("BUILD");
        for (key, value) in environment {
            command.env(key, value);
        }
        command.output()
    }

    fn codesign_calls(&self) -> io::Result<String> {
        read_or_empty(&self.codesign_log)
    }

    fn cargo_calls(&self) -> io::Result<String> {
        read_or_empty(&self.cargo_log)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn write_exec(path: &Path, body: &str) -> io::Result<()> {
    fs::write(path, body)?;
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions)
}

fn read_or_empty(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(contents),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

fn describe(output: &Output) -> String {
    format!(
        "status: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn dry_run_leaves_existing_dist_untouched() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.set_identities(ONE_APPLE_DEVELOPMENT)?;

    let dist = fixture.root.join("dist");
    let existing_app = dist.join("Demo Desk.app");
    fs::create_dir_all(existing_app.join("Contents/MacOS"))?;
    fs::write(
        existing_app.join("Contents/MacOS/demo-desk"),
        b"previously signed bundle\n",
    )?;
    fs::write(dist.join("keep.txt"), b"keep me\n")?;

    let output = fixture.run(&["--dry-run"], &[])?;
    assert!(output.status.success(), "{}", describe(&output));

    assert_eq!(
        fs::read(dist.join("keep.txt"))?,
        b"keep me\n",
        "--dry-run must not delete unrelated files in dist/"
    );
    assert_eq!(
        fs::read(existing_app.join("Contents/MacOS/demo-desk"))?,
        b"previously signed bundle\n",
        "--dry-run must not replace the existing bundle"
    );
    assert!(
        !existing_app.join("Contents/Info.plist").exists(),
        "--dry-run must not stage into dist/"
    );
    assert!(
        !dist.join("demo-desk").exists(),
        "--dry-run must not rebuild the fat binary in dist/"
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("dist/ was not touched"), "{stdout}");
    assert!(
        stdout.contains("would stage: dist/Demo Desk.app"),
        "{stdout}"
    );
    Ok(())
}

#[test]
fn local_mode_rejects_a_developer_id_identity() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.set_identities(APPLE_DEVELOPMENT_AND_DEVELOPER_ID)?;

    let output = fixture.run(
        &["--local"],
        &[("IDENT", "Developer ID Application: Release (TEAM1)")],
    )?;
    assert!(!output.status.success(), "{}", describe(&output));

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Apple Development"), "{stderr}");
    assert!(
        stderr.contains("Apple Development: Only Dev (TEAM1)"),
        "the error must list the identities a local build can use:\n{stderr}"
    );
    assert_eq!(
        fixture.codesign_calls()?,
        "",
        "a wrong identity must fail before signing"
    );
    assert_eq!(
        fixture.cargo_calls()?,
        "",
        "a wrong identity must fail before the build"
    );
    Ok(())
}

#[test]
fn local_mode_fails_when_no_apple_development_identity_is_installed() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.set_identities(ONLY_DEVELOPER_ID)?;

    let output = fixture.run(&["--local"], &[])?;
    assert!(!output.status.success(), "{}", describe(&output));

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no Apple Development identity found"),
        "{stderr}"
    );
    assert!(
        stderr.contains("expected identity prefix: Apple Development:"),
        "{stderr}"
    );
    assert!(
        stderr.contains("Developer ID Application: Release (TEAM1)"),
        "the error must list the installed identities:\n{stderr}"
    );
    assert_eq!(
        fixture.cargo_calls()?,
        "",
        "no local candidate must fail before the build"
    );
    assert_eq!(
        fixture.codesign_calls()?,
        "",
        "no local candidate must fail before signing"
    );
    assert!(
        !fixture.root.join("dist").exists(),
        "no local candidate must fail before staging"
    );
    Ok(())
}

#[test]
fn local_mode_rejects_an_unavailable_apple_development_identity() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.set_identities(APPLE_DEVELOPMENT_AND_DEVELOPER_ID)?;

    let output = fixture.run(
        &["--local"],
        &[("IDENT", "Apple Development: Missing (TEAM9)")],
    )?;
    assert!(!output.status.success(), "{}", describe(&output));

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("not an installed codesigning identity"),
        "{stderr}"
    );
    assert!(
        stderr.contains("Apple Development: Only Dev (TEAM1)"),
        "the error must list the installed identities:\n{stderr}"
    );
    assert_eq!(
        fixture.cargo_calls()?,
        "",
        "an unavailable identity must fail before the build"
    );
    assert_eq!(
        fixture.codesign_calls()?,
        "",
        "an unavailable identity must fail before signing"
    );
    Ok(())
}

#[test]
fn local_mode_refuses_a_duplicate_matching_identity() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.set_identities(DUPLICATE_APPLE_DEVELOPMENT)?;

    let output = fixture.run(
        &["--local"],
        &[("IDENT", "Apple Development: Same Name (TEAM1)")],
    )?;
    assert!(!output.status.success(), "{}", describe(&output));

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("IDENT matches 2 installed identities"),
        "{stderr}"
    );
    assert!(stderr.contains("AAAA"), "{stderr}");
    assert!(stderr.contains("BBBB"), "{stderr}");
    assert_eq!(
        fixture.cargo_calls()?,
        "",
        "an ambiguous identity must fail before the build"
    );
    assert_eq!(
        fixture.codesign_calls()?,
        "",
        "an ambiguous identity must fail before signing"
    );
    Ok(())
}

#[test]
fn local_mode_accepts_an_installed_apple_development_hash() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.set_identities(APPLE_DEVELOPMENT_AND_DEVELOPER_ID)?;

    let output = fixture.run(&["--local"], &[("IDENT", "aaaa")])?;
    assert!(output.status.success(), "{}", describe(&output));

    let calls = fixture.codesign_calls()?;
    assert!(calls.contains("--sign aaaa"), "{calls}");
    assert!(
        calls.contains("dist/Demo Desk.app"),
        "the hash path must sign the app bundle, not a certificate-named path:\n{calls}"
    );
    assert!(
        fixture.root.join("dist/Demo Desk.app").exists(),
        "the bundle must still be staged at dist/Demo Desk.app"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("local: dist/Demo Desk.app"), "{stdout}");
    Ok(())
}

#[test]
fn local_mode_rejects_a_developer_id_hash() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.set_identities(APPLE_DEVELOPMENT_AND_DEVELOPER_ID)?;

    let output = fixture.run(&["--local"], &[("IDENT", "BBBB")])?;
    assert!(!output.status.success(), "{}", describe(&output));

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Apple Development"), "{stderr}");
    assert!(
        stderr.contains("Developer ID Application: Release (TEAM1)"),
        "the error must name the wrong-prefix identity:\n{stderr}"
    );
    assert_eq!(
        fixture.cargo_calls()?,
        "",
        "a wrong-prefix hash must fail before the build"
    );
    assert_eq!(
        fixture.codesign_calls()?,
        "",
        "a wrong-prefix hash must fail before signing"
    );
    Ok(())
}

#[test]
fn local_mode_refuses_ambiguous_apple_development_identities() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.set_identities(TWO_APPLE_DEVELOPMENT)?;

    let output = fixture.run(&["--local"], &[])?;
    assert!(!output.status.success(), "{}", describe(&output));

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("found 2 Apple Development identities"),
        "{stderr}"
    );
    assert!(
        stderr.contains("Apple Development: Wrong Team (TEAM2)"),
        "the error must list every candidate:\n{stderr}"
    );
    assert!(
        stderr.contains("Apple Development: Right Team (TEAM1)"),
        "the error must list every candidate:\n{stderr}"
    );
    assert_eq!(
        fixture.codesign_calls()?,
        "",
        "an ambiguous identity must fail before signing"
    );
    assert_eq!(
        fixture.cargo_calls()?,
        "",
        "an ambiguous identity must fail before the build"
    );
    Ok(())
}

#[test]
fn local_mode_uses_the_only_apple_development_identity() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.set_identities(APPLE_DEVELOPMENT_AND_DEVELOPER_ID)?;

    let output = fixture.run(&["--local"], &[])?;
    assert!(output.status.success(), "{}", describe(&output));

    let calls = fixture.codesign_calls()?;
    assert!(
        calls.contains("--sign Apple Development: Only Dev (TEAM1)"),
        "{calls}"
    );
    assert!(!calls.contains("Developer ID Application"), "{calls}");
    Ok(())
}

#[test]
fn release_mode_rejects_an_apple_development_identity() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.set_identities(APPLE_DEVELOPMENT_AND_DEVELOPER_ID)?;

    let output = fixture.run(
        &[],
        &[
            ("IDENT", "Apple Development: Only Dev (TEAM1)"),
            ("AC_PROFILE", "AC_NOTARY"),
        ],
    )?;
    assert!(!output.status.success(), "{}", describe(&output));

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Developer ID Application"), "{stderr}");
    assert!(
        stderr.contains("Developer ID Application: Release (TEAM1)"),
        "the error must list the release candidate:\n{stderr}"
    );
    assert_eq!(
        fixture.codesign_calls()?,
        "",
        "a wrong identity must fail before signing"
    );
    assert_eq!(
        fixture.cargo_calls()?,
        "",
        "a wrong identity must fail before the build"
    );
    Ok(())
}

#[test]
fn release_mode_accepts_a_developer_id_identity() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.set_identities(APPLE_DEVELOPMENT_AND_DEVELOPER_ID)?;

    let output = fixture.run(
        &[],
        &[
            ("IDENT", "Developer ID Application: Release (TEAM1)"),
            ("AC_PROFILE", "AC_NOTARY"),
        ],
    )?;
    assert!(output.status.success(), "{}", describe(&output));

    let calls = fixture.codesign_calls()?;
    assert!(
        calls.contains("--sign Developer ID Application: Release (TEAM1)"),
        "{calls}"
    );
    Ok(())
}
