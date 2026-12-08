//! Review: the take name, the 160-bar trim card with its two drag handles, and Save/Revert.

use rune::{El, Phase, Shape, Tx, canvas_with_live, col, el, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit};

use crate::app::AppState;
use crate::copy;
use crate::domain::{SectionKind, format_duration, next_take_number, take_display_name};
use crate::theme::{self, space, type_};
use crate::ui::chrome;

use super::super::machine::Review;
use super::super::{TrimHandle, change_trim, delete_take, revert_review, save_review_version};
use super::{REVIEW_NAME, TRASH, TRIM_READOUT, record_key};

// --- review -----------------------------------------------------------------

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
    let next = s.doc.song.as_ref().map(next_take_number).unwrap_or(1);
    let changed = review.changed();

    col()
        .key("console-review")
        .w_full()
        .gap(space::S2)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    col()
                        .gap(2.0)
                        .child(text(name).font(REVIEW_NAME).color(k.c.text_base))
                        .child(
                            text(format_duration(review.draft_duration()))
                                .font(type_::META)
                                .color(k.c.text_muted),
                        ),
                )
                .child({
                    let take_id = review.take_id;
                    IconButton::new(&TRASH)
                        .variant(IconButtonVariant::GhostDanger)
                        .control_size(ControlSize::Small)
                        .label("Delete take")
                        .on_press(move |s: &mut AppState| delete_take(s, take_id))
                        .build(k)
                        .key("review-trash")
                }),
        )
        .child(trim_card(s, k, review))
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
                        .on_press(|s: &mut AppState| save_review_version(s))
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
                .child(record_key(s, k)),
        )
}

fn trim_card(s: &AppState, k: &Kit, review: &Review) -> El {
    let peaks = review.peaks.clone();
    let duration = review.duration.max(crate::domain::MIN_TRIM_DURATION);
    let start = review.draft_start;
    let end = review.draft_end;
    let dark = k.dark;
    let accent = theme::accent(dark);
    let ink = theme::section_color(SectionKind::Verse, dark);
    let canvas = canvas_with_live(&s.audio.peaks.revision(), move |[w, h], _scale, shape| {
        trim_shape(shape, w, h, &peaks, start, end, duration, ink, accent)
    })
    .key("trim-canvas")
    .role("group")
    .label("Trim range")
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
        col().key("trim-card").gap(space::S1).child(canvas).child(
            col().w_full().items_center().child(
                text(format!(
                    "{} – {}  ·  {}",
                    trim_clock(start),
                    trim_clock(end),
                    format_duration(review.draft_duration())
                ))
                .font(TRIM_READOUT)
                .color(k.c.text_muted),
            ),
        ),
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
