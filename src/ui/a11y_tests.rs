//! Accessibility-tree assertions for the app workspace and Settings.
//!
//! `rt.accessibility_json()` is the same tree VoiceOver reads: role, key, name, value, range and
//! states. The tests assert what a reader hears, not how the view is built — pixels and element
//! keys are checked by the unit suites.

#[cfg(test)]
mod tests {
    use rune::rune_json::Value;
    use rune::{Env, FakeMicrophone, Key, KeyEvent, Mods, Runtime};

    use crate::app::AppState;
    use crate::audio::capture::RecorderBackend;
    use crate::domain::fixtures;
    use crate::store::Store;
    use crate::testsupport::TempRoot;
    use crate::ui::{console, library, sheet};

    fn runtime(state: AppState) -> Runtime<AppState> {
        let mut rt = Runtime::new(
            state,
            crate::ui::shell::view,
            (1180.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        rt
    }

    fn tree(state: AppState) -> Value {
        let rt = runtime(state);
        // The typed tree and its JSON dump are the same data; assert the typed one is non-empty
        // here and read the JSON (role/name/range) below.
        assert!(
            !rt.accessibility_tree().nodes.is_empty(),
            "the window exposes an accessibility tree"
        );
        rt.accessibility_json()
    }

    fn walk<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
        out.push(node);
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }

    fn nodes(tree: &Value) -> Vec<&Value> {
        let mut out = Vec::new();
        walk(tree, &mut out);
        out
    }

    fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
        nodes(tree).into_iter().find(|node| node["key"] == key)
    }

    fn name(node: &Value) -> &str {
        node["name"].as_str().unwrap_or_default()
    }

    fn states(node: &Value) -> Vec<&str> {
        node["states"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    }

    #[test]
    fn library_rows_and_search_are_labelled_and_the_selection_is_announced() {
        let mut s = AppState::default();
        library::scene_library(&mut s);
        let song = fixtures::small_song().id;
        let tree = tree(s);

        let row = node(&tree, &format!("song-{song}"))
            .unwrap_or_else(|| panic!("the selected song row is in the accessibility tree"));
        assert_eq!(row["role"], "list-item");
        // Song tiles show the name only; the created date and section count were removed.
        assert!(
            name(row).starts_with("Half Light"),
            "row name describes it: {}",
            name(row)
        );
        assert!(states(row).contains(&"selected"), "selection is a state");

        let more = node(&tree, &format!("song-{song}-menu"))
            .unwrap_or_else(|| panic!("the row's overflow control is in the tree"));
        assert_eq!(more["role"], "button");
        assert_eq!(name(more), "More actions for “Half Light”");

        let search = nodes(&tree)
            .into_iter()
            .find(|node| name(node) == "Search songs");
        assert!(
            search.is_some_and(|node| node["role"] == "text-input"),
            "the search field is a labelled text input"
        );
    }

    #[test]
    fn row_overflow_and_toolbar_more_open_from_the_keyboard_and_return_focus() {
        fn press(rt: &mut Runtime<AppState>, key: Key) {
            rt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
            rt.frame(0.0);
        }

        fn tab_to(rt: &mut Runtime<AppState>, key: &str, limit: usize) {
            for _ in 0..limit {
                press(rt, Key::Tab);
                if rt.presented_focus_key() == Some(key) {
                    return;
                }
            }
            panic!(
                "Tab never reached {key}; focus is {:?}",
                rt.presented_focus_key()
            );
        }

        // The row's overflow control: Space opens the same menu a secondary press raises, in
        // the tree, and Escape hands focus back to the button.
        let mut s = AppState::default();
        library::scene_library(&mut s);
        let id = s.library.songs[0].id;
        let overflow = format!("song-{id}-menu");
        let mut rt = runtime(s);
        tab_to(&mut rt, &overflow, 160);
        press(&mut rt, Key::Text(" ".to_owned()));

        let tree = rt.accessibility_json();
        let menu = node(&tree, &format!("library-song-context-{id}-menu"))
            .unwrap_or_else(|| panic!("the keyboard-opened song menu is in the tree"));
        assert_eq!(menu["role"], "menu");
        let rename = node(&tree, "song-context-rename").expect("Rename is in the menu");
        assert_eq!(rename["role"], "menu-item");
        assert_eq!(name(rename), "Rename…");
        assert!(
            rt.state.library.menu.is_some(),
            "Space opened the menu from the overflow button"
        );

        press(&mut rt, Key::Escape);
        assert!(
            rt.state.library.menu.is_none(),
            "Escape closed the row menu"
        );
        assert_eq!(
            rt.presented_focus_key(),
            Some(overflow.as_str()),
            "focus returns to the row's overflow button"
        );

        // Return is the other activation key for the same trigger.
        press(&mut rt, Key::Enter);
        assert!(
            rt.state.library.menu.is_some(),
            "Return opens the row menu from the overflow button"
        );
        press(&mut rt, Key::Escape);
        assert_eq!(
            rt.presented_focus_key(),
            Some(overflow.as_str()),
            "focus returns after the Return-opened menu closes"
        );

        // The assistive-technology path: an AccessKit press on the button carries no press
        // point either, and opens the same trigger-anchored menu.
        assert!(
            rt.accessibility_action(&overflow, rune::rune_a11y::Action::Click, None),
            "the overflow button accepts an assistive-technology press"
        );
        rt.frame(0.0);
        assert!(
            rt.state.library.menu.is_some(),
            "the assistive-technology press opened the row menu"
        );
        press(&mut rt, Key::Escape);
        assert_eq!(
            rt.presented_focus_key(),
            Some(overflow.as_str()),
            "focus returns after the assistive-technology-opened menu closes"
        );

        // The toolbar's More control: Return does the same, and its menu also returns focus.
        let mut s = AppState::default();
        library::scene_library(&mut s);
        let mut rt = runtime(s);
        tab_to(&mut rt, "toolbar-more", 160);
        press(&mut rt, Key::Enter);

        let tree = rt.accessibility_json();
        let menu = node(&tree, "toolbar-more-menu").expect("the More menu is in the tree");
        assert_eq!(menu["role"], "menu");
        let export = node(&tree, "more-export").expect("Export is in the menu");
        assert_eq!(export["role"], "menu-item");
        assert!(
            rt.state.overlays.more,
            "Return opened the menu from the toolbar button"
        );

        press(&mut rt, Key::Escape);
        assert!(!rt.state.overlays.more, "Escape closed the More menu");
        assert_eq!(
            rt.presented_focus_key(),
            Some("toolbar-more"),
            "focus returns to the toolbar More button"
        );

        // Space is the other activation key for More.
        press(&mut rt, Key::Text(" ".to_owned()));
        assert!(
            rt.state.overlays.more,
            "Space opens the More menu from the toolbar button"
        );
        press(&mut rt, Key::Escape);
        assert_eq!(
            rt.presented_focus_key(),
            Some("toolbar-more"),
            "focus returns after the Space-opened menu closes"
        );

        // And an assistive-technology press on More, which likewise has no press point.
        assert!(
            rt.accessibility_action("toolbar-more", rune::rune_a11y::Action::Click, None),
            "the toolbar More button accepts an assistive-technology press"
        );
        rt.frame(0.0);
        assert!(
            rt.state.overlays.more,
            "the assistive-technology press opened the More menu"
        );
        press(&mut rt, Key::Escape);
        assert_eq!(
            rt.presented_focus_key(),
            Some("toolbar-more"),
            "focus returns after the assistive-technology-opened More menu closes"
        );
    }

    #[test]
    fn sheet_exposes_the_lyrics_field_and_every_chip() {
        let mut s = AppState::default();
        sheet::scene_sheet(&mut s);
        s.chords.selected = Some((0, 1));
        let tree = tree(s);

        let lyrics = node(&tree, "lyrics").unwrap_or_else(|| panic!("Lyrics is in the tree"));
        assert_eq!(lyrics["role"], "multiline-text-input");
        assert_eq!(name(lyrics), "Lyrics");
        assert!(
            lyrics["value"]
                .as_str()
                .is_some_and(|text| text.starts_with("Did you know")),
            "the reader hears the document"
        );

        let chip = node(&tree, "chord-pill-0-1")
            .unwrap_or_else(|| panic!("the selected chip is interactive"));
        assert_eq!(chip["role"], "button");
        assert_eq!(name(chip), "Chord Amaj7, line 1");
        assert!(
            states(chip).contains(&"checked"),
            "the selection is exposed"
        );

        // Decorative art stays out of the tree.
        assert!(node(&tree, "section-rule-0").is_none());
        assert!(node(&tree, "section-hairline-0").is_none());
    }

    #[test]
    fn console_meter_waveform_takes_and_trim_values_are_readable() {
        let mut s = AppState::default();
        console::scene_recording(&mut s);
        let tree = tree(s);

        let key = node(&tree, "record-key").unwrap_or_else(|| panic!("the record key"));
        assert_eq!(key["role"], "button");
        assert_eq!(name(key), "Stop recording");
        // The recording sheet owns the only record key — the footer under it carries none.
        assert_eq!(
            nodes(&tree)
                .into_iter()
                .filter(|node| node["key"] == "record-key")
                .count(),
            1,
            "exactly one record key is exposed while recording"
        );

        let meter = node(&tree, "level-meter").unwrap_or_else(|| panic!("the meter"));
        assert_eq!(meter["role"], "meter");
        assert_eq!(name(meter), "Input level");
        let range = meter["range"]
            .as_array()
            .map(|items| items.to_vec())
            .unwrap_or_default();
        assert_eq!(range.len(), 4, "a meter carries a live numeric value");
        assert_eq!(range[1].as_f64(), Some(0.0));
        assert_eq!(range[2].as_f64(), Some(1.0));
        assert!(
            range[0]
                .as_f64()
                .is_some_and(|level| (0.0..=1.0).contains(&level)),
            "the level is live and in range"
        );

        let wave = node(&tree, "live-waveform").unwrap_or_else(|| panic!("the waveform"));
        assert_eq!(wave["role"], "image");
        assert!(
            name(wave).starts_with("Live waveform,"),
            "the waveform has a summary: {}",
            name(wave)
        );

        // "Chorus (take 3), 0:42, main"
        let take = fixtures::small_song()
            .takes
            .last()
            .map(|take| take.id)
            .unwrap_or_default();
        let row = node(&tree, &format!("take-{take}")).unwrap_or_else(|| panic!("the take row"));
        assert_eq!(row["role"], "button");
        assert!(
            name(row).starts_with("Verse 1 (take 2), 2:57") && name(row).ends_with(", main"),
            "the main take is named with its flag: {}",
            name(row)
        );

        // Review exposes both trim boundaries as half-second ranges.
        let mut s = AppState::default();
        console::scene_review(&mut s);
        let review_tree = self::tree(s);
        assert_eq!(
            nodes(&review_tree)
                .into_iter()
                .filter(|node| node["key"] == "record-key")
                .count(),
            0,
            "a review sheet mounts no record key: it is the bottom surface"
        );
        for (key, label) in [("trim-start", "Trim start"), ("trim-end", "Trim end")] {
            let slider = node(&review_tree, key).unwrap_or_else(|| panic!("{key} is adjustable"));
            assert_eq!(slider["role"], "slider");
            assert_eq!(name(slider), label);
            let range = slider["range"]
                .as_array()
                .map(|items| items.to_vec())
                .unwrap_or_default();
            assert_eq!(range[3].as_f64(), Some(0.5), "{key} steps in 0.5 s");
        }
    }

    #[test]
    fn pinned_take_play_button_is_one_named_control() {
        let mut s = AppState::default();
        console::scene_armed(&mut s);
        let tree = tree(s);

        let play = node(&tree, "pinned-take-play").expect("the pinned take play button");
        assert_eq!(play["role"], "button");
        assert_eq!(name(play), "Play pinned take");

        let wave = node(&tree, "pinned-take-waveform").expect("the pinned take waveform");
        assert_eq!(name(wave), "Pinned take waveform");
    }

    /// Keyboard-only reachability: Tab walks the keyed controls, including the chord lane and both
    /// trim boundaries. This is the surface VoiceOver's keyboard path uses, without a pointer.
    #[test]
    fn tab_reaches_the_chord_lane_and_the_trim_handles() {
        let mut s = AppState::default();
        sheet::scene_sheet(&mut s);
        let mut rt = Runtime::new(
            s,
            crate::ui::shell::view,
            (1180.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        let sheet_reached = tab_through(&mut rt, 120);
        assert!(
            sheet_reached.iter().any(|key| key == "lyrics"),
            "the lyric field is on the Tab path"
        );
        assert!(
            sheet_reached
                .iter()
                .any(|key| key.starts_with("chord-pill-")),
            "the chord chips are on the Tab path"
        );

        let mut s = AppState::default();
        console::scene_review(&mut s);
        let mut rt = Runtime::new(
            s,
            crate::ui::shell::view,
            (1180.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        let console_reached = tab_through(&mut rt, 120);
        assert!(
            console_reached.iter().any(|key| key == "trim-start"),
            "the start handle is on the Tab path"
        );
        assert!(
            console_reached.iter().any(|key| key == "trim-end"),
            "the end handle is on the Tab path"
        );
    }

    /// Live regions: the record key tells VoiceOver what started or stopped, without moving focus.
    #[test]
    fn recording_start_and_stop_are_announced() {
        let root = TempRoot::new("a11y-record");
        FakeMicrophone::silence().install();
        let mut s = AppState::default();
        console::scene_armed(&mut s);
        s.audio
            .capture
            .set_backend(Box::new(RecorderBackend::new(Store::with_root(
                root.path().join("Songs"),
            ))));
        let mut rt = Runtime::new(
            s,
            crate::ui::shell::view,
            (1180.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
        rt.frame(0.0);

        let status = |rt: &Runtime<AppState>| {
            nodes(&rt.accessibility_json())
                .into_iter()
                .find(|node| node["role"] == "status")
                .and_then(|node| node["name"].as_str().map(str::to_owned))
                .map(|name| name.trim_end_matches('\u{200b}').to_owned())
                .unwrap_or_default()
        };

        rt.click("record-key");
        rt.frame(0.0);
        assert_eq!(status(&rt), "Recording started");

        rt.click("record-key");
        rt.frame(0.0);
        assert_eq!(status(&rt), "Recording stopped");
    }

    /// A failed save is both an alert banner and an assertive live-region message.
    #[test]
    fn save_failure_is_announced() {
        let root = crate::testsupport::TempRoot::new("a11y-save");
        let blocked = root.path().join("blocked");
        std::fs::write(&blocked, b"not a directory").expect("write blocker");
        let mut s = AppState::default();
        s.doc.open(fixtures::small_song());
        s.doc.store = Some(crate::store::Store::with_root(blocked));
        let mut rt = Runtime::new(
            s,
            crate::ui::shell::view,
            (1180.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
        rt.frame(0.0);

        rt.update(|s, tx| {
            crate::ui::save::mark_dirty(s, tx);
            crate::ui::save::flush(s, tx);
        });
        rt.frame(0.0);
        assert!(rt.state.error.is_some(), "the failure is visible state too");
        let status = nodes(&rt.accessibility_json())
            .into_iter()
            .find(|node| node["role"] == "status")
            .and_then(|node| node["name"].as_str().map(str::to_owned))
            .unwrap_or_default();
        assert_eq!(
            status.trim_end_matches('\u{200b}'),
            "Could not save the song"
        );
    }

    /// Settings' rail and theme picker are groups of radios with one checked selection each,
    /// not unrelated buttons. This is the tree VoiceOver reads (issue #49).
    #[test]
    fn settings_rail_and_theme_grid_announce_their_selection() {
        use crate::app::SettingsTab;

        let mut rt = Runtime::new(
            AppState::default(),
            crate::ui::shell::view,
            (1180.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);

        let tree = rt.accessibility_json();
        let rail = node(&tree, "settings-rail").expect("the rail is in the tree");
        assert_eq!(rail["role"], "radio-group", "the pages are one group");
        assert_eq!(name(rail), "Settings pages");

        let selected = node(&tree, "settings-tab-appearance").expect("the selected page");
        assert_eq!(selected["role"], "radio-button");
        assert_eq!(name(selected), "Appearance");
        assert!(
            states(selected).contains(&"checked"),
            "the selected page announces its selection"
        );
        for tab in SettingsTab::ALL.iter().skip(1) {
            let row = node(&tree, &format!("settings-tab-{}", tab.key()))
                .unwrap_or_else(|| panic!("{} is in the group", tab.title()));
            assert_eq!(row["role"], "radio-button");
            assert!(
                states(row).contains(&"unchecked"),
                "{} is not the selected page",
                tab.title()
            );
        }

        let themes = node(&tree, "settings-themes").expect("the theme grid is a group");
        assert_eq!(themes["role"], "radio-group");
        assert_eq!(name(themes), "Theme");
        let default = crate::schemes::id_at(crate::schemes::DEFAULT);
        let card = node(&tree, &format!("settings-theme-{default}")).expect("the default card");
        assert_eq!(card["role"], "radio-button");
        assert!(
            states(card).contains(&"checked"),
            "the selected theme is checked"
        );

        rt.click("settings-theme-gruvbox");
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        let gruvbox = node(&tree, "settings-theme-gruvbox").expect("the picked card");
        assert!(
            states(gruvbox).contains(&"checked"),
            "the picked theme is checked"
        );
        let old = node(&tree, &format!("settings-theme-{default}")).expect("the old card");
        assert!(states(old).contains(&"unchecked"));

        rt.click("settings-tab-lyrics");
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        let lyrics = node(&tree, "settings-tab-lyrics").expect("the new page");
        assert!(
            states(lyrics).contains(&"checked"),
            "the rail follows the page"
        );
        let appearance = node(&tree, "settings-tab-appearance").expect("the old page");
        assert!(states(appearance).contains(&"unchecked"));
    }

    /// #84: both text sizes are real sliders on the Lyrics page — labelled, percent-valued,
    /// on the Tab path, and adjustable by assistive actions without touching each other.
    #[test]
    fn settings_size_sliders_announce_percent_values_and_step_independently() {
        use rune::rune_a11y::{Action, ActionData};

        let mut rt = Runtime::new(
            AppState::default(),
            crate::ui::shell::view,
            (1180.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-lyrics");
        rt.frame(0.0);

        let tree = rt.accessibility_json();
        for (key, label) in [
            ("settings-size-lyrics", "Text size"),
            ("settings-size-chords", "Chord size"),
        ] {
            let slider =
                node(&tree, key).unwrap_or_else(|| panic!("{key} is in the accessibility tree"));
            assert_eq!(slider["role"], "slider", "{key} is a slider");
            assert_eq!(name(slider), label, "{key} is labelled");
            assert_eq!(slider["value"], "100%", "{key} announces its percent value");
            let range = slider["range"]
                .as_array()
                .map(|items| items.to_vec())
                .unwrap_or_default();
            assert_eq!(
                range.len(),
                4,
                "{key} carries value, bounds and step: {range:?}"
            );
            for (index, expected, what) in [
                (1, 0.8, "starts at 80%"),
                (2, 1.3, "ends at 130%"),
                (3, 0.05, "steps in 5% stops"),
            ] {
                let actual = range[index].as_f64().unwrap_or_default();
                assert!(
                    (actual - expected).abs() < 1e-6,
                    "{key} {what}: {actual} vs {expected}"
                );
            }
        }

        let reached = tab_through(&mut rt, 120);
        for key in ["settings-size-lyrics", "settings-size-chords"] {
            assert!(
                reached.iter().any(|seen| seen == key),
                "{key} is on the Tab path: {reached:?}"
            );
        }

        assert!(
            rt.accessibility_action(
                "settings-size-chords",
                Action::SetValue,
                Some(ActionData::NumericValue(1.3)),
            ),
            "the chord slider accepts an assistive SetValue"
        );
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
        assert!(
            (rt.state.chord_scale - 1.3).abs() < 0.01,
            "chords move to 130%"
        );
        assert_eq!(rt.state.text_scale, 1.0, "lyrics stay put");
        let tree = rt.accessibility_json();
        let chords = node(&tree, "settings-size-chords").expect("the chord slider");
        assert_eq!(chords["value"], "130%", "the chord slider announces 130%");

        assert!(
            rt.accessibility_action("settings-size-lyrics", Action::Increment, None),
            "the lyrics slider accepts an assistive Increment"
        );
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
        assert!(
            (rt.state.text_scale - 1.05).abs() < 0.01,
            "lyrics step by one 5% stop: {}",
            rt.state.text_scale
        );
        assert!((rt.state.chord_scale - 1.3).abs() < 0.01, "chords stay put");
        let tree = rt.accessibility_json();
        let lyrics = node(&tree, "settings-size-lyrics").expect("the lyrics slider");
        assert_eq!(lyrics["value"], "105%", "the lyrics slider announces 105%");
    }

    fn tab_through(rt: &mut Runtime<AppState>, presses: usize) -> Vec<String> {
        let mut seen = Vec::new();
        for _ in 0..presses {
            rt.key(rune::KeyEvent {
                key: rune::Key::Tab,
                mods: rune::Mods::default(),
            });
            rt.frame(0.0);
            if let Some(key) = rt.presented_focus_key() {
                seen.push(key.to_owned());
            }
        }
        seen
    }
}
