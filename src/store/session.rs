//! One app process may sweep and write a songs directory at a time.
//!
//! Rune's `single_instance` is deliberately not used here: at the pinned revision a process
//! started from a macOS app bundle reports itself as the only instance, so `open -n` can still
//! start a second writer. Its socket path also lets a later launch take over a peer that has
//! stopped answering. The lock below is keyed by the songs directory itself instead, so every
//! launch that would write the same library contends for it, bundled or not, and a hung owner
//! keeps ownership until its process actually exits.

use std::fs::{self, File, TryLockError};
use std::io::{Read, Write};
use std::path::Path;

use super::{StoreError, paths};

/// The lock file inside the songs root. It keeps its inode across launches; never delete it.
const LOCK_FILE: &str = ".demo-desk.lock";

pub enum Claim {
    /// This process owns the songs directory. Keep the file alive for the whole run; the OS
    /// releases the lock when the process exits, including after a crash.
    Acquired(File),
    /// Another process owns it. The PID is advisory: it is only used to bring the owner forward.
    Occupied(Option<i32>),
}

/// Claim the production songs directory (`RUNE_DIRS_ROOT`-aware).
pub fn claim() -> Result<Claim, StoreError> {
    let root = paths::songs_root()?;
    claim_at(&root)
}

/// Claim the songs root at `root`, creating it first so the lock has a stable location.
fn claim_at(root: &Path) -> Result<Claim, StoreError> {
    fs::create_dir_all(root).map_err(|error| StoreError::io(root, error))?;
    let path = root.join(LOCK_FILE);
    claim_file(&path).map_err(|error| StoreError::io(path, error))
}

fn claim_file(path: &Path) -> std::io::Result<Claim> {
    // Keep the inode across launches; replacing the file could let two owners lock different
    // inodes. The OS releases the lock when its process exits, even after a crash.
    let mut file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => {
            // The PID is only used to request activation. The lock itself decides ownership,
            // including when the existing instance is still starting or has stopped responding.
            file.set_len(0)?;
            file.write_all(&std::process::id().to_be_bytes())?;
            Ok(Claim::Acquired(file))
        }
        Err(TryLockError::WouldBlock) => {
            let mut bytes = [0; 4];
            let pid = file
                .read_exact(&mut bytes)
                .ok()
                .map(|()| i32::from_be_bytes(bytes))
                .filter(|&pid| pid > 0);
            Ok(Claim::Occupied(pid))
        }
        Err(TryLockError::Error(error)) => Err(error),
    }
}

#[cfg(target_os = "macos")]
pub fn activate_owner(pid: i32) {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};

    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
        app.unhide();
        app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Claim, claim_at};
    use crate::testsupport::TempRoot;

    fn acquired(result: Result<Claim, crate::store::StoreError>) -> std::fs::File {
        match result {
            Ok(Claim::Acquired(file)) => file,
            Ok(Claim::Occupied(pid)) => panic!("expected the lock, owner was {pid:?}"),
            Err(error) => panic!("claim failed: {error}"),
        }
    }

    fn occupied(result: Result<Claim, crate::store::StoreError>) -> Option<i32> {
        match result {
            Ok(Claim::Occupied(pid)) => pid,
            Ok(Claim::Acquired(_)) => panic!("the same songs root was claimed twice"),
            Err(error) => panic!("claim failed: {error}"),
        }
    }

    #[test]
    fn a_second_claim_is_refused_and_names_the_owner() {
        let temp = TempRoot::new("session-claim");
        let first = acquired(claim_at(temp.path()));
        assert_eq!(
            occupied(claim_at(temp.path())),
            Some(std::process::id() as i32)
        );

        // Releasing the first owner (as process exit does) makes the next launch the owner.
        drop(first);
        let _second = acquired(claim_at(temp.path()));
    }

    #[test]
    fn a_live_recording_survives_a_refused_second_claim() {
        let temp = TempRoot::new("session-part");
        let part = temp
            .path()
            .join("CE7715B4-5100-4A05-B5A0-DE57FA4BD554")
            .join(".part")
            .join("recording.part");
        fs::create_dir_all(part.parent().unwrap_or(temp.path()))
            .unwrap_or_else(|error| panic!("create {}: {error}", part.display()));
        fs::write(&part, b"active take")
            .unwrap_or_else(|error| panic!("write {}: {error}", part.display()));

        let first = acquired(claim_at(temp.path()));
        assert!(occupied(claim_at(temp.path())).is_some());
        assert!(
            part.exists(),
            "a refused launch must not sweep the owner's in-flight recording"
        );

        // Dropping the owner is what a real process exit does; the file is still the recorder's
        // until the owning app finishes or the next launch's sweep runs.
        drop(first);
        assert!(part.exists());
    }
}
