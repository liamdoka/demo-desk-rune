//! Take-info popover: re-attribute a take's section and edit its tags after recording.
//!
//! Built for the shell's root overlay layer (see [`super::popover_layer`]), anchored to the
//! take's row. Edits are staged in [`super::super::TakeInfo`] and reach the document only
//! through the Save button; Cancel and Escape discard them.

use rune::{El, Tx, col, el, icon, row, text, text_input};
use rune_kit::{
    Button, ButtonSkin, ButtonVariant, ControlSize, Kit, Menu, MenuItem, Popover, State, glyphs,
};

use crate::app::AppState;
use crate::domain::{ENTIRE_SONG, take_default_title};
use crate::theme::{space, type_};

use super::super::actions::staged_take_info_tags;
use super::super::{
    close_take_info, save_take_info, select_take_info_section, take_info_section_title,
    toggle_take_info_section,
};
const SECTION_MENU: &str = "take-info-section-menu";

pub(super) fn overlay(s: &AppState, k: &Kit, layer: &mut Vec<El>) {
    let Some(info) = s.console.take_info.as_ref() else {
        return;
    };
    // A stale editor (its take's song was switched away) mounts nothing, like the stale
    // context menu — Escape/close still clears the state.
    let exists = s
        .doc
        .song
        .as_ref()
        .is_some_and(|song| song.takes.iter().any(|take| take.id == info.take));
    if !exists {
        return;
    }
    let take = info.take;
    let section_open = info.section_open;
    let row_key = format!("take-{take}");
    let focus_key = row_key.clone();
    Popover::new("take-info-popover")
        .anchor_key(row_key)
        .title("Take info")
        .open(true)
        .min_width(300.0)
        .on_close_tx(move |s: &mut AppState, tx: &mut Tx| {
            close_take_info(s);
            tx.focus(focus_key.clone(), false);
        })
        .child(body(s, k, take))
        .build_overlay(k, layer);
    if section_open {
        section_menu(s, k, layer);
    }
}

fn body(s: &AppState, k: &Kit, take: crate::domain::TakeId) -> El {
    let Some(info) = s.console.take_info.as_ref() else {
        return el();
    };
    let row_key = format!("take-{take}");
    let name_submit_key = row_key.clone();
    let submit_key = row_key.clone();
    let cancel_key = row_key.clone();
    let save_key = row_key;
    let default_name = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.takes.iter().find(|candidate| candidate.id == take))
        .map(take_default_title)
        .unwrap_or_default();

    let mut tags_preview = row()
        .key("take-info-tag-preview")
        .w_full()
        .gap(4.0)
        .center_y();
    for tag in staged_take_info_tags(s) {
        tags_preview = tags_preview.child(
            text(format!("#{tag}"))
                .key(format!("take-info-tag-{tag}"))
                .font(type_::MICRO)
                .color(k.c.text_accent),
        );
    }

    col()
        .key("take-info-body")
        .w_full()
        .gap(space::S2)
        .child(text("NAME").font(type_::section(k)).color(k.c.text_faint))
        .child(
            el().w_full()
                .h(30.0)
                .radius(k.radius.sm)
                .border(1.0, k.c.border_base)
                .fill(k.c.bg_base)
                .px(8.0)
                .center_y()
                .child(
                    text_input(&info.name, type_::label(k))
                        .key("take-info-name")
                        .w_full()
                        .single_line()
                        .label("Take name")
                        .placeholder(default_name.clone(), k.c.text_faint)
                        .color(k.c.text_base)
                        .caret(k.c.text_base, k.selection())
                        .on_edit(|s: &mut AppState| match s.console.take_info.as_mut() {
                            Some(info) => &mut info.name,
                            None => &mut s.console.take_info_scratch,
                        })
                        .on_submit(move |s: &mut AppState, tx: &mut Tx| {
                            save_take_info(s, tx);
                            tx.focus(name_submit_key.clone(), false);
                        }),
                ),
        )
        .child(
            text(format!(
                "Leave blank to use the default name, {default_name}."
            ))
            .key("take-info-name-help")
            .font(type_::meta(k))
            .color(k.c.text_faint)
            .wrap(),
        )
        .child(
            text("SECTION")
                .font(type_::section(k))
                .color(k.c.text_faint)
                .mt(space::S1),
        )
        .child(section_trigger(s, k))
        .child(
            text("TAGS")
                .font(type_::section(k))
                .color(k.c.text_faint)
                .mt(space::S1),
        )
        .child(
            el().w_full()
                .h(30.0)
                .radius(k.radius.sm)
                .border(1.0, k.c.border_base)
                .fill(k.c.bg_base)
                .px(8.0)
                .center_y()
                .child(
                    text_input(&info.tags, type_::label(k))
                        .key("take-info-tags")
                        .w_full()
                        .single_line()
                        .label("Tags")
                        .placeholder("vocals, solo, verse2", k.c.text_faint)
                        .color(k.c.text_base)
                        .caret(k.c.text_base, k.selection())
                        .on_edit(|s: &mut AppState| match s.console.take_info.as_mut() {
                            Some(info) => &mut info.tags,
                            None => &mut s.console.take_info_scratch,
                        })
                        .on_submit(move |s: &mut AppState, tx: &mut Tx| {
                            save_take_info(s, tx);
                            tx.focus(submit_key.clone(), false);
                        }),
                ),
        )
        .child(
            text("Separate tags with spaces or commas. The # is optional.")
                .key("take-info-tags-help")
                .font(type_::meta(k))
                .color(k.c.text_faint)
                .wrap(),
        )
        .child(tags_preview)
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(space::S1)
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                            close_take_info(s);
                            tx.focus(cancel_key.clone(), false);
                        })
                        .build(k)
                        .key("take-info-cancel"),
                )
                .child(
                    Button::new("Save")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Small)
                        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                            save_take_info(s, tx);
                            tx.focus(save_key.clone(), false);
                        })
                        .build(k)
                        .key("take-info-save"),
                ),
        )
}

/// The section picker trigger: the staged title on an outlined field, chevron trailing,
/// opening the kit menu below (the record destination's pattern in `quick.rs`).
fn section_trigger(s: &AppState, k: &Kit) -> El {
    let title = take_info_section_title(s);
    let open = s
        .console
        .take_info
        .as_ref()
        .is_some_and(|info| info.section_open);
    let trigger = row()
        .key("take-info-section")
        .w_full()
        .h(32.0)
        .px(space::S1)
        .gap(space::S1)
        .center_y()
        .radius(k.radius.md)
        .label(format!("Section: {title}"))
        .child(
            text(title)
                .font(type_::label(k))
                .color(k.c.text_base)
                .min_w(0.0)
                .shrink()
                .truncate(),
        )
        .child(el().grow(1.0).a11y_hidden())
        .child(
            icon(&glyphs::CHEVRON_DOWN, 10.0)
                .color(k.c.icon_muted)
                .a11y_hidden(),
        );
    let trigger =
        ButtonSkin::for_variant(k, ButtonVariant::Outline).paint(k, trigger, State::Rest, true);
    let trigger = trigger.on_press(|s: &mut AppState| toggle_take_info_section(s));
    Menu::new(SECTION_MENU)
        .trigger(trigger)
        .open(open)
        .build_trigger(k)
}

/// The section menu, built into the root layer after the popover so it paints above it:
/// Entire song first, then every section of the open song, checked against the staged
/// choice. Picking stages the choice and closes the menu; nothing is saved yet.
fn section_menu(s: &AppState, k: &Kit, layer: &mut Vec<El>) {
    let Some(info) = s.console.take_info.as_ref() else {
        return;
    };
    let Some(song) = s.doc.song.as_ref() else {
        return;
    };
    let staged = info.section;
    let mut menu = Menu::new(SECTION_MENU)
        .open(true)
        .on_close(|s: &mut AppState| {
            if let Some(info) = s.console.take_info.as_mut() {
                info.section_open = false;
            }
        })
        .item(
            MenuItem::new(ENTIRE_SONG)
                .key("take-info-section-entire")
                .checked(staged.is_none())
                .on_select(|s: &mut AppState| select_take_info_section(s, None)),
        );
    for section in song.sections() {
        let section_id = section.id;
        let label = if section.title.trim().is_empty() {
            crate::copy::UNTITLED_SECTION
        } else {
            section.title
        };
        menu = menu.item(
            MenuItem::new(label)
                .key(format!("take-info-section-{section_id}"))
                .checked(staged == Some(section_id))
                .on_select(move |s: &mut AppState| select_take_info_section(s, Some(section_id))),
        );
    }
    menu.build_overlay(k, layer);
}
