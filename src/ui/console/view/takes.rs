//! The take list: name, MAIN/EDIT flags, duration, missing badge and the row menu.

use rune::{El, Tx, col, el, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit, Menu, MenuItem};

use crate::app::AppState;
use crate::audio::playback::Playback;
use crate::copy;
use crate::domain::{Song, Take, TakeId, format_duration, main_take, take_display_name};
use crate::theme::{self, space, type_};
use crate::ui::chrome;

use super::super::actions::{is_auditioning, toggle_take_playback};
use super::super::{delete_take, open_review, play_take, reveal_take, set_main_take};
use super::{CAPTION, FLAG};

// --- take list --------------------------------------------------------------

pub(super) fn list(s: &AppState, k: &Kit, pinned: Option<TakeId>, layer: &mut Vec<El>) -> El {
    let mut list = col()
        .key("take-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(2.0);
    let Some(song) = s.doc.song.as_ref() else {
        return list.child(
            text("No song loaded")
                .font(type_::META)
                .color(k.c.text_faint),
        );
    };
    let count = song.takes.len() - usize::from(pinned.is_some());
    if pinned.is_some() && count == 0 {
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
                .font(type_::TITLE)
                .color(k.c.text_base),
            )
            .child(
                text(count.to_string())
                    .font(type_::META)
                    .color(k.c.text_faint),
            ),
    );
    if song.takes.is_empty() {
        return list.child(
            text("Press record to capture the first take.")
                .font(type_::META)
                .color(k.c.text_faint)
                .wrap()
                .py(space::S1),
        );
    }
    let mut rows = col().w_full().gap(2.0);
    let main_id = main_take(song).map(|take| take.id);
    for take in song
        .takes
        .iter()
        .rev()
        .filter(|take| Some(take.id) != pinned)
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
    let menu =
        rune_kit::context_menu("take-context", trigger, Some(context.point))
            .on_close(|s: &mut AppState| s.console.take_context = None)
            .item(MenuItem::new("Play").key("take-context-play").on_select(
                move |s: &mut AppState| {
                    s.console.take_context = None;
                    play_take(s, id);
                },
            ))
            .item(
                MenuItem::new("Set as Main")
                    .key("take-context-main")
                    .checked(main_id == Some(id))
                    .on_select(move |s: &mut AppState| {
                        s.console.take_context = None;
                        set_main_take(s, id);
                    }),
            )
            .item(
                MenuItem::new("Reveal in Finder")
                    .key("take-context-reveal")
                    .on_select_tx(move |s: &mut AppState, tx: &mut Tx| {
                        s.console.take_context = None;
                        reveal_take(s, id, tx);
                    }),
            )
            .separator()
            .item(
                MenuItem::new("Delete Take")
                    .key("take-context-delete")
                    .danger(true)
                    .on_select(move |s: &mut AppState| {
                        s.console.take_context = None;
                        delete_take(s, id);
                    }),
            );
    let mut layer = Vec::new();
    menu.build_overlay(k, &mut layer);
    layer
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
        flags = flags.child(text("MAIN").font(FLAG).color(theme::record_red(dark)));
    }
    if shared {
        flags = flags.child(text("EDIT").font(FLAG).color(k.c.text_accent));
    }
    if missing {
        flags = flags.child(
            text(copy::MISSING_FILE)
                .key(format!("take-missing-{id}"))
                .font(FLAG)
                .color(k.c.danger.fg),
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
    Menu::new(menu_key)
        .open(menu_open)
        .on_close(|s: &mut AppState| s.console.menu_take = None)
        .item(
            MenuItem::new("Play")
                .key(format!("take-play-{id}"))
                .on_select(move |s: &mut AppState| {
                    s.console.menu_take = None;
                    play_take(s, id);
                }),
        )
        .item(
            MenuItem::new("Set as Main")
                .key(format!("take-main-{id}"))
                .checked(is_main)
                .on_select(move |s: &mut AppState| {
                    s.console.menu_take = None;
                    set_main_take(s, id);
                }),
        )
        .item(
            MenuItem::new("Reveal in Finder")
                .key(format!("take-reveal-{id}"))
                .on_select_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.console.menu_take = None;
                    reveal_take(s, id, tx);
                }),
        )
        .separator()
        .item(
            MenuItem::new("Delete Take")
                .key(format!("take-delete-{id}"))
                .danger(true)
                .on_select(move |s: &mut AppState| {
                    s.console.menu_take = None;
                    delete_take(s, id);
                }),
        )
        .build_overlay(k, layer);

    let mut body = row()
        .key(format!("take-{id}"))
        .w_full()
        .h(if pinned { 58.0 } else { 48.0 })
        .px(if pinned { 0.0 } else { space::S1 })
        .radius(k.radius.md)
        .center_y()
        .gap(space::S1)
        .fill(if pinned {
            k.c.bg_base
        } else if selected {
            k.c.surface_raised_base
        } else {
            k.c.bg_base
        })
        .role("button")
        .label(format!(
            "{}, {}{}{}",
            take_display_name(take),
            format_duration(take.effective_duration()),
            if is_main { ", main" } else { "" },
            if missing { ", audio missing" } else { "" }
        ))
        .on_press(move |s: &mut AppState| open_review(s, id))
        // Finder-like: the secondary press selects the row it targets before its menu opens.
        .on_secondary_press(move |s: &mut AppState, point, _tx| {
            s.console.selected_take = Some(id);
            s.console.menu_take = None;
            // One menu at a time across the two panes.
            s.library.menu = None;
            s.console.take_context = Some(super::super::TakeContext { take: id, point });
        });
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
    body = body.child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(
                text(format!("Take {}", take.number))
                    .font(if pinned {
                        rune::TextStyle::new(25.0, 680.0).lh(30.0)
                    } else {
                        type_::TAKE_NAME
                    })
                    .color(k.c.text_base)
                    .truncate(),
            )
            .child(
                text(section)
                    .font(type_::META)
                    .color(k.c.text_muted)
                    .truncate(),
            )
            .child(flags),
    );
    if !pinned {
        body = body.child(
            text(format_duration(take.effective_duration()))
                .font(CAPTION)
                .color(k.c.text_faint),
        );
    }
    body.child(trigger)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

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

    /// The end-to-end right-click: a secondary click on a take row selects it (Finder-like) and
    /// mounts the four-item take menu in the root overlay layer.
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
            "take-context-play",
            "take-context-main",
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
