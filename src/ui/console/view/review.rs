//! Review: the take name, the 160-bar trim card with its two drag handles, and Save/Revert.
//!
//! The sheet at the bottom of the console. Both review modes carry the same in-sheet
//! transport over the draft trim (there is no shared strip above a review). A review opened
//! by clicking a take row keeps the Save as Take / Revert / Done decisions (and the
//! missing-file recovery); a take recorded a moment ago opens in fresh mode instead —
//! Just recorded header and exactly Try again / Done.

use rune::{El, Icon, Phase, Shape, Tx, canvas_with_live, col, el, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit};

use crate::app::AppState;
use crate::audio::playback::PlaybackState;
use crate::copy;
use crate::domain::{
    SectionKind, Take, format_duration, next_take_number, take_display_name, take_title,
};
use crate::theme::{self, space, type_};
use crate::ui::chrome;

use super::super::machine::Review;
use super::super::{
    TrimHandle, begin_take_rename, change_trim, delete_take, finish_fresh_review, locate_take,
    pause_review, play_review, revert_review, save_review_version, stop_review,
    try_again_recording,
};
use super::{TRASH, live_label, section_tag_for, takes};

/// The review transport's Stop glyph: a filled square. No kit slot, so the sheet owns it like
/// the console owns its click glyph.
static STOP: Icon = Icon {
    name: "console-review-stop",
    view: 16.0,
    body: r#"<rect x="4.5" y="4.5" width="7" height="7" rx="1" fill="currentColor"/>"#,
};

// --- review -----------------------------------------------------------------

/// The bottom review sheet both review modes mount in. The sheet is the console's bottom
/// surface here: no footer record key or chips render under it.
pub(super) fn review_sheet(s: &AppState, k: &Kit, review: &Review) -> El {
    col()
        .key("review-sheet")
        .w_full()
        // No top rule: whitespace separates the sheet from the list above (the pane's gap
        // plus this top padding), instead of a hairline the header text sat against.
        .pt(space::S3)
        // The pane's bottom padding is 0 (the footer used to carry it), so the sheet carries
        // its own clearance for the decision row.
        .pb(space::S3)
        .child(review_card(s, k, review))
}

pub(super) fn review_card(s: &AppState, k: &Kit, review: &Review) -> El {
    let take = s.doc.song.as_ref().and_then(|song| {
        song.takes
            .iter()
            .find(|take| take.id == review.take_id)
            .cloned()
    });
    let name = take
        .as_ref()
        .map(take_display_name)
        .unwrap_or_else(|| "Take".to_string());
    if review.missing {
        return missing_card(k, review, &name);
    }
    if review.fresh {
        return fresh_card(s, k, review, &name, take.as_ref());
    }
    let next = s.doc.song.as_ref().map(next_take_number).unwrap_or(1);
    let changed = review.changed();

    col()
        .key("console-review")
        .w_full()
        .gap(space::S3)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    col()
                        .gap(2.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(
                            text(name.clone())
                                .font(type_::title_lg(k))
                                .color(k.c.text_base)
                                .truncate(),
                        )
                        .child(
                            text(format_duration(review.draft_duration()))
                                .font(type_::meta(k))
                                .color(k.c.text_muted),
                        ),
                )
                .child({
                    let take_id = review.take_id;
                    let label = format!("Delete {name}");
                    IconButton::new(&TRASH)
                        .variant(IconButtonVariant::GhostDanger)
                        .control_size(ControlSize::Small)
                        .label(label)
                        .on_press(move |s: &mut AppState| delete_take(s, take_id))
                        .build(k)
                        .key("review-trash")
                }),
        )
        .child(trim_card(s, k, review))
        .child(review_transport(s, k))
        .child(
            row()
                .w_full()
                .gap(space::S2)
                .center_y()
                .child(
                    Button::new(format!("Save as Take {next}"))
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Regular)
                        .disabled(!changed)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| save_review_version(s, tx))
                        .build(k)
                        .key("review-save"),
                )
                .child(
                    Button::new(copy::REVERT)
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .disabled(!changed)
                        .on_press(|s: &mut AppState| revert_review(s))
                        .build(k)
                        .key("review-revert"),
                )
                .child(el().grow(1.0).a11y_hidden())
                .child(done_button(k, changed)),
        )
}

/// A just-recorded take's first review: Just recorded header, "Take N" with its draft
/// duration underneath and its section tag (the tag carries the section, so the title does
/// not repeat it), the trim waveform, the in-sheet transport over the draft, and exactly the
/// two decisions — Try again discards the take and records over, Done commits the draft trim
/// to the row. No Save as Take, Revert or Trash here.
///
/// The draft duration appears once, under the title (mirroring an opened take's header);
/// the trim card shows the start–end range it is measured over, and the transport carries
/// no readout of its own. Groups sit a `S3` apart; the header's own rows a tighter `S2`.
fn fresh_card(s: &AppState, k: &Kit, review: &Review, name: &str, take: Option<&Take>) -> El {
    let renaming = take.is_some_and(|take| s.console.renaming == Some(take.id));
    let title = match take {
        Some(take) if renaming => takes::rename_field(s, k, take.id, type_::title_lg(k)),
        Some(take) => text(take_title(take))
            .font(type_::title_lg(k))
            .color(k.c.text_base)
            .truncate(),
        None => text(name)
            .font(type_::title_lg(k))
            .color(k.c.text_base)
            .truncate(),
    };
    let mut header = row()
        .w_full()
        .justify_between()
        .center_y()
        .gap(space::S1)
        .child(
            col().gap(2.0).grow(1.0).min_w(0.0).child(title).child(
                text(format_duration(review.draft_duration()))
                    .font(type_::meta(k))
                    .color(k.c.text_muted),
            ),
        );
    if let Some(take) = take.filter(|_| !renaming) {
        let id = take.id;
        header = header.child(
            IconButton::new(&chrome::icons::PENCIL)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label("Rename take")
                .on_press(move |s: &mut AppState| begin_take_rename(s, id))
                .build(k)
                .key("review-name"),
        );
    }
    header = header.child(section_tag_for(
        s,
        k,
        take.and_then(|take| take.section),
        take.map(|take| take.section_snapshot.as_str())
            .unwrap_or_default(),
    ));
    col()
        .key("console-review")
        .w_full()
        .gap(space::S3)
        .child(
            col()
                .w_full()
                .gap(space::S2)
                .child(row().w_full().child(live_label(k, "JUST RECORDED")))
                .child(header),
        )
        .child(trim_card(s, k, review))
        .child(review_transport(s, k))
        .child(
            row()
                .key("review-decisions")
                .w_full()
                .gap(space::S2)
                .center_y()
                .child(
                    Button::new("Try again")
                        .variant(ButtonVariant::Outline)
                        .control_size(ControlSize::Regular)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                            if try_again_recording(s) {
                                super::super::announce_capture(s, tx);
                            }
                        })
                        .build(k)
                        .grow(1.0)
                        .key("review-try-again"),
                )
                .child(
                    Button::new("Done")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut AppState| {
                            finish_fresh_review(s);
                        })
                        .build(k)
                        .grow(1.0)
                        .key("review-done"),
                ),
        )
}

/// The review transport (both review modes): three compact icon-only buttons — 28 pt squares
/// in the kit's neutral bordered skin, so they read as transport controls, not primary
/// actions. No trailing readout: the trim card already shows the draft range these buttons
/// play, so repeating it here only duplicated the numbers. Play is disabled while already
/// playing, Pause while not playing, Stop while nothing is loaded.
fn review_transport(s: &AppState, k: &Kit) -> El {
    let state = s.audio.playback.state();
    let playing = state == PlaybackState::Playing;
    let transport =
        |icon: &'static Icon, label: &str, key: &str, disabled: bool, press: fn(&mut AppState)| {
            IconButton::new(icon)
                .variant(IconButtonVariant::Neutral)
                .control_size(ControlSize::Large)
                .label(label)
                .disabled(disabled)
                .on_press(press)
                .build(k)
                .key(key.to_owned())
        };
    let active = s.audio.playback.is_active();
    row()
        .key("review-transport")
        .w_full()
        .gap(space::S1)
        .center_y()
        .child(transport(
            &chrome::icons::PLAY,
            "Play",
            "review-play",
            playing,
            play_review,
        ))
        .child(transport(
            &chrome::icons::PAUSE,
            "Pause",
            "review-pause",
            !playing,
            pause_review,
        ))
        .child(transport(
            &STOP,
            "Stop",
            "review-stop",
            !active,
            stop_review,
        ))
}

fn done_button(k: &Kit, changed: bool) -> El {
    Button::new("Done")
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .disabled(changed)
        .on_press(|s: &mut AppState| {
            if super::super::handle(s, super::super::Event::CloseReview) {
                s.console.review_attempt = s.console.review_attempt.wrapping_add(1);
            }
        })
        .build(k)
        .key("review-done")
}

fn missing_card(k: &Kit, review: &Review, name: &str) -> El {
    let take_id = review.take_id;
    col()
        .key("console-missing")
        .w_full()
        .gap(space::S3)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    col()
                        .gap(2.0)
                        .child(
                            text(name.to_string())
                                .font(type_::title_lg(k))
                                .color(k.c.text_base),
                        )
                        .child(
                            text(copy::MISSING_FILE)
                                .font(type_::meta(k))
                                .color(k.c.danger.fg),
                        ),
                )
                .child(
                    IconButton::new(&TRASH)
                        .variant(IconButtonVariant::GhostDanger)
                        .control_size(ControlSize::Small)
                        .label(format!("Delete {name}"))
                        .on_press(move |s: &mut AppState| delete_take(s, take_id))
                        .build(k)
                        .key("review-trash"),
                ),
        )
        .child(chrome::card_surface(
            k,
            col()
                .key("review-missing")
                .gap(space::S2)
                .child(
                    text(copy::MISSING_AUDIO_HINT)
                        .font(type_::meta(k))
                        .color(k.c.text_muted)
                        .wrap(),
                )
                .child(
                    row()
                        .w_full()
                        .gap(space::S2)
                        .center_y()
                        .child(
                            Button::new(copy::LOCATE_AUDIO)
                                .variant(ButtonVariant::Outline)
                                .control_size(ControlSize::Regular)
                                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                                    locate_take(s, take_id, tx)
                                })
                                .build(k)
                                .key("review-locate"),
                        )
                        .child(
                            Button::new("Delete Take")
                                .variant(ButtonVariant::Danger)
                                .control_size(ControlSize::Regular)
                                .on_press(move |s: &mut AppState| delete_take(s, take_id))
                                .build(k)
                                .key("review-delete"),
                        )
                        .child(el().grow(1.0).a11y_hidden()),
                ),
        ))
        .child(row().w_full().justify_end().child(done_button(k, false)))
}

fn trim_card(s: &AppState, k: &Kit, review: &Review) -> El {
    let peaks = review.peaks.clone();
    let duration = review.duration.max(crate::domain::MIN_TRIM_DURATION);
    let start = review.draft_start;
    let end = review.draft_end;
    let dark = k.dark;
    let accent = theme::accent(crate::ui::scheme(s), dark);
    let ink = theme::section_color(SectionKind::Verse, dark);
    let canvas = canvas_with_live(
        &s.audio.capture.peaks().revision(),
        move |[w, h], _scale, shape| {
            trim_shape(shape, w, h, &peaks, start, end, duration, ink, accent)
        },
    )
    .key("trim-canvas")
    .role("group")
    .label(format!(
        "Trim range, {} to {} of {}",
        trim_clock(start),
        trim_clock(end),
        format_duration(duration)
    ))
    .w_full()
    .h(64.0)
    .on_drag(
        move |s: &mut AppState, drag: &mut rune::Drag, tx: &mut Tx| {
            if drag.w <= 0.0 {
                return;
            }
            let width = f64::from(drag.w);
            let pointer = f64::from(drag.x);
            let start_x = start / duration * width;
            let end_x = end / duration * width;
            if drag.phase == Phase::Down {
                s.console.trim_handle = if (pointer - start_x).abs() <= (pointer - end_x).abs() {
                    TrimHandle::Start
                } else {
                    TrimHandle::End
                };
            }
            if drag.phase == Phase::Move {
                let seconds = (pointer / width * duration).clamp(0.0, duration);
                match s.console.trim_handle {
                    TrimHandle::Start => change_trim(s, seconds, end),
                    TrimHandle::End => change_trim(s, start, seconds),
                }
                // Following the pointer must not rebuild the editor once per move.
                tx.instant();
            }
        },
    );

    chrome::card_surface(
        k,
        col().key("trim-card").gap(space::S2).child(canvas).child(
            row()
                .w_full()
                .items_center()
                .justify_center()
                .gap(4.0)
                .child(trim_slider(
                    k,
                    "trim-start",
                    "Trim start",
                    start,
                    duration,
                    start,
                    end,
                    true,
                ))
                .child(
                    text("–")
                        .font(type_::mono_caption(k))
                        .color(k.c.text_muted)
                        .a11y_hidden(),
                )
                .child(trim_slider(
                    k, "trim-end", "Trim end", end, duration, start, end, false,
                )),
        ),
    )
}

/// One trim boundary as a keyboard-operable range value.
///
/// Dragging the canvas stays the pointer path; these two values are what VoiceOver and the keyboard
/// use. Left/Right/Up/Down move the boundary in 0.5 s steps (`snap` rounds to 0.05 s), Home/End
/// jump to the ends, and `SetValue` from assistive technology works too.
#[allow(clippy::too_many_arguments)]
fn trim_slider(
    k: &Kit,
    key: &str,
    label: &str,
    seconds: f64,
    max: f64,
    start: f64,
    end: f64,
    is_start: bool,
) -> El {
    let step = move |s: &mut AppState, delta: i32| {
        let next = (seconds + f64::from(delta) * 0.5).clamp(0.0, max);
        if is_start {
            change_trim(s, next, end);
        } else {
            change_trim(s, start, next);
        }
    };
    el().key(key.to_owned())
        .role("slider")
        .label(label.to_owned())
        .range_value(seconds, 0.0, max)
        .range_step(0.5)
        .h(16.0)
        .px(5.0)
        .center()
        .radius(k.radius.sm)
        .on_step(move |s: &mut AppState, delta: i32, _tx: &mut Tx| step(s, delta))
        .on_step_limit(move |s: &mut AppState, max_end: bool, _tx: &mut Tx| {
            if max_end {
                if is_start {
                    change_trim(s, max, end);
                } else {
                    change_trim(s, start, max);
                }
            } else if is_start {
                change_trim(s, 0.0, end);
            } else {
                change_trim(s, start, 0.0);
            }
        })
        .on_set_value(move |s: &mut AppState, value: f64, _tx: &mut Tx| {
            if is_start {
                change_trim(s, value, end);
            } else {
                change_trim(s, start, value);
            }
        })
        .child(
            text(trim_clock(seconds))
                .font(type_::mono_caption(k))
                .color(k.c.text_muted),
        )
}

#[allow(clippy::too_many_arguments)]
fn trim_shape(
    mut shape: Shape,
    w: f32,
    h: f32,
    peaks: &[f32],
    start: f64,
    end: f64,
    duration: f64,
    ink: rune::Color,
    accent: rune::Color,
) -> Shape {
    if peaks.is_empty() {
        return shape;
    }
    let slot = w / peaks.len() as f32;
    let bar_w = (slot * 0.62).max(1.0);
    let span = (h - 10.0).max(2.0);
    let inside_start = (start / duration).clamp(0.0, 1.0) as f32 * w;
    let inside_end = (end / duration).clamp(0.0, 1.0) as f32 * w;
    for (index, value) in peaks.iter().enumerate() {
        let x = index as f32 * slot + (slot - bar_w) / 2.0;
        let is_inside = x + bar_w >= inside_start && x <= inside_end;
        let bar_h = (value.clamp(0.0, 1.0) * span).max(2.0);
        let y = (h - bar_h) / 2.0;
        let color = ink.alpha(if is_inside { 0.7 } else { 0.18 });
        shape = shape.rect([x, y, bar_w, bar_h], color);
    }
    // Accent boundaries and the two 7 × 30 capsule handles.
    for x in [inside_start, inside_end] {
        shape = shape.rect([x - 0.75, 4.0, 1.5, h - 8.0], accent);
        shape = shape.rect([x - 3.5, (h - 30.0) / 2.0, 7.0, 30.0], accent);
        for dot in 0..3 {
            let y = (h - 30.0) / 2.0 + 9.0 + dot as f32 * 5.0;
            shape = shape.rect([x - 0.75, y, 1.5, 2.0], rune::Color::WHITE.alpha(0.85));
        }
    }
    shape
}

/// Trim readout: `m:ss.d`, so a 0.05 s drag is visible.
fn trim_clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0);
    let minutes = (seconds / 60.0).floor() as i64;
    let rest = seconds - minutes as f64 * 60.0;
    format!("{minutes}:{rest:04.1}")
}
