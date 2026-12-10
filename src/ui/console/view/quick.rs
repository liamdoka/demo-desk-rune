//! Capture destination and main take controls.

use rune::{El, canvas_with_live, col, el, icon, row, text};
use rune_kit::{
    ButtonSkin, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Menu, MenuItem,
    State, glyphs,
};

use crate::app::AppState;
use crate::audio::playback::{Playback, PlaybackState};
use crate::domain::{Song, Take};
use crate::theme::{space, type_};
use crate::ui::chrome;

use super::super::actions::{
    is_auditioning, record_destination, select_record_destination, toggle_take_playback,
};
use super::{clock, seek_surface, takes};

pub(super) fn destination(s: &AppState, k: &Kit, layer: &mut Vec<El>) -> El {
    const MENU: &str = "record-destination";
    let selected = record_destination(s);
    let title = selected
        .as_ref()
        .map(|section| section.title)
        .filter(|title| !title.trim().is_empty())
        .unwrap_or(crate::copy::UNTITLED_SECTION);
    let enabled =
        selected.is_some() && s.doc.pending_song.is_none() && s.library.archive_write.is_none();
    let trigger = row()
        .w_full()
        .h(43.0)
        .px(11.0)
        .gap(space::S1)
        .center_y()
        .radius(k.radius.md)
        .label(format!("Record into {title}"))
        .child(text("Record into").font(type_::META).color(k.c.text_muted))
        .child(el().grow(1.0).a11y_hidden())
        .child(
            text(title)
                .font(type_::TITLE)
                .color(k.c.text_base)
                .min_w(0.0)
                .shrink()
                .truncate(),
        )
        .child(
            icon(&glyphs::CHEVRON_DOWN, 10.0)
                .color(k.c.icon_muted)
                .a11y_hidden(),
        );
    let trigger = ButtonSkin::for_variant(k, ButtonVariant::Outline).paint(
        k,
        trigger,
        if enabled {
            State::Rest
        } else {
            State::Disabled
        },
        enabled,
    );
    let Some(song) = s.doc.song.as_ref().filter(|_| enabled) else {
        return trigger;
    };
    let trigger = trigger.on_press(|s: &mut AppState| {
        s.console.record_target_open = !s.console.record_target_open;
    });
    let open = s.console.record_target_open;
    let trigger = Menu::new(MENU).trigger(trigger).open(open).build_trigger(k);
    if open {
        let mut menu = Menu::new(MENU)
            .open(true)
            .on_close(|s: &mut AppState| s.console.record_target_open = false);
        for section in song.sections() {
            let song_id = song.id;
            let section_id = section.id;
            let label = if section.title.trim().is_empty() {
                crate::copy::UNTITLED_SECTION
            } else {
                section.title
            };
            menu = menu.item(
                MenuItem::new(label)
                    .key(format!("record-destination-{section_id}"))
                    .checked(
                        selected
                            .as_ref()
                            .is_some_and(|section| section.id == section_id),
                    )
                    .on_select(move |s: &mut AppState| {
                        select_record_destination(s, song_id, section_id)
                    }),
            );
        }
        menu.build_overlay(k, layer);
    }
    trigger
}

pub(super) fn main_card(
    s: &AppState,
    k: &Kit,
    song: &Song,
    take: &Take,
    layer: &mut Vec<El>,
) -> El {
    let id = take.id;
    let loaded = is_auditioning(s, id);
    let playing = loaded && s.audio.playback.state() == PlaybackState::Playing;
    let elapsed = if loaded {
        s.audio.playback.elapsed()
    } else {
        0.0
    };
    let duration = if loaded {
        s.audio.playback.duration()
    } else {
        take.effective_duration()
    };
    let missing = s
        .console
        .store()
        .is_some_and(|store| Playback::missing(&store.take_path(song.id, &take.file)));
    let time = text(clock(elapsed))
        .font(type_::MONO_CAPTION)
        .color(k.c.text_muted);
    let time = if loaded {
        time.live_text(&s.console.elapsed_text)
    } else {
        time
    };

    col()
        .key("main-take-card")
        .w_full()
        .padding(12.0)
        .gap(space::S1)
        .border(1.0, k.c.border_base)
        .radius(k.radius.lg)
        .fill(k.c.bg_base)
        .child(text("MAIN TAKE").font(type_::SECTION).color(k.c.text_muted))
        .child(takes::take_row(s, k, song, take, true, true, layer))
        .child(waveform(s, k, take, loaded, elapsed, duration, missing))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(space::S1)
                .child(
                    IconButton::new(if playing {
                        &chrome::icons::PAUSE
                    } else {
                        &chrome::icons::PLAY
                    })
                    .variant(if playing {
                        IconButtonVariant::Neutral
                    } else {
                        IconButtonVariant::GhostMuted
                    })
                    .control_size(ControlSize::Regular)
                    .label(if playing {
                        "Pause main take"
                    } else {
                        "Play main take"
                    })
                    .disabled(
                        missing
                            || s.doc.pending_song.is_some()
                            || s.library.archive_write.is_some(),
                    )
                    .on_press(move |s: &mut AppState| toggle_take_playback(s, id))
                    .build(k)
                    .key("main-take-play"),
                )
                .child(
                    text(if playing {
                        "Playing"
                    } else if loaded {
                        "Paused"
                    } else {
                        "Play"
                    })
                    .font(type_::TITLE)
                    .color(k.c.text_base)
                    .a11y_hidden(),
                )
                .child(el().grow(1.0).a11y_hidden())
                .child(time)
                .child(
                    text(format!("/ {}", clock(duration)))
                        .font(type_::MONO_CAPTION)
                        .color(k.c.text_muted),
                ),
        )
}

fn waveform(
    s: &AppState,
    k: &Kit,
    take: &Take,
    loaded: bool,
    elapsed: f64,
    duration: f64,
    missing: bool,
) -> El {
    let pending = s
        .console
        .main_waveform
        .as_ref()
        .filter(|preview| preview.take == take.id);
    let bars = pending
        .and_then(|preview| preview.bars.get())
        .filter(|bars| !bars.is_empty());
    let progress = s.audio.playback.progress();
    let wave = if let (Some(preview), Some(_)) = (pending, bars) {
        let bars = preview.bars.clone();
        let active = k.c.text_base;
        let remaining = k.c.text_muted.alpha(0.65);
        let live = progress.clone();
        canvas_with_live(
            s.audio.playback.progress_revision(),
            move |[w, h], _, mut shape| {
                let Some(bars) = bars.get() else {
                    return shape;
                };
                let slot = w / bars.len() as f32;
                let playhead = if loaded { w * live.get() } else { 0.0 };
                for (idx, peak) in bars.iter().enumerate() {
                    let x = idx as f32 * slot;
                    let height = (peak * (h - 8.0)).max(2.0);
                    let ink = if x < playhead { active } else { remaining };
                    shape = shape.rect([x, (h - height) / 2.0, (slot * 0.5).min(2.0), height], ink);
                }
                shape
            },
        )
    } else {
        let hint = if missing {
            crate::copy::MISSING_FILE
        } else if pending.is_some_and(|preview| preview.bars.get().is_none()) {
            "Loading waveform…"
        } else {
            "Waveform unavailable"
        };
        col()
            .justify_center()
            .child(text(hint).font(type_::META).color(k.c.text_muted))
    }
    .key("main-take-waveform")
    .w_full()
    .h(50.0);

    if loaded {
        seek_surface(wave, elapsed, duration)
    } else if bars.is_some() {
        wave.role("img").label("Main take waveform")
    } else {
        wave
    }
}
