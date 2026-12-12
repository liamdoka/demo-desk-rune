//! User-editable menu shortcuts.
//!
//! The shipped [`COMMANDS`](crate::menus::COMMANDS) table keeps the defaults; this module owns
//! the persisted overrides (`"mod+n"`, `"none"`), the per-command recorders Settings draws, and
//! the native-menu refresh. The table stays the single source for menu order, titles and actions.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rune::{Shortcut, ShortcutError, Tx};
use rune_kit::ShortcutRecorderState;

use crate::app::AppState;
use crate::menus::{COMMANDS, Command};
use crate::store::Prefs;

/// Shortcuts a menu command may not take because another surface owns them.
///
/// Standard Edit items live in Rune's own menu and win over custom items; the OS owns the window,
/// app-switcher and screenshot chords. The bare keys are fixed context keys, not menu commands.
const RESERVED: &[&str] = &[
    "mod+z",
    "mod+shift+z",
    "mod+x",
    "mod+c",
    "mod+v",
    "mod+a",
    "mod+w",
    "mod+q",
    "mod+h",
    "mod+m",
    "mod+tab",
    "mod+space",
    "mod+backquote",
    "mod+shift+3",
    "mod+shift+4",
    "mod+shift+5",
    "ctrl+mod+f",
    "f6",
    "space",
    "escape",
    "enter",
    "delete",
    "f2",
];

/// Every menu shortcut, its persisted overrides, and the recorders Settings draws.
///
/// `menu_revision` changes on every edit; [`sync_menu`] applies it to the native menu on the next
/// frame. That delay lets the settings view update in the same event that recorded the key.
#[derive(Clone, Debug)]
pub struct Shortcuts {
    overrides: BTreeMap<String, String>,
    recorders: BTreeMap<&'static str, ShortcutRecorderState>,
    menu_revision: u64,
    menu_applied: u64,
    prefs_path: Option<PathBuf>,
    save_error: Option<String>,
    menu_error: Option<String>,
}

impl Default for Shortcuts {
    fn default() -> Self {
        let mut shortcuts = Self {
            overrides: BTreeMap::new(),
            recorders: BTreeMap::new(),
            menu_revision: 0,
            menu_applied: 0,
            prefs_path: None,
            save_error: None,
            menu_error: None,
        };
        shortcuts.rebuild_recorders();
        shortcuts
    }
}

impl Shortcuts {
    /// Load saved overrides, dropping unknown commands, unparseable keys and conflicts.
    ///
    /// A sanitized override that is dropped here stays in `Prefs` until the next edit writes the
    /// cleaned map; the menu and Settings always show the validated state.
    pub fn load(prefs: &Prefs) -> Self {
        let saved = prefs.shortcuts();
        let mut shortcuts = Self::default();
        for command in COMMANDS {
            let Some(spec) = saved.get(command.id) else {
                continue;
            };
            if spec.eq_ignore_ascii_case("none") {
                shortcuts
                    .overrides
                    .insert(command.id.to_owned(), "none".to_owned());
                continue;
            }
            let Ok(shortcut) = spec.parse::<Shortcut>() else {
                continue;
            };
            if shortcuts.conflict_reason(command.id, &shortcut).is_some()
                || Some(&shortcut) == default_shortcut(command).as_ref()
            {
                continue;
            }
            shortcuts
                .overrides
                .insert(command.id.to_owned(), persisted_spec(&shortcut));
        }
        shortcuts.rebuild_recorders();
        if !shortcuts.overrides.is_empty() {
            shortcuts.menu_revision = 1;
        }
        shortcuts
    }

    /// The effective shortcut for `command`, or `None` when unbound.
    pub fn shortcut(&self, command: &Command) -> Option<Shortcut> {
        match self.overrides.get(command.id).map(String::as_str) {
            Some(spec) if spec.eq_ignore_ascii_case("none") => None,
            Some(spec) => spec.parse().ok().or_else(|| default_shortcut(command)),
            None => default_shortcut(command),
        }
    }

    pub fn is_custom(&self, id: &str) -> bool {
        self.overrides.contains_key(id)
    }

    pub fn has_overrides(&self) -> bool {
        !self.overrides.is_empty()
    }

    /// Whether any row is recording: [`crate::keys::on_key_capture`] then leaves every key to the
    /// focused recorder instead of running the fixed bare-key map.
    pub fn recording(&self) -> bool {
        self.recorders
            .values()
            .any(ShortcutRecorderState::is_recording)
    }

    /// End any active capture without changing its command. Leaving the Shortcuts page or
    /// Settings must not leave the window key map deferred to an unmounted recorder.
    pub fn cancel_recording(&mut self) {
        for state in self.recorders.values_mut() {
            if state.is_recording() {
                state.cancel();
            }
        }
    }

    pub fn recorder(&self, id: &str) -> Option<&ShortcutRecorderState> {
        self.recorders.get(id)
    }

    pub fn recorder_mut(&mut self, id: &'static str) -> &mut ShortcutRecorderState {
        self.recorders.entry(id).or_default()
    }

    /// The inline error shown on the Shortcuts page, if any.
    pub fn error(&self) -> Option<&str> {
        self.save_error.as_deref().or(self.menu_error.as_deref())
    }

    /// Point persistence at one JSON file, for tests.
    #[cfg(test)]
    pub fn set_prefs_path(&mut self, path: PathBuf) {
        self.prefs_path = Some(path);
    }

    fn rebuild_recorders(&mut self) {
        let recorders = COMMANDS
            .iter()
            .map(|command| {
                (
                    command.id,
                    ShortcutRecorderState::new(self.shortcut(command)),
                )
            })
            .collect();
        self.recorders = recorders;
    }

    fn conflict_reason(&self, id: &str, shortcut: &Shortcut) -> Option<String> {
        if RESERVED
            .iter()
            .any(|spec| spec.parse::<Shortcut>().ok().as_ref() == Some(shortcut))
        {
            return Some("a fixed app or macOS shortcut".to_owned());
        }
        COMMANDS
            .iter()
            .filter(|command| command.id != id)
            .find(|command| self.shortcut(command).as_ref() == Some(shortcut))
            .map(|command| command.title.to_owned())
    }

    fn persist(&mut self) {
        let result = match &self.prefs_path {
            Some(path) => Prefs::at(path.clone()).set_shortcuts(&self.overrides),
            None => Prefs::open().set_shortcuts(&self.overrides),
        };
        if let Err(error) = result {
            self.save_error = Some(format!("Could not save shortcuts: {error}"));
        }
    }

    fn edited(&mut self) {
        self.persist();
        self.menu_revision = self.menu_revision.wrapping_add(1);
    }
}

/// Apply one recorder result. `None` unbinds the command; the default is restored by Reset.
pub fn change(
    s: &mut AppState,
    id: &'static str,
    next: Option<&Shortcut>,
    tx: &mut Tx,
) -> Result<(), ShortcutError> {
    let Some(command) = COMMANDS.iter().find(|command| command.id == id) else {
        return Err(ShortcutError::InvalidAccelerator(id.to_owned()));
    };
    match next {
        Some(shortcut) => {
            shortcut.require_modifier()?;
            if let Some(reason) = s.shortcuts.conflict_reason(id, shortcut) {
                let keys = shortcut.menu_keycaps().join("");
                s.overlays
                    .toast(format!("{keys} is already used by {reason}."));
                return Err(ShortcutError::Conflict);
            }
            if Some(shortcut) == default_shortcut(command).as_ref() {
                s.shortcuts.overrides.remove(id);
            } else {
                s.shortcuts
                    .overrides
                    .insert(id.to_owned(), persisted_spec(shortcut));
            }
        }
        None => {
            s.shortcuts
                .overrides
                .insert(id.to_owned(), "none".to_owned());
        }
    }
    s.shortcuts.save_error = None;
    s.shortcuts.menu_error = None;
    s.shortcuts.edited();
    tx.instant();
    Ok(())
}

/// Restore one command's shipped shortcut, unless another command has since taken it.
pub fn reset_one(s: &mut AppState, id: &'static str) {
    let Some(command) = COMMANDS.iter().find(|command| command.id == id) else {
        return;
    };
    if let Some(default) = default_shortcut(command)
        && let Some(reason) = s.shortcuts.conflict_reason(id, &default)
    {
        let keys = default.menu_keycaps().join("");
        s.overlays
            .toast(format!("Cannot reset {keys}: it is used by {reason}."));
        return;
    }
    s.shortcuts.overrides.remove(id);
    let shortcut = s.shortcuts.shortcut(command);
    s.shortcuts
        .recorders
        .insert(id, ShortcutRecorderState::new(shortcut));
    s.shortcuts.save_error = None;
    s.shortcuts.menu_error = None;
    s.shortcuts.edited();
}

/// Restore every shipped shortcut and clear the stored overrides.
pub fn reset_all(s: &mut AppState) {
    s.shortcuts.overrides.clear();
    s.shortcuts.rebuild_recorders();
    s.shortcuts.save_error = None;
    s.shortcuts.menu_error = None;
    s.shortcuts.edited();
}

/// Push pending shortcut edits into the native menu. Runs from the app poll.
pub fn sync_menu(s: &mut AppState) {
    if s.shortcuts.menu_revision == s.shortcuts.menu_applied {
        return;
    }
    s.shortcuts.menu_applied = s.shortcuts.menu_revision;
    let items = crate::menus::items_for(&s.shortcuts);
    let Some(handle) = s.handle.as_ref() else {
        return;
    };
    match handle.set_menu(items) {
        Ok(()) => s.shortcuts.menu_error = None,
        Err(error) => {
            s.shortcuts.menu_error = Some(format!("Could not update the menu: {error}"));
        }
    }
}

fn default_shortcut(command: &Command) -> Option<Shortcut> {
    command.shortcut.parse().ok()
}

/// Persist the platform-primary modifier as `mod` so a future non-Mac build reads the same
/// intent (Rune resolves it to Ctrl there). Explicit Ctrl/Cmd combinations keep their order.
fn persisted_spec(shortcut: &Shortcut) -> String {
    let spec = shortcut.to_string();
    if cfg!(target_os = "macos") {
        spec.replacen("super+", "mod+", 1)
    } else {
        spec
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testsupport::TempRoot;

    fn prefs(root: &TempRoot) -> Prefs {
        Prefs::at(root.path().join("prefs.json"))
    }

    fn command(id: &str) -> &'static Command {
        COMMANDS
            .iter()
            .find(|command| command.id == id)
            .unwrap_or_else(|| panic!("{id} is a command"))
    }

    fn key(spec: &str) -> Shortcut {
        spec.parse()
            .unwrap_or_else(|error| panic!("{spec}: {error}"))
    }

    fn state(root: &TempRoot) -> AppState {
        let mut state = AppState::default();
        state
            .shortcuts
            .set_prefs_path(root.path().join("prefs.json"));
        state
    }

    #[test]
    fn defaults_match_the_menu_table_and_stay_unique() {
        let shortcuts = Shortcuts::default();
        let mut seen = std::collections::HashSet::new();
        for command in COMMANDS {
            let shortcut = shortcuts
                .shortcut(command)
                .unwrap_or_else(|| panic!("{} has a default", command.title));
            assert!(
                seen.insert(shortcut.clone()),
                "{} repeats a key",
                command.title
            );
        }
    }

    #[test]
    fn an_override_is_saved_and_becomes_effective() {
        let root = TempRoot::new("shortcuts-save");
        let mut state = state(&root);
        change(
            &mut state,
            "file.save",
            Some(&key("mod+shift+s")),
            &mut Tx::default(),
        )
        .expect("a free chord is accepted");

        let save = command("file.save");
        assert_eq!(
            state.shortcuts.shortcut(save),
            Some(key("mod+shift+s")),
            "the new chord is effective"
        );
        assert!(state.shortcuts.is_custom(save.id));
        assert_eq!(
            prefs(&root)
                .shortcuts()
                .get("file.save")
                .and_then(|spec| spec.parse::<Shortcut>().ok()),
            Some(key("mod+shift+s"))
        );
        assert_eq!(
            state.shortcuts.menu_revision, 1,
            "the menu is rebuilt on the next frame"
        );
    }

    #[test]
    fn the_menu_uses_the_effective_shortcut() {
        let root = TempRoot::new("shortcuts-menu");
        let mut state = state(&root);
        change(
            &mut state,
            "file.save",
            Some(&key("mod+shift+s")),
            &mut Tx::default(),
        )
        .expect("free");
        let items = crate::menus::items_for(&state.shortcuts);
        let save = crate::menus::COMMANDS
            .iter()
            .position(|command| command.id == "file.save")
            .expect("Save is in the table");
        assert_eq!(
            items[save].key_equivalent_shortcut(),
            Some(&key("mod+shift+s"))
        );

        change(&mut state, "file.save", None, &mut Tx::default()).expect("unbind");
        let items = crate::menus::items_for(&state.shortcuts);
        assert_eq!(items[save].key_equivalent_shortcut(), None);
    }

    #[test]
    fn conflicts_and_reserved_keys_are_refused() {
        let root = TempRoot::new("shortcuts-conflicts");
        let mut state = state(&root);
        let before = state.shortcuts.shortcut(command("file.save"));

        let error = change(
            &mut state,
            "file.save",
            Some(&key("mod+n")),
            &mut Tx::default(),
        )
        .expect_err("New Song owns Cmd+N");
        assert_eq!(error, ShortcutError::Conflict);
        assert_eq!(state.shortcuts.shortcut(command("file.save")), before);

        for spec in ["mod+c", "mod+w", "f2", "f6"] {
            let error = change(
                &mut state,
                "file.save",
                Some(&key(spec)),
                &mut Tx::default(),
            )
            .expect_err("{spec} is reserved");
            assert_eq!(error, ShortcutError::Conflict, "{spec}");
        }
        assert!(!state.shortcuts.has_overrides(), "nothing was stored");
    }

    #[test]
    fn clearing_unbinds_and_reset_restores_defaults() {
        let root = TempRoot::new("shortcuts-reset");
        let mut state = state(&root);
        let save = command("file.save");

        change(
            &mut state,
            save.id,
            Some(&key("mod+shift+s")),
            &mut Tx::default(),
        )
        .expect("free");
        change(&mut state, save.id, None, &mut Tx::default()).expect("unbind");
        assert_eq!(state.shortcuts.shortcut(save), None);
        assert_eq!(
            prefs(&root)
                .shortcuts()
                .get("file.save")
                .map(String::as_str),
            Some("none")
        );

        reset_one(&mut state, save.id);
        assert_eq!(state.shortcuts.shortcut(save), default_shortcut(save));
        assert!(!state.shortcuts.is_custom(save.id));
        assert_eq!(prefs(&root).shortcuts().get("file.save"), None);
    }

    #[test]
    fn load_drops_unknown_invalid_and_conflicting_overrides() {
        let root = TempRoot::new("shortcuts-load");
        let mut file = prefs(&root);
        let saved = BTreeMap::from([
            ("file.save".to_owned(), "mod+shift+s".to_owned()),
            ("file.new-song".to_owned(), "not-a-key".to_owned()),
            ("song.record".to_owned(), "mod+shift+s".to_owned()),
            ("song.details".to_owned(), "none".to_owned()),
            ("removed.command".to_owned(), "mod+shift+l".to_owned()),
        ]);
        file.set_shortcuts(&saved).expect("prefs write");

        let shortcuts = Shortcuts::load(&file);
        assert_eq!(
            shortcuts.shortcut(command("file.save")),
            Some(key("mod+shift+s"))
        );
        assert_eq!(
            shortcuts.shortcut(command("file.new-song")),
            default_shortcut(command("file.new-song")),
            "an unparseable override falls back to the default"
        );
        assert_eq!(
            shortcuts.shortcut(command("song.record")),
            default_shortcut(command("song.record")),
            "a conflicting override is dropped"
        );
        assert_eq!(
            shortcuts.shortcut(command("song.details")),
            None,
            "a saved unbind loads as unassigned"
        );
        assert_eq!(shortcuts.menu_revision, 1, "saved changes rebuild the menu");
    }

    #[test]
    fn a_change_marks_the_menu_for_one_rebuild() {
        let root = TempRoot::new("shortcuts-menu-sync");
        let mut state = state(&root);
        sync_menu(&mut state);
        let applied = state.shortcuts.menu_applied;
        change(
            &mut state,
            "file.save",
            Some(&key("mod+shift+s")),
            &mut Tx::default(),
        )
        .expect("free");
        assert!(state.shortcuts.menu_revision > applied);
        sync_menu(&mut state);
        assert_eq!(state.shortcuts.menu_applied, state.shortcuts.menu_revision);
    }

    #[test]
    fn reset_refuses_a_default_another_command_has_taken() {
        let root = TempRoot::new("shortcuts-reset-conflict");
        let mut state = state(&root);
        change(
            &mut state,
            "file.new-song",
            Some(&key("mod+shift+n")),
            &mut Tx::default(),
        )
        .expect("moving New Song frees Cmd+N");
        change(
            &mut state,
            "file.save",
            Some(&key("mod+n")),
            &mut Tx::default(),
        )
        .expect("Save takes the freed chord");

        reset_one(&mut state, "file.new-song");
        assert!(
            state.shortcuts.is_custom("file.new-song"),
            "the refused reset keeps New Song's override"
        );
        assert_eq!(
            state.shortcuts.shortcut(command("file.save")),
            Some(key("mod+n")),
            "Save keeps the chord"
        );

        reset_all(&mut state);
        assert_eq!(
            state.shortcuts.shortcut(command("file.new-song")),
            default_shortcut(command("file.new-song"))
        );
    }

    #[test]
    fn reset_all_clears_every_override() {
        let root = TempRoot::new("shortcuts-reset-all");
        let mut state = state(&root);
        change(
            &mut state,
            "file.save",
            Some(&key("mod+shift+s")),
            &mut Tx::default(),
        )
        .expect("free");
        change(
            &mut state,
            "song.record",
            Some(&key("mod+shift+r")),
            &mut Tx::default(),
        )
        .expect("free");
        assert_eq!(state.shortcuts.overrides.len(), 2);

        reset_all(&mut state);
        assert!(!state.shortcuts.has_overrides());
        assert!(prefs(&root).shortcuts().is_empty());
        assert_eq!(
            state.shortcuts.shortcut(command("file.save")),
            default_shortcut(command("file.save"))
        );
    }
}
