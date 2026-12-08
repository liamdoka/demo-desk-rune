//! The take list: name, MAIN/EDIT flags, duration, missing badge and the row menu.

use rune::{El, Tx, col, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit, Menu, MenuItem};

use crate::app::AppState;
use crate::audio::playback::Playback;
use crate::copy;
use crate::domain::{Song, Take, TakeId, format_duration, main_take, take_display_name};
use crate::theme::{self, space, type_};
use crate::ui::chrome;

use super::super::{delete_take, open_review, play_take, reveal_take, set_main_take};
use super::{CAPTION, FLAG};

// --- take list --------------------------------------------------------------

pub(super) fn list(s: &AppState, k: &Kit, layer: &mut Vec<El>) -> El {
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
    let main_id = main_take(song).map(|take| take.id);
    list = list.child(
        row()
            .w_full()
            .justify_between()
            .center_y()
            .child(text("TAKES").font(type_::SECTION).color(k.c.text_faint))
            .child(
                text(song.takes.len().to_string())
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
    for take in song.takes.iter().rev() {
        rows = rows.child(take_row(s, k, song, take, main_id, layer));
    }
    list.child(
        rows.w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(rune::ScrollSpec::default()),
    )
}

fn take_row(
    s: &AppState,
    k: &Kit,
    song: &Song,
    take: &Take,
    main_id: Option<TakeId>,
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
    if main_id == Some(id) {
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
                .checked(main_id == Some(id))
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

    row()
        .key(format!("take-{id}"))
        .w_full()
        .h(44.0)
        .px(space::S2)
        .radius(k.radius.md)
        .center_y()
        .gap(space::S1)
        .fill(if selected {
            k.c.surface_raised_base
        } else {
            k.c.bg_base
        })
        .role("button")
        .label(format!(
            "{}, {}{}{}",
            take_display_name(take),
            format_duration(take.effective_duration()),
            if main_id == Some(id) { ", main" } else { "" },
            if missing { ", audio missing" } else { "" }
        ))
        .on_press(move |s: &mut AppState| open_review(s, id))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(take_display_name(take))
                        .font(type_::TAKE_NAME)
                        .color(k.c.text_base)
                        .truncate(),
                )
                .child(flags),
        )
        .child(
            text(format_duration(take.effective_duration()))
                .font(CAPTION)
                .color(k.c.text_faint),
        )
        .child(trigger)
}
