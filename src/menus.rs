//! Native menus and command shortcuts.
//!
//! Menu items call `crate::actions::*` so the menu, toolbar and keyboard cannot drift.
//!
//! [`COMMANDS`] is the shipped shortcut map as data: [`items`] builds the native menu from it and
//! the headless tests read it directly (AppKit key equivalents cannot be pressed in a test).
//! [`crate::shortcuts`] may override a command's key and [`items_for`] reflects it; the app rebuilds
//! the menu through `AppHandle::set_menu` when that map changes. Everything else here is static;
//! an item whose checked/enabled state depends on `AppState` needs a rebuild from this table, not a
//! second map.
//!
//! Edit's Undo ⌘Z / Redo ⇧⌘Z are **not** items here. Rune's supported way to defer to the focused
//! field is `App::standard_menus()`, which installs the standard Edit items and routes their key
//! through the window. [`crate::keys::on_key_capture`] first offers ⌘Z to current sheet chord
//! history when the sheet is focused; otherwise a focused `TextEdit` handles its own history.
//! A custom ⌘Z item would claim the equivalent from the standard item and bypass the field.

use rune::{MenuItem, Shortcut, Tx};

use crate::app::AppState;
use crate::shortcuts::Shortcuts;

/// One row of the shipped shortcut map.
pub struct Command {
    /// Stable command id, used for persisted overrides and menu item ids.
    pub id: &'static str,
    /// The menu item's title (and its a11y label). Never empty.
    pub title: &'static str,
    /// The top-level menu it goes in, or `None` for the application menu (Rune's default),
    /// where macOS puts About, Settings… and Quit. Rune places File before Edit and the app's
    /// other menus (View, Song) between Edit and Window; see
    /// `native_menu::standard::top_index`.
    pub menu: Option<&'static str>,
    /// The shipped key equivalent, as Rune's [`Shortcut`] parses it. Command chords only:
    /// Space, Delete and Return are bare keys and must never be menu equivalents.
    pub shortcut: &'static str,
    /// The one action function the menu, a toolbar button and a key binding share.
    pub action: fn(&mut AppState, &mut Tx),
}

/// The shipped map, in menu order.
pub const COMMANDS: &[Command] = &[
    Command {
        id: "file.new-song",
        title: "New Song",
        menu: Some("File"),
        shortcut: "cmd+n",
        action: crate::actions::new_song,
    },
    Command {
        id: "file.import-screenshot",
        title: "Import Screenshot…",
        menu: Some("File"),
        shortcut: "shift+cmd+i",
        action: crate::ui::import::choose,
    },
    Command {
        id: "file.save",
        title: "Save",
        menu: Some("File"),
        shortcut: "cmd+s",
        action: crate::actions::save_now,
    },
    Command {
        id: "app.settings",
        title: "Settings…",
        // The application menu: macOS puts Settings… next to About, never in File.
        menu: None,
        shortcut: "cmd+,",
        action: crate::actions::open_settings,
    },
    Command {
        id: "file.export-lyrics",
        title: "Export Lyrics…",
        menu: Some("File"),
        shortcut: "cmd+e",
        action: crate::actions::export_lyrics,
    },
    Command {
        id: "view.focus-mode",
        title: "Focus Mode",
        menu: Some("View"),
        shortcut: "shift+cmd+f",
        action: crate::actions::toggle_focus_mode,
    },
    Command {
        id: "view.search-songs",
        title: "Search Songs",
        menu: Some("View"),
        shortcut: "cmd+f",
        action: search_songs,
    },
    Command {
        id: "song.details",
        title: "Song Details…",
        menu: Some("Song"),
        shortcut: "cmd+i",
        action: crate::actions::song_details,
    },
    Command {
        id: "song.add-chord",
        title: "Add Chord…",
        menu: Some("Song"),
        shortcut: "cmd+k",
        action: crate::actions::add_chord,
    },
    Command {
        id: "song.record",
        title: "Record",
        menu: Some("Song"),
        shortcut: "cmd+r",
        action: crate::actions::toggle_record,
    },
];

/// The native menu's custom items, for `App::menu_item` (startup) or `AppHandle::set_menu`
/// (a rebuild). Folding them in one at a time keeps this unit out of `main.rs`:
///
/// ```ignore
/// let app = menus::items().into_iter().fold(app, rune::App::menu_item);
/// ```
pub fn items() -> Vec<MenuItem<AppState>> {
    items_for(&Shortcuts::default())
}

/// The menu built from `shortcuts`' effective keys.
pub fn items_for(shortcuts: &Shortcuts) -> Vec<MenuItem<AppState>> {
    COMMANDS
        .iter()
        .map(|command| native_item(command, shortcuts.shortcut(command)))
        .collect()
}

/// The command with this title, for the tests and for a toolbar that wants the same action.
#[cfg(test)]
pub fn command(title: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|command| command.title == title)
}

fn native_item(command: &Command, shortcut: Option<Shortcut>) -> MenuItem<AppState> {
    // `keys_first` is what lets a focused shortcut recorder capture a Cmd chord before AppKit
    // hands it to the menu; an unconsumed press still reaches the item as its fallback.
    let action = command.action;
    let mut item = MenuItem::with_action(command.title, move |s: &mut AppState, tx: &mut Tx| {
        if !crate::ui::import::owns_input(s, tx) {
            action(s, tx);
        }
    })
    .id(command.id)
    .keys_first();
    if let Some(menu) = command.menu {
        item = item.menu(menu);
    }
    if let Some(shortcut) = shortcut {
        item = item.key_equivalent(shortcut);
    }
    item
}

/// Parsed lazily for the same reason the table is data: one place to read the shortcuts.
///
/// A typo in [`COMMANDS`] must not trap at launch (the menu is not worth a crash), so an
/// unparseable string simply leaves the item without an equivalent; the test asserts every row
/// parses, which keeps that fallback unreachable in a shipped build.
#[cfg(test)]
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

    /// The table, verbatim: menu, title, command id, shortcut, in menu order.
    const SHIPPED: &[(&str, &str, &str, &str)] = &[
        ("File", "New Song", "file.new-song", "cmd+n"),
        (
            "File",
            "Import Screenshot…",
            "file.import-screenshot",
            "shift+cmd+i",
        ),
        ("File", "Save", "file.save", "cmd+s"),
        ("App", "Settings…", "app.settings", "cmd+,"),
        ("File", "Export Lyrics…", "file.export-lyrics", "cmd+e"),
        ("View", "Focus Mode", "view.focus-mode", "shift+cmd+f"),
        ("View", "Search Songs", "view.search-songs", "cmd+f"),
        ("Song", "Song Details…", "song.details", "cmd+i"),
        ("Song", "Add Chord…", "song.add-chord", "cmd+k"),
        ("Song", "Record", "song.record", "cmd+r"),
    ];

    #[test]
    fn menu_items_have_titles_and_shortcuts() {
        assert_eq!(COMMANDS.len(), SHIPPED.len(), "the shipped map, no more");

        let mut seen = std::collections::HashSet::new();
        let mut ids = std::collections::HashSet::new();
        for (command, (menu, title, id, equivalent)) in COMMANDS.iter().zip(SHIPPED) {
            assert_eq!(
                command.menu.unwrap_or("App"),
                *menu,
                "the app menu is None, the rest are named"
            );
            assert_eq!(command.title, *title);
            assert_eq!(command.id, *id);
            assert!(ids.insert(command.id), "{} repeats an id", command.title);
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
