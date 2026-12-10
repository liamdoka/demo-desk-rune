//! Opening macOS System Settings panes that Rune's `Tx::open_url` refuses.
//!
//! `Tx::open_url` only permits `http`, `https` and `mailto`, so the microphone pane's
//! `x-apple.systempreferences:` deep link never reaches the workspace. This module calls AppKit
//! directly instead: `NSWorkspace.sharedWorkspace.openURL:` accepts the settings URL scheme.
//!
//! Two pane URLs exist: macOS 13 Ventura moved Privacy & Security into System Settings and its
//! deep link is tried first; the pre-Ventura Security & Privacy URL is the fallback.

#![allow(unsafe_code)]

/// The Microphone pane on macOS 13 Ventura and later.
const MICROPHONE_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Microphone";
/// The same pane on macOS 12 and earlier.
const MICROPHONE_SETTINGS_LEGACY: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

/// Candidate pane URLs in the order they are tried.
pub(crate) const MICROPHONE_SETTINGS_URLS: [&str; 2] =
    [MICROPHONE_SETTINGS, MICROPHONE_SETTINGS_LEGACY];

/// Open the Privacy › Microphone pane. Returns whether a URL was opened; never launches a
/// settings pane in tests (only [`open_first`]'s selection logic is tested).
pub(crate) fn open_microphone_settings() -> bool {
    open_first(open_url)
}

/// The fallback rule: try each URL in order, stopping at the first that opens. A `false` answer
/// moves on to the next candidate, so an older macOS gets the legacy pane.
fn open_first(open: impl FnMut(&str) -> bool) -> bool {
    MICROPHONE_SETTINGS_URLS.iter().copied().any(open)
}

#[cfg(target_os = "macos")]
fn open_url(url: &str) -> bool {
    use objc2::rc::autoreleasepool;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::{NSString, NSURL};

    autoreleasepool(|_| {
        let text = NSString::from_str(url);
        let Some(url) = NSURL::URLWithString(&text) else {
            return false;
        };
        // SAFETY: `NSWorkspace` is an AppKit singleton; `sharedWorkspace` and `openURL:` are
        // documented class and instance methods that transfer no ownership.
        unsafe {
            let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            if workspace.is_null() {
                return false;
            }
            msg_send![workspace, openURL: &*url]
        }
    })
}

#[cfg(not(target_os = "macos"))]
fn open_url(_url: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tries_ventura_first_then_the_legacy_pane() {
        let mut seen = Vec::new();
        let opened = open_first(|url| {
            seen.push(url.to_string());
            url == MICROPHONE_SETTINGS_LEGACY
        });
        assert!(opened, "the legacy pane is the fallback");
        assert_eq!(seen, MICROPHONE_SETTINGS_URLS);
    }

    #[test]
    fn stops_at_the_first_pane_that_opens() {
        let mut seen = 0;
        assert!(open_first(|_| {
            seen += 1;
            true
        }));
        assert_eq!(seen, 1, "the first success ends the attempt list");
    }

    #[test]
    fn reports_failure_when_every_pane_is_refused() {
        let mut seen = 0;
        assert!(!open_first(|_| {
            seen += 1;
            false
        }));
        assert_eq!(seen, MICROPHONE_SETTINGS_URLS.len());
    }

    #[test]
    fn both_urls_target_the_microphone_privacy_pane() {
        for url in MICROPHONE_SETTINGS_URLS {
            assert!(
                url.starts_with("x-apple.systempreferences:"),
                "{url} is not a System Settings deep link"
            );
            assert!(
                url.ends_with("?Privacy_Microphone"),
                "{url} does not target the microphone pane"
            );
        }
    }
}
