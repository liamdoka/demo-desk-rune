//! Device-change watching for a live take.
//!
//! Rune detects nothing on macOS input (`research/03-audio.md` §Capture), so a take survives an
//! unplug as silence. This module watches the HAL's system object for
//!
//! * `kAudioHardwarePropertyDevices` — a device was added or removed,
//! * `kAudioHardwarePropertyDefaultInputDevice` — the system pick changed,
//!
//! and flips one process-wide flag. The backend polls it from [`super::backend`]'s state reads
//! (the console polls at ~20 Hz) and turns the take into `Interrupted`.
//!
//! ## Why a C function pointer, not a block
//!
//! The brief's preferred shape is `AudioObjectAddPropertyListenerBlock` on a serial dispatch
//! queue. That needs `block2` + `dispatch2` + `objc2-core-audio`, none of which is a direct
//! dependency of this crate today (see the U05 report). `AudioObjectAddPropertyListener` is the
//! same notification with a plain C callback, available since 10.4, and it needs no dispatch
//! object: CoreAudio calls it on its own HAL thread. The listener only stores to an atomic, so the
//! thread it runs on does not matter.
//!
//! The callback deliberately borrows a `static` rather than an `Arc` we free in `Drop`: a listener
//! can already be in flight when it is removed, and freeing its client data would be a
//! use-after-free. The flag is per process because the app records one take at a time.
//!
//! ## Trade-off
//!
//! `kAudioHardwarePropertyDevices` fires for **any** device addition or removal, including one
//! that does not touch the take's input (plugging in headphones). This listener does not read the
//! property payload, so such an event interrupts the take too. That is the pessimistic half of the
//! brief's "never heal in place" rule and is deliberate: a wrong interruption loses 30 seconds of
//! audio, a wrong continuation silently records from nowhere. Refining it needs
//! `AudioObjectGetPropertyData` + a UID comparison, which is the next step if this proves noisy.

use std::sync::atomic::{AtomicBool, Ordering};

/// `kAudioObjectSystemObject`.
const SYSTEM_OBJECT: u32 = 1;
/// `kAudioObjectPropertyScopeGlobal` (`'glob'`).
const SCOPE_GLOBAL: u32 = 0x676c_6f62;
/// `kAudioObjectPropertyElementMain`.
const ELEMENT_MAIN: u32 = 0;
/// `kAudioHardwarePropertyDevices` (`'dev#'`).
const HARDWARE_DEVICES: u32 = 0x6465_7623;
/// `kAudioHardwarePropertyDefaultInputDevice` (`'dIn '`).
const DEFAULT_INPUT_DEVICE: u32 = 0x6449_6e20;

/// Set by the HAL listener, read (and cleared) by the capture backend.
static CHANGED: AtomicBool = AtomicBool::new(false);

/// Mirrors CoreAudio's `AudioObjectPropertyAddress`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

const WATCHED: [PropertyAddress; 2] = [
    PropertyAddress {
        selector: HARDWARE_DEVICES,
        scope: SCOPE_GLOBAL,
        element: ELEMENT_MAIN,
    },
    PropertyAddress {
        selector: DEFAULT_INPUT_DEVICE,
        scope: SCOPE_GLOBAL,
        element: ELEMENT_MAIN,
    },
];

/// `AudioObjectPropertyListenerProc`.
type ListenerProc =
    unsafe extern "C" fn(u32, u32, *const PropertyAddress, *mut std::ffi::c_void) -> i32;

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectAddPropertyListener(
        object: u32,
        address: *const PropertyAddress,
        listener: ListenerProc,
        data: *mut std::ffi::c_void,
    ) -> i32;
    fn AudioObjectRemovePropertyListener(
        object: u32,
        address: *const PropertyAddress,
        listener: ListenerProc,
        data: *mut std::ffi::c_void,
    ) -> i32;
}

/// The HAL callback. Returning anything but 0 is a bug, so it always returns 0.
unsafe extern "C" fn on_device_change(
    _object: u32,
    _count: u32,
    _addresses: *const PropertyAddress,
    _data: *mut std::ffi::c_void,
) -> i32 {
    CHANGED.store(true, Ordering::Release);
    0
}

/// Registered HAL listeners for one take. Dropping it unregisters both.
pub struct Watcher {
    /// How many of [`WATCHED`] were accepted by CoreAudio. Partial registration is harmless: one
    /// signal is enough to interrupt a take.
    registered: usize,
}

impl Watcher {
    /// Register the system-object listeners and clear any stale change from a previous take.
    pub fn start() -> Self {
        CHANGED.store(false, Ordering::Release);
        let mut registered = 0;
        for address in &WATCHED {
            // SAFETY: the address is a live, correctly laid-out static and the callback matches
            // `AudioObjectPropertyListenerProc`. Client data is null because the callback only
            // touches the module's own atomic.
            let status = unsafe {
                AudioObjectAddPropertyListener(
                    SYSTEM_OBJECT,
                    address,
                    on_device_change,
                    std::ptr::null_mut(),
                )
            };
            if status == 0 {
                registered += 1;
            }
        }
        Self { registered }
    }

    /// Whether CoreAudio accepted at least one listener. When false the take still ends on
    /// `AudioInputState::DeviceLost`, just not on a default-device swap.
    pub fn is_registered(&self) -> bool {
        self.registered > 0
    }

    /// Has anything changed since the last check? Clears the flag.
    pub fn take_change(&self) -> bool {
        CHANGED.swap(false, Ordering::AcqRel)
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        for address in &WATCHED {
            // SAFETY: same address/proc/data as registration, and removal is idempotent enough to
            // be safe after a partial registration.
            let _ = unsafe {
                AudioObjectRemovePropertyListener(
                    SYSTEM_OBJECT,
                    address,
                    on_device_change,
                    std::ptr::null_mut(),
                )
            };
        }
    }
}

/// Clear the flag without registering anything (used by tests and by `cancel`).
pub fn clear() {
    CHANGED.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::Watcher;
    use std::sync::atomic::Ordering;

    /// One test, not two: CoreAudio rejects a second registration of the same
    /// (object, address, proc, data) tuple, so two parallel tests would fight over it.
    #[test]
    fn watcher_registers_reports_changes_and_cleans_up() {
        let watcher = Watcher::start();
        assert!(
            watcher.is_registered(),
            "the HAL should accept a system-object listener on this machine"
        );
        // Raise the flag the same way the HAL callback does.
        super::CHANGED.store(true, Ordering::Release);
        assert!(watcher.take_change(), "the first read reports the change");
        assert!(!watcher.take_change(), "and the flag is cleared");
        drop(watcher);
        super::clear();
    }
}
