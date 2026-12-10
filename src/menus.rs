//! Native menus and command shortcuts.
//!
//! Menu items call `crate::actions::*` so the menu, toolbar and keyboard cannot drift.
//!
//! [`COMMANDS`] is the shipped shortcut map as data: [`items`] builds the native menu from it and
//! the headless tests read it directly (AppKit key equivalents cannot be pressed in a test).
//! Everything here is static; an item whose checked/enabled state depends on `AppState` needs
//! `AppHandle::set_menu` rebuilt from this table by whoever owns that state, not a second map.
//!
//! Edit's Undo ⌘Z / Redo ⇧⌘Z are **not** items here. Rune's supported way to defer to the focused
//! field is `App::standard_menus()`, which installs the standard Edit items and routes their key
//! through the window. [`crate::keys::on_key_capture`] first offers ⌘Z to current sheet chord
//! history when the sheet is focused; otherwise a focused `TextEdit` handles its own history.
//! A custom ⌘Z item would claim the equivalent from the standard item and bypass the field.

use rune::{MenuItem, Shortcut, Tx};

use crate::app::AppState;

/// One row of the shipped shortcut map.
pub struct Command {
    /// The menu item's title (and its a11y label). Never empty.
    pub title: &'static str,
    /// The top-level menu it goes in, or `None` for the application menu (Rune's default),
    /// where macOS puts About, Settings… and Quit. Rune places File before Edit and the app's
    /// other menus (View, Song) between Edit and Window; see
    /// `native_menu::standard::top_index`.
    pub menu: Option<&'static str>,
    /// The key equivalent, as Rune's [`Shortcut`] parses it. Command chords only: Space, Delete
    /// and Return are bare keys and must never be menu equivalents.
    pub shortcut: &'static str,
    /// The one action function the menu, a toolbar button and a key binding share.
    pub action: fn(&mut AppState, &mut Tx),
    /// Let the window's key handling see the chord first (focused field, modals, `on_key`) and
    /// run this item only if nothing took it. For items that must not steal a chord a field
    /// already uses; none of the shipped ⌘ items do.
    pub keys_first: bool,
}

/// The shipped map, in menu order.
pub const COMMANDS: &[Command] = &[
    Command {
        title: "New Song",
        menu: Some("File"),
        shortcut: "cmd+n",
        action: crate::actions::new_song,
        keys_first: false,
    },
    Command {
        title: "Save",
        menu: Some("File"),
        shortcut: "cmd+s",
        action: crate::actions::save_now,
        keys_first: false,
    },
    Command {
        title: "Settings…",
        // The application menu: macOS puts Settings… next to About, never in File.
        menu: None,
        shortcut: "cmd+,",
        action: crate::actions::open_settings,
        keys_first: false,
    },
    Command {
        title: "Export Lyrics…",
        menu: Some("File"),
        shortcut: "cmd+e",
        action: crate::actions::export_lyrics,
        keys_first: false,
    },
    Command {
        title: "Focus Mode",
        menu: Some("View"),
        shortcut: "shift+cmd+f",
        action: crate::actions::toggle_focus_mode,
        keys_first: false,
    },
    Command {
        title: "Search Songs",
        menu: Some("View"),
        shortcut: "cmd+f",
        action: search_songs,
        keys_first: false,
    },
    Command {
        title: "Song Details…",
        menu: Some("Song"),
        shortcut: "cmd+i",
        action: crate::actions::song_details,
        keys_first: false,
    },
    Command {
        title: "Add Chord…",
        menu: Some("Song"),
        shortcut: "cmd+k",
        action: crate::actions::add_chord,
        keys_first: false,
    },
    Command {
        title: "Record",
        menu: Some("Song"),
        shortcut: "cmd+r",
        action: crate::actions::toggle_record,
        keys_first: false,
    },
];

/// The native menu's custom items, for `App::menu_item` (startup) or `AppHandle::set_menu`
/// (a rebuild). Folding them in one at a time keeps this unit out of `main.rs`:
///
/// ```ignore
/// let app = menus::items().into_iter().fold(app, rune::App::menu_item);
/// ```
pub fn items() -> Vec<MenuItem<AppState>> {
    COMMANDS.iter().map(native_item).collect()
}

/// The command with this title, for the tests and for a toolbar that wants the same action.
#[cfg(test)]
pub fn command(title: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|command| command.title == title)
}

fn native_item(command: &Command) -> MenuItem<AppState> {
    let mut item = MenuItem::new(command.title, command.action);
    if let Some(menu) = command.menu {
        item = item.menu(menu);
    }
    if let Some(shortcut) = shortcut(command.shortcut) {
        item = item.key_equivalent(shortcut);
    }
    if command.keys_first {
        item = item.keys_first();
    }
    item
}

/// Parsed lazily for the same reason the table is data: one place to read the shortcuts.
///
/// A typo in [`COMMANDS`] must not trap at launch (the menu is not worth a crash), so an
/// unparseable string simply leaves the item without an equivalent; the test asserts every row
/// parses, which keeps that fallback unreachable in a shipped build.
fn shortcut(text: &str) -> Option<Shortcut> {
    text.parse().ok()
}

/// ⌘F: put the caret in the library search from anywhere, including the sheet and Focus Mode.
///
/// Focus Mode collapses the sidebar, so the field does not exist to focus; leave it first, then
/// hand off to the library's own verb.
fn search_songs(s: &mut AppState, tx: &mut Tx) {
    if crate::ui::shell::focus_mode_active(s) {
        crate::actions::toggle_focus_mode(s, tx);
    }
    crate::actions::find_in_library(s, tx);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The brief's table, verbatim: menu, title, shortcut, in menu order.
    const SHIPPED: &[(&str, &str, &str)] = &[
        ("File", "New Song", "cmd+n"),
        ("File", "Save", "cmd+s"),
        ("App", "Settings…", "cmd+,"),
        ("File", "Export Lyrics…", "cmd+e"),
        ("View", "Focus Mode", "shift+cmd+f"),
        ("View", "Search Songs", "cmd+f"),
        ("Song", "Song Details…", "cmd+i"),
        ("Song", "Add Chord…", "cmd+k"),
        ("Song", "Record", "cmd+r"),
    ];

    #[test]
    fn menu_items_have_titles_and_shortcuts() {
        assert_eq!(COMMANDS.len(), SHIPPED.len(), "the shipped map, no more");

        let mut seen = std::collections::HashSet::new();
        for (command, (menu, title, equivalent)) in COMMANDS.iter().zip(SHIPPED) {
            assert_eq!(
                command.menu.unwrap_or("App"),
                *menu,
                "the app menu is None, the rest are named"
            );
            assert_eq!(command.title, *title);
            assert_eq!(command.shortcut, *equivalent);
            assert!(
                !command.title.trim().is_empty(),
                "a11y: every item carries a title, never a bare icon"
            );

            let parsed = shortcut(command.shortcut)
                .unwrap_or_else(|| panic!("{} is not a valid Shortcut", command.shortcut));
            assert!(
                parsed.to_string().contains("super+"),
                "{} is a Command chord on macOS",
                command.shortcut
            );
            for bare in ["space", "delete", "enter", "return"] {
                assert!(
                    !parsed.to_string().contains(bare),
                    "{} must never be a menu key equivalent",
                    command.shortcut
                );
            }
            assert!(
                seen.insert(parsed.to_string()),
                "{} is claimed twice",
                command.shortcut
            );
        }

        // The items are built from exactly this table, so the native menu cannot grow an
        // unlabelled or unshortcutted item the tests do not know about.
        assert_eq!(items().len(), COMMANDS.len());
        assert!(command("Record").is_some());
        assert!(command("No Such Item").is_none());
    }
}
