//! Capture destination and pinned take controls.

use rune::{El, canvas_with_live, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonSkin, ButtonVariant, ControlSize, Kit, Menu, MenuItem, State, glyphs,
};

use crate::app::AppState;
use crate::audio::playback::{Playback, PlaybackState};
use crate::domain::{Song, Take, TakeId};
use crate::theme::{space, type_};
use crate::ui::chrome;

use super::super::actions::{
    is_auditioning, record_destination, record_destination_title, select_record_destination,
    toggle_take_playback,
};
use super::{clock, seek_surface, takes};

pub(super) fn destination(s: &AppState, k: &Kit, layer: &mut Vec<El>) -> El {
    const MENU: &str = "record-destination";
    let selected = record_destination(s);
    let title = record_destination_title(s);
    let enabled =
        s.doc.song.is_some() && s.doc.pending_song.is_none() && s.library.archive_write.is_none();
    let trigger = row()
        .w_full()
        .h(43.0)
        .px(11.0)
        .gap(space::S1)
        .center_y()
        .radius(k.radius.md)
        .label(format!("Record into {title}"))
        .child(
            text("Record into")
                .font(type_::meta(k))
                .color(k.c.text_muted),
        )
        .child(el().grow(1.0).a11y_hidden())
        .child(
            text(title)
                .font(type_::title(k))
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
        let song_id = song.id;
        let mut menu = Menu::new(MENU)
            .open(true)
            .on_close(|s: &mut AppState| s.console.record_target_open = false)
            .item(
                MenuItem::new(crate::domain::ENTIRE_SONG)
                    .key("record-destination-entire-song")
                    .checked(selected.is_entire_song())
                    .on_select(move |s: &mut AppState| select_record_destination(s, song_id, None)),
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
                    .key(format!("record-destination-{section_id}"))
                    .checked(selected.section_id() == Some(section_id))
                    .on_select(move |s: &mut AppState| {
                        select_record_destination(s, song_id, Some(section_id))
                    }),
            );
        }
        menu.build_overlay(k, layer);
    }
    trigger
}

pub(super) fn pinned_card(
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
        .font(type_::mono_caption(k))
        .color(k.c.text_muted);
    let time = if loaded {
        time.live_text(&s.console.elapsed_text)
    } else {
        time
    };

    col()
        .key("pinned-take-card")
        .w_full()
        .padding(12.0)
        .gap(space::S1)
        .border(1.0, k.c.border_base)
        .radius(k.radius.lg)
        .fill(k.c.bg_base)
        .child(takes::take_row(s, k, song, take, true, true, layer))
        .child(waveform(s, k, take, loaded, elapsed, duration, missing))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(space::S1)
                .child(play_button(s, k, id, loaded, playing, missing))
                .child(el().grow(1.0).a11y_hidden())
                .child(time)
                .child(
                    text(format!("/ {}", clock(duration)))
                        .font(type_::mono_caption(k))
                        .color(k.c.text_muted),
                ),
        )
}

fn play_button(
    s: &AppState,
    k: &Kit,
    id: TakeId,
    loaded: bool,
    playing: bool,
    missing: bool,
) -> El {
    let (visible, label, glyph) = if playing {
        ("Pause", "Pause pinned take", &chrome::icons::PAUSE)
    } else if loaded {
        ("Resume", "Resume pinned take", &chrome::icons::PLAY)
    } else {
        ("Play", "Play pinned take", &chrome::icons::PLAY)
    };
    Button::new(label)
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Regular)
        .icon(glyph)
        .label_with(move |font, ink| text(visible).font(font).color(ink))
        .disabled(missing || s.doc.pending_song.is_some() || s.library.archive_write.is_some())
        .on_press(move |s: &mut AppState| toggle_take_playback(s, id))
        .build(k)
        .key("pinned-take-play")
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
        .pinned_waveform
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
            .child(text(hint).font(type_::meta(k)).color(k.c.text_muted))
    }
    .key("pinned-take-waveform")
    .w_full()
    .h(50.0);

    if loaded {
        seek_surface(wave, elapsed, duration)
    } else if bars.is_some() {
        wave.role("img").label("Pinned take waveform")
    } else {
        wave
    }
}
