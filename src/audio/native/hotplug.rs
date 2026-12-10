//! CoreAudio device-change notifications for an active take.
//!
//! The callback only sets a process-wide flag. An in-flight callback can outlive listener removal,
//! so the flag has static storage. Device additions and removals also interrupt a take when the
//! callback cannot identify which input changed.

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
    _registered: usize,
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
            registered += usize::from(status == 0);
        }
        Self {
            _registered: registered,
        }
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
            watcher._registered > 0,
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
