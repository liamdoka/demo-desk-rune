//! The take list: name, MAIN/EDIT flags, duration, missing badge and the row menu.

use rune::{El, Tx, canvas_with_live, col, el, row, text, text_input};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit, Menu, MenuItem};

use crate::app::AppState;
use crate::audio::playback::Playback;
use crate::copy;
use crate::domain::{
    Song, Take, TakeId, format_duration, main_take, take_display_name, take_title,
};
use crate::theme::{self, space, type_};
use crate::ui::chrome;

use super::super::actions::{is_auditioning, toggle_take_playback};
use super::super::{
    begin_take_rename, cancel_take_rename, commit_take_rename, commit_take_rename_on_blur,
    delete_take, open_review, open_take_info, play_take, reveal_take, set_main_take,
};
// --- take list --------------------------------------------------------------

pub(super) fn list(s: &AppState, k: &Kit, pinned: Option<TakeId>, layer: &mut Vec<El>) -> El {
    let mut list = col()
        .key("take-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(2.0);
    let Some(song) = s.doc.song.as_ref() else {
        return list.child(chrome::empty_state(
            k,
            chrome::EmptyState {
                key: "takes-no-song",
                icon: Some(&chrome::icons::SONG),
                title: "No song loaded",
                hint: "Open a song to record a take.",
                action: None,
            },
        ));
    };
    // A fresh review hides its just-recorded take until Done reveals it: the row is already in
    // the document (the recording inserted it), so the list filters it — and its count — out.
    let hidden = s
        .console
        .reviewing()
        .filter(|review| review.fresh)
        .map(|review| review.take_id);
    let count = song
        .takes
        .iter()
        .filter(|take| Some(take.id) != pinned && Some(take.id) != hidden)
        .count();
    // Zero rows need no heading: the count is noise, and while the first take records or sits
    // in fresh review the sheet below owns the state — the empty prompt would contradict it.
    if count == 0 {
        if song.takes.is_empty()
            && s.console.capture.attempt().is_none()
            && s.console.reviewing().is_none()
        {
            return list.child(chrome::empty_state(
                k,
                chrome::EmptyState {
                    key: "takes-empty",
                    icon: Some(&chrome::icons::MIC),
                    title: copy::EMPTY_TAKES_TITLE,
                    hint: copy::EMPTY_TAKES_HINT,
                    action: None,
                },
            ));
        }
        return list;
    }
    list = list.child(
        row()
            .w_full()
            .justify_between()
            .center_y()
            .child(
                text(if pinned.is_some() {
                    "Other takes"
                } else {
                    "All takes"
                })
                .font(type_::title(k))
                .color(k.c.text_base),
            )
            .child(
                text(count.to_string())
                    .font(type_::meta(k))
                    .color(k.c.text_faint),
            ),
    );
    let mut rows = col().w_full().gap(2.0);
    let main_id = main_take(song).map(|take| take.id);
    for take in song
        .takes
        .iter()
        .rev()
        .filter(|take| Some(take.id) != pinned && Some(take.id) != hidden)
    {
        rows = rows.child(take_row(
            s,
            k,
            song,
            take,
            Some(take.id) == main_id,
            false,
            layer,
        ));
    }
    list.child(
        rows.w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(rune::ScrollSpec::default()),
    )
}

/// The take row's right-click menu, for the shell's root overlay layer (a row child would be
/// clipped by the list's scroll viewport).
pub(super) fn menu_layer(s: &AppState, k: &Kit) -> Vec<El> {
    let Some(context) = s.console.take_context else {
        return Vec::new();
    };
    let Some(song) = s
        .doc
        .song
        .as_ref()
        .filter(|song| song.takes.iter().any(|take| take.id == context.take))
    else {
        return Vec::new();
    };
    let id = context.take;
    let main_id = main_take(song).map(|take| take.id);
    let trigger = el()
        .key("take-context-trigger")
        .absolute(context.point.x, context.point.y)
        .size(0.0, 0.0)
        .a11y_hidden();
    let menu = rune_kit::context_menu("take-context", trigger, Some(context.point));
    let mut layer = Vec::new();
    take_menu(menu, id, main_id == Some(id), true).build_overlay(k, &mut layer);
    layer
}

fn take_menu(menu: Menu, id: TakeId, is_main: bool, at_pointer: bool) -> Menu {
    let item_key = |action| {
        if at_pointer {
            format!("take-context-{action}")
        } else {
            format!("take-{action}-{id}")
        }
    };
    let close = move |s: &mut AppState| {
        if at_pointer {
            s.console.take_context = None;
        } else {
            s.console.menu_take = None;
        }
    };
    menu.on_close(close)
        .item(MenuItem::new("Edit Take…").key(item_key("edit")).on_select(
            move |s: &mut AppState| {
                close(s);
                open_review(s, id);
            },
        ))
        .item(
            MenuItem::new("Rename Take…")
                .key(item_key("rename"))
                .on_select(move |s: &mut AppState| {
                    close(s);
                    begin_take_rename(s, id);
                }),
        )
        .item(
            MenuItem::new("Play")
                .key(item_key("play"))
                .on_select(move |s: &mut AppState| {
                    close(s);
                    play_take(s, id);
                }),
        )
        .item(
            MenuItem::new("Set as Main")
                .key(item_key("main"))
                .checked(is_main)
                .on_select(move |s: &mut AppState| {
                    close(s);
                    set_main_take(s, id);
                }),
        )
        .item(MenuItem::new("Take Info…").key(item_key("info")).on_select(
            move |s: &mut AppState| {
                close(s);
                open_take_info(s, id);
            },
        ))
        .item(
            MenuItem::new("Reveal in Finder")
                .key(item_key("reveal"))
                .on_select_tx(move |s: &mut AppState, tx: &mut Tx| {
                    close(s);
                    reveal_take(s, id, tx);
                }),
        )
        .separator()
        .item(
            MenuItem::new("Delete Take")
                .key(item_key("delete"))
                .danger(true)
                .on_select(move |s: &mut AppState| {
                    close(s);
                    delete_take(s, id);
                }),
        )
}

pub(super) fn take_row(
    s: &AppState,
    k: &Kit,
    song: &Song,
    take: &Take,
    is_main: bool,
    pinned: bool,
    layer: &mut Vec<El>,
) -> El {
    let id = take.id;
    let selected = s.console.selected_take == Some(id);
    let renaming = s.console.renaming == Some(id);
    let shared = song
        .takes
        .iter()
        .filter(|other| other.file == take.file)
        .count()
        > 1;
    let missing = s
        .console
        .store()
        .map(|store| Playback::missing(&store.take_path(song.id, &take.file)))
        .unwrap_or(false);
    let dark = k.dark;

    let mut flags = row().gap(4.0).center_y();
    if is_main && !pinned {
        flags = flags.child(
            text("MAIN")
                .font(type_::MICRO)
                .color(theme::record_red(dark)),
        );
    }
    if shared {
        flags = flags.child(text("EDIT").font(type_::MICRO).color(k.c.text_accent));
    }
    if missing {
        flags = flags.child(
            text(copy::MISSING_FILE)
                .key(format!("take-missing-{id}"))
                .font(type_::MICRO)
                .color(k.c.danger.fg),
        );
    }
    for tag in take.tags.iter().take(4) {
        flags = flags.child(
            text(format!("#{tag}"))
                .key(format!("take-tag-{id}-{tag}"))
                .font(type_::MICRO)
                .color(k.c.text_accent),
        );
    }
    if take.tags.len() > 4 {
        flags = flags.child(
            text(format!("+{}", take.tags.len() - 4))
                .key(format!("take-tag-{id}-more"))
                .font(type_::MICRO)
                .color(k.c.text_faint),
        );
    }

    let menu_open = s.console.menu_take == Some(id);
    let trigger = IconButton::new(&chrome::icons::MORE)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label(format!("Take actions for {}", take_display_name(take)))
        .on_press(move |s: &mut AppState| {
            s.console.menu_take = if s.console.menu_take == Some(id) {
                None
            } else {
                Some(id)
            };
        })
        .build(k)
        .key(format!("take-menu-{id}"));
    let menu_key = format!("take-menu-popover-{id}");
    let trigger = Menu::new(menu_key.clone())
        .trigger(trigger)
        .open(menu_open)
        .build_trigger(k);
    take_menu(Menu::new(menu_key).open(menu_open), id, is_main, false).build_overlay(k, layer);

    let auditioning = !pinned && is_auditioning(s, id);
    let label = format!(
        "{}, {}{}{}",
        take_display_name(take),
        format_duration(take.effective_duration()),
        if is_main { ", main" } else { "" },
        if missing { ", audio missing" } else { "" }
    );
    // A non-pinned row is wrapped below in a tile `col` (key, fill and press handlers on the
    // outer element, progress line under this row); the pinned card keeps this row as its tile.
    let mut body = row()
        .w_full()
        // The auditioning tile is still 48 pt: its 3 pt progress line takes the difference.
        .h(if pinned {
            58.0
        } else if auditioning {
            45.0
        } else {
            48.0
        })
        .px(if pinned { 0.0 } else { space::S1 })
        .radius(k.radius.md)
        .center_y()
        .gap(space::S1);
    if !pinned {
        let playing = is_auditioning(s, id)
            && s.audio.playback.state() == crate::audio::playback::PlaybackState::Playing;
        body = body.child(
            IconButton::new(if playing {
                &chrome::icons::PAUSE
            } else {
                &chrome::icons::PLAY
            })
            .variant(IconButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .label(format!(
                "{} {}",
                if playing { "Pause" } else { "Play" },
                take_display_name(take)
            ))
            .disabled(
                missing
                    || s.console.capture.attempt().is_some()
                    || s.doc.pending_song.is_some()
                    || s.library.archive_write.is_some(),
            )
            .on_press(move |s: &mut AppState| toggle_take_playback(s, id))
            .build(k)
            .key(format!("take-audition-{id}")),
        );
    }
    let section = if !pinned && song.takes.last().is_some_and(|latest| latest.id == id) {
        format!("{} · Latest", take.section_snapshot)
    } else {
        take.section_snapshot.clone()
    };
    let title_font = if pinned {
        type_::display(k)
    } else {
        type_::row_title(k)
    };
    let title = if renaming {
        rename_field(s, k, id, title_font)
    } else {
        text(take_title(take))
            .font(title_font)
            .color(k.c.text_base)
            .truncate()
    };
    body = body.child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(title)
            .child(
                text(section)
                    .font(type_::meta(k))
                    .color(k.c.text_muted)
                    .truncate(),
            )
            .child(flags),
    );
    if !pinned {
        body = body.child(mini_waveform(s, k, take, missing)).child(
            text(format_duration(take.effective_duration()))
                .font(type_::mono_caption(k))
                .color(k.c.text_faint),
        );
    }
    let body = body.child(trigger);
    if pinned {
        return body
            .key(format!("take-{id}"))
            .fill(k.c.bg_base)
            .role("button")
            .label(label)
            .focusable(true)
            .on_press(move |s: &mut AppState| {
                if s.console.renaming != Some(id) {
                    open_review(s, id);
                }
            })
            // Finder-like: the secondary press selects the row it targets before its menu opens.
            .on_secondary_press(move |s: &mut AppState, point, _tx| {
                s.console.selected_take = Some(id);
                s.console.menu_take = None;
                // One menu at a time across the two panes.
                s.library.menu = None;
                s.console.take_context = Some(super::super::TakeContext { take: id, point });
            });
    }

    let mut tile = col()
        .key(format!("take-{id}"))
        .w_full()
        .radius(k.radius.md)
        .fill(if selected {
            k.c.surface_raised_base
        } else {
            k.c.bg_base
        })
        .clip_rounded(k.radius.md)
        .role("button")
        .label(label)
        .focusable(true)
        // The row is a selector; opening the trim review is a menu verb ("Edit Take…"), so a
        // stray click on a take never replaces whatever is being edited below.
        .on_press(move |s: &mut AppState| {
            if s.console.renaming == Some(id) {
                return;
            }
            s.console.selected_take = Some(id);
            s.console.menu_take = None;
            s.console.take_context = None;
        })
        // Finder-like: the secondary press selects the row it targets before its menu opens.
        .on_secondary_press(move |s: &mut AppState, point, _tx| {
            s.console.selected_take = Some(id);
            s.console.menu_take = None;
            // One menu at a time across the two panes.
            s.library.menu = None;
            s.console.take_context = Some(super::super::TakeContext { take: id, point });
        })
        .child(body);
    if auditioning {
        let progress = s.audio.playback.progress();
        tile = tile.child(
            el().key(format!("take-progress-{id}"))
                .w_full()
                .h(3.0)
                .fill(k.c.border_muted)
                .a11y_hidden()
                .child(
                    el().key(format!("take-progress-fill-{id}"))
                        .h_full()
                        .w_full()
                        .radius(1.5)
                        .fill(theme::record_red(dark))
                        // `live_w_frac` anchors at the element's origin (default centre); a
                        // progress bar must grow from its left edge.
                        .origin(0.0, 0.5)
                        .live_w_frac(&progress)
                        .a11y_hidden(),
                ),
        );
    }
    tile
}

/// The in-place title field, shared by the list row and the fresh review header. The field is
/// fully selected when it mounts; Return commits, Escape cancels, and losing focus commits
/// Finder-style. Its key is addressed by the rename actions.
pub(super) fn rename_field(s: &AppState, k: &Kit, id: TakeId, font: rune::TextStyle) -> El {
    text_input(&s.console.take_rename, font)
        .key(format!("take-rename-field-{id}"))
        .single_line()
        .label("Take name")
        .placeholder("Take name", k.c.text_faint)
        .focus_selected(true)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .color(k.c.text_base)
        .caret(k.c.text_base, k.selection())
        .on_edit(|s: &mut AppState| &mut s.console.take_rename)
        .on_submit(|s: &mut AppState, tx: &mut Tx| commit_take_rename(s, tx))
        .on_input_key(|s: &mut AppState, ev, tx: &mut Tx| {
            if ev.key == rune::Key::Escape && ev.mods == rune::Mods::default() {
                cancel_take_rename(s, tx);
                true
            } else {
                false
            }
        })
        .on_focus_lost(commit_take_rename_on_blur)
}

/// The take row's small indicative waveform: the cached bars at roughly half the tile's
/// height, with a faint baseline while they are still loading (or the audio is missing).
/// While the take auditions, the heard bars take the record colour and follow the live
/// playhead through the playback revision, without a per-tick view rebuild.
fn mini_waveform(s: &AppState, k: &Kit, take: &Take, missing: bool) -> El {
    let id = take.id;
    let bars = s.console.mini_waveform_bars(id);
    let auditioning = is_auditioning(s, id);
    let progress = s.audio.playback.progress();
    let played = theme::record_red(k.dark);
    let rest = if missing {
        k.c.text_faint.alpha(0.6)
    } else {
        k.c.text_muted.alpha(0.85)
    };
    let baseline = k.c.text_faint.alpha(0.45);
    canvas_with_live(
        s.audio.playback.progress_revision(),
        move |[w, h], _scale, mut shape| {
            let Some(bars) = bars.as_deref().filter(|bars| !bars.is_empty()) else {
                return shape.rect([0.0, (h - 1.0) / 2.0, w.max(0.0), 1.0], baseline);
            };
            let slot = w / bars.len() as f32;
            let bar_w = (slot * 0.55).clamp(1.0, 2.0);
            let span = (h * 0.5).max(2.0);
            let playhead = if auditioning {
                w * progress.get().clamp(0.0, 1.0)
            } else {
                0.0
            };
            for (index, peak) in bars.iter().enumerate() {
                let height = (peak.clamp(0.0, 1.0) * span).max(1.5);
                let x = index as f32 * slot + (slot - bar_w) / 2.0;
                let ink = if auditioning && x < playhead {
                    played
                } else {
                    rest
                };
                shape = shape.rect([x, (h - height) / 2.0, bar_w, height], ink);
            }
            shape
        },
    )
    .key(format!("mini-wave-{id}"))
    .w(52.0)
    .h(16.0)
    .a11y_hidden()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    use crate::app::Selection;
    use crate::store::Store;
    use crate::testsupport::TempRoot;

    fn state(root: &TempRoot) -> AppState {
        let song = crate::domain::fixtures::small_song();
        AppState {
            selection: Selection::Song(song.id),
            doc: crate::ui::sheet::SheetDoc {
                song: Some(song),
                ..Default::default()
            },
            console: crate::ui::console::Console {
                store: Some(Store::with_root(root.path())),
                ..Default::default()
            },
            ..AppState::default()
        }
    }

    fn runtime(state: AppState) -> Runtime<AppState> {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(state, crate::ui::shell::view, (1180.0, 760.0), env);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn a_song_with_no_takes_shows_one_centred_empty_state() {
        let root = TempRoot::new("takes-empty");
        let mut s = state(&root);
        let song = crate::domain::fixtures::empty_song();
        s.selection = Selection::Song(song.id);
        s.doc.song = Some(song);
        let rt = runtime(s);

        assert!(rt.find("takes-empty").is_some(), "the empty state mounts");
        let texts: Vec<String> = rt
            .elements()
            .into_iter()
            .filter_map(|element| element.text)
            .collect();
        assert!(
            texts
                .iter()
                .any(|text| text == crate::copy::EMPTY_TAKES_TITLE)
        );
        assert!(
            texts
                .iter()
                .any(|text| text == crate::copy::EMPTY_TAKES_HINT)
        );
        assert!(
            !texts.iter().any(|text| text == "All takes"),
            "a zero count needs no heading: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == "Takes"),
            "the pane heading is gone: {texts:?}"
        );

        // The hint sits on the pane's centre line, and the state fills the list's height.
        let ([console_x, _, console_w, _], _) =
            rt.presented("console").expect("the console mounts");
        let hint = rt
            .elements()
            .into_iter()
            .find(|element| element.text.as_deref() == Some(crate::copy::EMPTY_TAKES_HINT))
            .expect("the hint text is mounted");
        let hint_center = hint.rect[0] + hint.rect[2] / 2.0;
        assert!(
            (hint_center - (console_x + console_w / 2.0)).abs() < 1.0,
            "the hint is centred in the pane"
        );
        let ([_, _, _, empty_h], _) = rt.presented("takes-empty").expect("the empty state");
        let ([_, _, _, list_h], _) = rt.presented("take-list").expect("the list mounts");
        assert!(
            empty_h >= list_h - 1.0,
            "the empty state fills the list ({empty_h} of {list_h} pt)"
        );
    }

    #[test]
    fn no_song_shows_a_prompt_instead_of_a_bare_top_line() {
        let root = TempRoot::new("takes-no-song");
        let mut s = state(&root);
        s.doc.song = None;
        s.selection = Selection::None;
        let rt = runtime(s);

        assert!(rt.find("takes-no-song").is_some(), "the prompt mounts");
    }

    #[test]
    fn a_first_recording_does_not_keep_the_press_record_prompt() {
        let root = TempRoot::new("takes-empty-recording");
        let mut s = state(&root);
        let song = crate::domain::fixtures::empty_song();
        let song_id = song.id;
        s.selection = Selection::Song(song_id);
        s.doc.song = Some(song);
        s.console.capture = crate::ui::console::Capture::Recording {
            attempt: 1,
            started: 0.0,
            take_number: 1,
            target: None,
            plan: crate::ui::console::TakePlan {
                song: song_id,
                section: None,
                section_title: crate::domain::ENTIRE_SONG.to_string(),
                number: 1,
                file: "Takes/Take_1.m4a".to_string(),
                created_at: "2026-12-12T00:00:00Z".to_string(),
            },
        };
        let rt = runtime(s);

        assert!(
            rt.find("takes-empty").is_none(),
            "the recording sheet below is the state; no press-record prompt"
        );
        assert!(
            rt.find("recording-sheet").is_some(),
            "the recording surface owns the pane"
        );
    }

    /// The end-to-end right-click: a secondary click on a take row selects it (Finder-like) and
    /// mounts the seven-item take menu in the root overlay layer.
    #[test]
    fn right_click_on_a_take_selects_it_and_opens_the_take_menu() {
        let root = TempRoot::new("takes-context");
        let mut rt = runtime(state(&root));
        let id = rt.state.doc.song.as_ref().expect("fixture").takes[0].id;

        let (x, y) = rt
            .find(&format!("take-{id}"))
            .unwrap_or_else(|| panic!("the take row is mounted"));
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.0);
        rt.frame(0.0);

        assert_eq!(
            rt.state.console.selected_take,
            Some(id),
            "the right-clicked take is selected"
        );
        assert_eq!(
            rt.state.console.take_context.map(|context| context.take),
            Some(id)
        );
        for key in [
            "take-context-edit",
            "take-context-rename",
            "take-context-play",
            "take-context-main",
            "take-context-info",
            "take-context-reveal",
            "take-context-delete",
        ] {
            assert!(rt.find(key).is_some(), "{key} is mounted");
        }

        // The item reuses the console's verb and closes the menu.
        rt.click("take-context-main");
        rt.frame(0.0);
        assert_eq!(
            rt.state
                .doc
                .song
                .as_ref()
                .and_then(main_take)
                .map(|take| take.id),
            Some(id),
            "Set as Main went through the console's verb"
        );
        assert!(rt.state.console.take_context.is_none());
    }

    /// A plain row click only selects the take (the transport's subject); the trim review opens
    /// from the row menu's Edit verb, never as a side effect of selecting.
    #[test]
    fn a_row_click_selects_without_opening_review_and_menu_edit_opens_it() {
        let root = TempRoot::new("takes-row-edit");
        let mut rt = runtime(state(&root));
        let (first, _) = {
            let song = rt.state.doc.song.as_ref().expect("fixture");
            (song.takes[0].id, song.takes[1].id)
        };

        rt.click(&format!("take-{first}"));
        rt.frame(0.0);
        assert_eq!(rt.state.console.selected_take, Some(first));
        assert!(
            rt.state.console.reviewing().is_none(),
            "selecting a row does not open the review"
        );
        assert!(rt.find("review-sheet").is_none());

        rt.click(&format!("take-menu-{first}"));
        rt.frame(0.0);
        rt.click(&format!("take-edit-{first}"));
        rt.frame(0.0);
        assert_eq!(
            rt.state.console.reviewing().map(|review| review.take_id),
            Some(first),
            "Edit Take… opens the row's review"
        );
    }

    #[test]
    fn rename_menu_opens_an_inline_field_and_return_stores_the_name() {
        let root = TempRoot::new("takes-rename-commit");
        let mut rt = runtime(state(&root));
        let first = rt.state.doc.song.as_ref().expect("fixture").takes[0].id;

        rt.click(&format!("take-menu-{first}"));
        rt.frame(0.0);
        rt.click(&format!("take-rename-{first}"));
        rt.frame(0.0);
        assert_eq!(rt.state.console.renaming, Some(first));
        assert_eq!(rt.state.console.take_rename.text, "Take 1");
        assert!(
            rt.find(&format!("take-rename-field-{first}")).is_some(),
            "the row title is an editable field"
        );

        rt.update(|s, _| s.console.take_rename.text = "  Winter   chorus ".to_string());
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);

        assert_eq!(rt.state.console.renaming, None);
        assert!(rt.find(&format!("take-rename-field-{first}")).is_none());
        assert_eq!(
            rt.state.doc.song.as_ref().expect("fixture").takes[0].name,
            Some("Winter chorus".to_string())
        );
        assert!(
            rt.elements().into_iter().any(|element| {
                element.key.as_deref() == Some(format!("take-{first}").as_str())
                    && element
                        .label
                        .as_deref()
                        .is_some_and(|label| label.starts_with("Winter chorus"))
            }),
            "the renamed row's accessible label updates"
        );
    }

    #[test]
    fn escape_cancels_the_inline_rename_without_touching_the_document() {
        let root = TempRoot::new("takes-rename-cancel");
        let mut rt = runtime(state(&root));
        let first = rt.state.doc.song.as_ref().expect("fixture").takes[0].id;

        rt.click(&format!("take-menu-{first}"));
        rt.frame(0.0);
        rt.click(&format!("take-rename-{first}"));
        rt.frame(0.0);
        rt.update(|s, _| s.console.take_rename.text = "Discarded".to_string());
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);

        assert_eq!(rt.state.console.renaming, None);
        assert_eq!(
            rt.state.doc.song.as_ref().expect("fixture").takes[0].name,
            None
        );
    }

    fn bars() -> Vec<f32> {
        (0..28)
            .map(|index| 0.15 + 0.7 * (index as f32 / 28.0 * std::f32::consts::PI).sin().abs())
            .collect()
    }

    fn presented_width(rt: &Runtime<AppState>, key: &str) -> f32 {
        rt.presented(key)
            .map(|([_, _, width, _], _)| width)
            .unwrap_or(0.0)
    }

    /// Mono 16-bit WAV; `AudioClip` decodes it without a codec feature.
    fn write_wav(path: &std::path::Path, seconds: f64) -> std::io::Result<()> {
        const RATE: u32 = 8_000;
        let frames = (seconds * f64::from(RATE)).round() as u32;
        let data_len = frames * 2;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
        bytes.extend_from_slice(&RATE.to_le_bytes());
        bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for frame in 0..frames {
            let sample = ((frame as f32 * 0.05).sin() * 0.2 * f32::from(i16::MAX)) as i16;
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        std::fs::write(path, bytes)
    }

    #[test]
    fn every_non_pinned_row_shows_its_waveform_and_the_pinned_card_is_unchanged() {
        let root = TempRoot::new("takes-mini-wave");
        let mut s = state(&root);
        // A third take, so two non-pinned rows sit beside the pinned card.
        if let Some(song) = s.doc.song.as_mut() {
            let mut extra = song.takes[0].clone();
            extra.id = uuid::Uuid::from_u128(0xb3);
            extra.number = 3;
            song.takes.push(extra);
        }
        let (first, pinned, third) = {
            let song = s.doc.song.as_ref().expect("fixture");
            (song.takes[0].id, song.takes[1].id, song.takes[2].id)
        };
        assert_eq!(
            s.doc.song.as_ref().and_then(|song| song.main_take),
            Some(pinned),
            "the fixture's stored main take is the pinned one"
        );
        // Seed every take, including the pinned one: its card must not grow a mini waveform.
        for id in [first, pinned, third] {
            s.console.seed_mini_waveform(id, bars());
        }

        let rt = runtime(s);
        assert!(rt.find("pinned-take-card").is_some(), "pinned card mounts");
        assert!(
            rt.find("pinned-take-waveform").is_some(),
            "the pinned card keeps its own waveform surface"
        );
        assert!(
            rt.find(&format!("mini-wave-{pinned}")).is_none(),
            "the pinned take gets no duplicate mini waveform"
        );
        for id in [first, third] {
            assert!(
                rt.find(&format!("take-{id}")).is_some(),
                "take-{id} row is mounted"
            );
            assert!(
                rt.find(&format!("mini-wave-{id}")).is_some(),
                "mini-wave-{id} is mounted"
            );
            assert!(
                rt.find(&format!("take-progress-{id}")).is_none(),
                "no progress line before anything auditions"
            );
        }
    }

    #[test]
    fn auditioning_take_shows_progress_only_on_its_tile_and_it_grows() {
        let root = TempRoot::new("takes-progress");
        let mut s = state(&root);
        let (first, pinned) = {
            let song = s.doc.song.as_ref().expect("fixture");
            (song.takes[0].id, song.takes[1].id)
        };
        s.console.seed_mini_waveform(first, bars());
        s.console.seed_mini_waveform(pinned, bars());

        // A decodable 10 s take behind the first row, so the test playback can advance.
        let (song_id, file) = {
            let song = s.doc.song.as_ref().expect("fixture");
            (song.id, song.takes[0].file.clone())
        };
        let store = s
            .console
            .store()
            .unwrap_or_else(|| panic!("the temp store resolves"));
        let path = store.take_path(song_id, &file);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        write_wav(&path, 10.0).unwrap_or_else(|error| panic!("wav fixture: {error}"));

        play_take(&mut s, first);
        assert_eq!(
            s.audio.playback.state(),
            crate::audio::playback::PlaybackState::Playing,
            "the seeded take auditions"
        );

        let mut rt = runtime(s);
        assert!(
            rt.find(&format!("mini-wave-{first}")).is_some(),
            "the auditioning row shows its mini waveform"
        );
        assert!(
            rt.find(&format!("take-progress-{first}")).is_some(),
            "the auditioning tile shows its progress line"
        );
        assert!(
            rt.find(&format!("take-progress-{pinned}")).is_none(),
            "no other row shows a progress line"
        );
        assert!(
            rt.find(&format!("mini-wave-{pinned}")).is_none(),
            "the pinned card is unchanged while its sibling auditions"
        );
        let before = presented_width(&rt, &format!("take-progress-fill-{first}"));

        std::thread::sleep(std::time::Duration::from_millis(320));
        rt.update(|s, tx| {
            crate::ui::console::app_poll(s, 0.0, tx);
        });
        rt.frame(0.0);
        assert!(
            rt.state.audio.playback.progress().get() > 0.0,
            "the playhead advanced"
        );
        let after = presented_width(&rt, &format!("take-progress-fill-{first}"));
        assert!(
            after > before && after > 1.0,
            "the tile progress fill grew from {before} to {after} pt"
        );

        // Stopping the audition removes the line again.
        rt.update(|s, _tx| s.audio.playback.stop());
        rt.frame(0.0);
        assert!(
            rt.find(&format!("take-progress-{first}")).is_none(),
            "the progress line goes away when the take stops auditioning"
        );
    }

    #[test]
    fn a_stale_take_menu_target_renders_nothing() {
        let root = TempRoot::new("takes-context-stale");
        let mut s = state(&root);
        s.console.take_context = Some(crate::ui::console::TakeContext {
            take: TakeId::new_v4(),
            point: rune::PointerPress { x: 10.0, y: 10.0 },
        });
        let rt = runtime(s);
        assert!(rt.find("take-context-play").is_none());
    }
}
