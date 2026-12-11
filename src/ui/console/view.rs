//! The capture console's view: the record key, tempo/click row, meter, live waveform, trim review,
//! take list and input/mix popover.
//!
//! Read-only over [`AppState`]. The only state writes are inside handlers, which capture ids (or
//! `Copy` values), never indices. Audio work — capture, peaks, decode, device enumeration — stays
//! behind the audio module; this file binds `Live` handles and draws `Shape`s.

use rune::{El, Icon, Phase, Shape, Tx, canvas_with_live, col, el, icon, row, text};
use rune_kit::glyphs;
use rune_kit::{
    Button, ButtonSkin, ButtonVariant, Callout, ControlSize, IconButton, IconButtonVariant, Kit,
    State,
};

use crate::app::{AppState, ErrorKind};
use crate::audio::playback::PlaybackState;
use crate::audio::waveform::Peaks;
use crate::copy;
use crate::domain::SectionKind;
use crate::theme::{self, metrics, space, type_};
use crate::ui::chrome;
use crate::ui::keycap;

use super::machine::Capture;
use super::{
    cancel_recording, dismiss_failure, seek_fraction, seek_seconds, start_recording,
    stop_recording, toggle_input_popover, toggle_metronome_popover,
};

const PLAY_LABEL: &str = "Play";
const PAUSE_LABEL: &str = "Pause";

/// The metronome glyph. No kit slot, so the console owns it like the shell owns its product icons.
static CLICK: Icon = Icon {
    name: "console-click",
    view: 16.0,
    body: r#"<path d="M6.4 2.4H9.6L12.6 13.2H3.4Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/><path d="M3.4 14.2H12.6" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/><path d="M8 12.2L10.1 5.1" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/>"#,
};

static MIC: Icon = Icon {
    name: "console-mic",
    view: 16.0,
    body: r#"<rect x="5.8" y="1.8" width="4.4" height="8" rx="2.2" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M3.5 7.5a4.5 4.5 0 0 0 9 0M8 12v2.2" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" fill="none"/>"#,
};

pub(super) static TRASH: Icon = Icon {
    name: "console-trash",
    view: 16.0,
    body: r#"<path d="M2.8 4.2H13.2M6.2 4.2V2.6H9.8V4.2M4 4.2L4.7 13.4H11.3L12 4.2M6.5 6.4V11.4M9.5 6.4V11.4" stroke="currentColor" stroke-width="1.1" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

mod input;
mod metronome;
mod quick;
mod review;
mod take_info;
mod takes;

/// The take row's right-click menu for the shell's root overlay layer.
pub(super) fn take_menu_layer(s: &AppState, k: &Kit) -> Vec<El> {
    takes::menu_layer(s, k)
}

/// The console's popovers, built for the shell's root overlay layer.
///
/// Mounting them inside the pane puts them under the sheet, which the root layer paints after
/// every pane: the popover opened from the console footer must be in this layer to sit on top.
pub(super) fn popover_layer(s: &AppState, k: &Kit) -> Vec<El> {
    let mut layer = Vec::new();
    input::overlay(s, k, &mut layer);
    metronome::overlay(s, k, &mut layer);
    take_info::overlay(s, k, &mut layer);
    layer
}

pub fn view(s: &AppState, k: &Kit) -> El {
    let mut layer = Vec::new();
    // The pinned take stays put above the takes list in every capture state — including while
    // a new take records underneath it and while a review sheet edits below it. The one
    // exception is a first-ever recording: `main_take()` falls back to the fresh take itself,
    // and showing it as the pinned card would reveal the row the fresh review hides until
    // Done — so the card is suppressed while that review is open and returns on Done.
    let fresh_take = s
        .console
        .reviewing()
        .filter(|review| review.fresh)
        .map(|review| review.take_id);
    let pinned = s
        .doc
        .song
        .as_ref()
        .and_then(|song| Some((song, song.main_take()?)))
        .filter(|(_, take)| Some(take.id) != fresh_take);
    let mut pane = col()
        .key("console")
        .w_full()
        .h_full()
        .gap(space::S2)
        .padding(metrics::CONSOLE_PAD)
        .pb(0.0);

    pane = pane.child(header(k));

    if let Some((song, take)) = pinned {
        pane = pane.child(quick::pinned_card(s, k, song, take, &mut layer));
    }

    if let Some(callout) = failure(s, k) {
        pane = pane.child(callout);
    }
    if let PlaybackState::Failed(message) = s.audio.playback.state() {
        pane = pane.child(playback_failure(&message, k));
    }
    if let Some(note) = &s.console.metronome_error {
        pane = pane.child(
            text(note.clone())
                .key("metronome-error")
                .font(type_::meta(k))
                .color(k.c.danger.fg)
                .wrap(),
        );
    }

    // Starting/Finishing keep their transient busy card between the pinned take and the list;
    // Recording and Review live in the bottom sheet below instead.
    let countdown = s.console.capture.countdown_seconds();
    if countdown.is_none()
        && matches!(
            s.console.capture,
            Capture::Starting { .. } | Capture::Finishing { .. }
        )
    {
        pane = pane.child(busy(s, k));
    }

    let pinned_id = pinned.map(|(_, take)| take.id);
    pane = pane.child(takes::list(s, k, pinned_id, &mut layer));
    if shows_strip(s, pinned_id) {
        pane = pane.child(transport(s, k));
    }

    // The bottom surface by state: the recording sheet while recording, the review sheet
    // while any review is open (no footer record key or chips under it), and the footer —
    // destination, record key, chips — while Armed/Failed or busy.
    pane = match &s.console.capture {
        _ if let Some(seconds) = countdown => pane.child(countdown_sheet(s, k, seconds)),
        Capture::Recording { .. } => pane
            .child(recording_sheet(s, k))
            .child(console_footer(s, k, &mut layer)),
        Capture::Review(review) => pane.child(review::review_sheet(s, k, review)),
        _ => pane.child(console_footer(s, k, &mut layer)),
    };

    pane.children(layer)
}

/// The shared strip is the supplementary player for auditions outside the pinned take. It
/// never competes with the recording sheet, and every review carries its own transport inside
/// the sheet, so the strip stays out of both.
fn shows_strip(s: &AppState, pinned_id: Option<crate::domain::TakeId>) -> bool {
    match &s.console.capture {
        Capture::Starting { .. } | Capture::Recording { .. } | Capture::Finishing { .. } => false,
        Capture::Review(_) => false,
        _ => {
            pinned_id.is_none()
                || matches!(s.audio.playback.state(), PlaybackState::Failed(_))
                || (s.audio.playback.is_active() && s.console.auditioned_take != pinned_id)
        }
    }
}

fn header(k: &Kit) -> El {
    row()
        .key("console-header")
        .w_full()
        .center_y()
        .child(text("Takes").font(type_::display(k)).color(k.c.text_base))
}

fn input_chip(s: &AppState, k: &Kit) -> El {
    let label = s
        .console
        .device
        .as_ref()
        .and_then(|id| s.console.devices.iter().find(|device| &device.id == id))
        .map(|device| device.name.clone())
        .unwrap_or_else(|| "System Default".to_string());
    Button::new("Input & Mix")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .icon(&MIC)
        .trailing(icon(&glyphs::CHEVRON_DOWN, 10.0))
        .on_press(|s: &mut AppState| toggle_input_popover(s))
        .build(k)
        .help(format!("Input: {label}"))
        .key("console-input")
}

// --- busy -------------------------------------------------------------------

/// Whether capture failed because the microphone is blocked (#51): the record key becomes the
/// single retry path and the failure card carries no duplicate of its own.
fn mic_blocked(s: &AppState) -> bool {
    matches!(
        &s.console.capture,
        Capture::Failed { error, .. } if error.kind == ErrorKind::MicDenied
    )
}

fn busy(s: &AppState, k: &Kit) -> El {
    let finishing = matches!(s.console.capture, Capture::Finishing { .. });
    // Spinner + status text only: the footer's record key reads "Cancel recording"
    // while busy, so this card carries no key — and no duplicate Cancel — of its own.
    col()
        .key(if finishing {
            "console-finishing"
        } else {
            "console-starting"
        })
        .w_full()
        .items_center()
        .py(space::S3)
        .gap(space::S2)
        .child(
            row()
                .gap(space::S1)
                .center_y()
                .child(rune_kit::Spinner::new().size(14.0).build(k))
                .child(
                    text(if finishing {
                        "Finishing…"
                    } else {
                        "Starting…"
                    })
                    .font(type_::meta(k))
                    .color(k.c.text_muted),
                ),
        )
}

pub(super) fn record_key(s: &AppState, k: &Kit) -> El {
    let recording = s.console.capture.is_recording();
    let busy = matches!(
        s.console.capture,
        Capture::Starting { .. } | Capture::Finishing { .. }
    );
    // #51: the key used to be always enabled — inert with no song, a silent repeat of a
    // mic-denied failure beside its duplicate "Try again", and a silent discard of an unsaved
    // trim draft in Review. Each state is now visually and assistively distinct:
    let no_song = s.doc.song.is_none() && !recording && !busy;
    let blocked = mic_blocked(s) && !no_song;
    let review_changed = s.console.reviewing().is_some_and(|review| review.changed());
    let (label, help) = if recording {
        (copy::STOP_RECORDING, copy::STOP_RECORDING)
    } else if s.console.capture.countdown_seconds().is_some() {
        (
            "Cancel countdown",
            "Cancel the countdown before recording starts",
        )
    } else if busy {
        ("Cancel recording", "Cancel recording")
    } else if blocked {
        // The single retry path after a mic-denied failure: labelled as a retry, with the mic
        // glyph instead of the record disc, and help naming the fix.
        (copy::RECORD_RETRY, copy::RECORD_MIC_BLOCKED_HELP)
    } else if no_song {
        (copy::RECORD_TAKE, copy::RECORD_NO_SONG_HELP)
    } else if review_changed {
        // Pressing asks before discarding the draft (see `start_recording`); say so up front.
        (copy::RECORD_NEW_TAKE, copy::RECORD_DISCARD_TRIM_HELP)
    } else {
        (copy::RECORD_TAKE, copy::RECORD_TAKE)
    };
    let variant = if recording {
        ButtonVariant::Danger
    } else {
        ButtonVariant::Contrast
    };
    let skin = ButtonSkin::for_variant(k, variant);
    let ink = skin.ink;
    let mut key = row()
        .key("record-key")
        .w_full()
        .h(metrics::RECORD_KEY_H)
        .px(11.0)
        .gap(space::S1)
        .radius(k.radius.md)
        .center_y()
        .role("button")
        .label(label)
        .help(help)
        .disabled(no_song);
    if help != label {
        // Explicit, not just the tooltip: a disabled key has no press handler, and the tree
        // only falls back to help-as-description for interactive elements — the reason must
        // still be read aloud (#51).
        key = key.description(help);
    }
    if recording || busy {
        key = key.child(el().size(8.0, 8.0).radius(1.0).fill(ink).a11y_hidden());
    } else if blocked {
        key = key.child(icon(&MIC, 13.0).color(ink).a11y_hidden());
    } else {
        key = key.child(el().size(8.0, 8.0).radius(4.0).fill(ink).a11y_hidden());
    }
    key = key
        .child(text(label).font(type_::title(k)).color(ink).a11y_hidden())
        .child(el().grow(1.0).a11y_hidden());
    if !busy || s.console.capture.countdown_seconds().is_some() {
        // ⌘R as two physical caps in the button's own ink: near-black on Record take,
        // the danger ink on Stop recording.
        key = key.child(keycap::keycaps_on_ink(&["⌘", "R"], ink).key("record-key-shortcut"));
    }
    let key = skin.paint(
        k,
        key,
        if no_song {
            State::Disabled
        } else {
            State::Rest
        },
        !no_song,
    );
    if no_song {
        // Disabled keys carry no press handler, so the key cannot invite an inert press (#51).
        return key;
    }
    key.on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
        let acted = if recording {
            stop_recording(s)
        } else if busy {
            super::cancel_countdown(s, tx) || cancel_recording(s)
        } else {
            start_recording(s)
        };
        // A press that only raised the discard confirm — or was refused — changed nothing and
        // must not announce a start or stop (#51).
        if acted {
            super::announce_capture(s, tx);
        }
    })
}

// --- recording --------------------------------------------------------------

fn countdown_sheet(s: &AppState, k: &Kit, seconds: u8) -> El {
    col()
        .key("recording-countdown")
        .w_full()
        .py(space::S3)
        .gap(space::S3)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(space::S2)
                .child(
                    text("Recording in")
                        .font(type_::title(k))
                        .color(k.c.text_muted),
                )
                .child(
                    text(seconds.to_string())
                        .key("recording-countdown-seconds")
                        .font(type_::elapsed(k))
                        .color(k.c.text_base),
                ),
        )
        .child(record_key(s, k))
}

/// The red live dot and its tracked label, shared by the recording and fresh-review sheets.
pub(super) fn live_label(k: &Kit, label: &str) -> El {
    row()
        .gap(6.0)
        .center_y()
        .child(
            el().size(8.0, 8.0)
                .radius(4.0)
                .fill(theme::record_red(k.dark))
                .a11y_hidden(),
        )
        .child(
            text(label.to_owned())
                .font(type_::tracked_label(k))
                .color(theme::record_red(k.dark)),
        )
}

/// A take's section tag: the section's live kind/title when it is still in the open song, its
/// snapshot otherwise. An entire-song take (`None`) is tagged as such — never as a fallback
/// Verse/Untitled.
pub(super) fn section_tag_for(
    s: &AppState,
    k: &Kit,
    section: Option<crate::domain::SectionId>,
    fallback_title: &str,
) -> El {
    match section {
        None => chrome::section_tag(k, k.dark, SectionKind::Intro, crate::domain::ENTIRE_SONG),
        Some(id) => match s
            .doc
            .song
            .as_ref()
            .and_then(|song| song.section(id))
            .map(|section| (section.kind, section.title.to_string()))
        {
            Some((kind, title)) => chrome::section_tag(
                k,
                k.dark,
                kind,
                if title.trim().is_empty() {
                    copy::UNTITLED_SECTION
                } else {
                    &title
                },
            ),
            None => chrome::section_tag(
                k,
                k.dark,
                SectionKind::Intro,
                if fallback_title.trim().is_empty() {
                    crate::domain::ENTIRE_SONG
                } else {
                    fallback_title
                },
            ),
        },
    }
}

/// The bottom recording sheet: the live header (section tag on the right carries the
/// attribution, so the footer destination selector is not repeated here), the clock and input
/// meter, the live waveform, and the one Stop recording key.
fn recording_sheet(s: &AppState, k: &Kit) -> El {
    let elapsed = s.audio.capture.elapsed();
    let (target, plan_title) = match &s.console.capture {
        Capture::Recording { target, plan, .. } => (*target, plan.section_title.clone()),
        _ => (None, String::new()),
    };
    col()
        .key("recording-sheet")
        .w_full()
        // No top rule, as in the review sheet: whitespace (the pane's gap plus this top
        // padding) separates the sheet from the takes list above it.
        .pt(space::S3)
        .gap(space::S3)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(live_label(k, "RECORDING"))
                .child(section_tag_for(s, k, target, &plan_title)),
        )
        .child(
            col()
                .key("console-recording")
                .w_full()
                .gap(space::S2)
                .child(
                    row()
                        .w_full()
                        .gap(space::S3)
                        .justify_between()
                        .center_y()
                        .child(
                            text(clock(elapsed))
                                .font(type_::elapsed(k))
                                .color(k.c.text_base)
                                .live_text(&s.console.elapsed_text),
                        )
                        .child(meter(s, k)),
                )
                .child(waveform_card(
                    s,
                    k,
                    &format!("Live waveform, {} recorded", clock(elapsed)),
                )),
        )
        .child(record_key(s, k))
}

fn meter(s: &AppState, k: &Kit) -> El {
    let level = s.audio.capture.level();
    let hot = level.get() > 0.85;
    let color = if hot {
        theme::record_red(k.dark)
    } else {
        k.c.success.fg
    };
    row()
        .key("level-meter")
        .role("meter")
        .label("Input level")
        .range_value(0.0, 0.0, 1.0)
        .live_range_value(&level)
        .w(64.0)
        .h(6.0)
        .radius(3.0)
        .fill(k.c.border_muted)
        .clip_rounded(3.0)
        .child(
            el().key("level-meter-fill")
                .h_full()
                .w_full()
                .origin(0.0, 0.5)
                .radius(3.0)
                .fill(color)
                .live_w_frac(&level),
        )
}

/// The live trace the recording card binds. Reading through `capture` means a backend swap always
/// changes the waveform with it; there is no cached alias to keep in sync.
pub(super) fn live_peaks(s: &AppState) -> Peaks {
    s.audio.capture.peaks().clone()
}

fn waveform_card(s: &AppState, k: &Kit, summary: &str) -> El {
    let peaks = live_peaks(s);
    let dark = k.dark;
    let canvas = canvas_with_live(&peaks.revision(), move |[w, h], _scale, shape| {
        let slot = 3.5_f32;
        let count = (((w + 1.5) / slot).floor() as usize).max(1);
        let values = peaks.bars(count);
        live_bars(shape, w, h, &values, dark)
    })
    .key("live-waveform")
    .role("img")
    .label(summary.to_owned())
    .w_full()
    .h(metrics::WAVE_CARD_H);

    chrome::card_surface(k, col().key("waveform-card").child(canvas))
}

fn live_bars(mut shape: Shape, w: f32, h: f32, values: &[f32], dark: bool) -> Shape {
    if values.is_empty() {
        return shape;
    }
    let slot = 3.5;
    let bar_w = 2.0;
    let span = (h - 10.0).max(2.0);
    let offset = (w - values.len() as f32 * slot) / 2.0;
    let ink = theme::section_color(SectionKind::Verse, dark);
    let red = theme::record_red(dark);
    for (index, value) in values.iter().enumerate() {
        let bar_h = (value.clamp(0.0, 1.0) * span).max(2.0);
        let x = offset + index as f32 * slot;
        let y = (h - bar_h) / 2.0;
        let color = if index + 8 >= values.len() { red } else { ink };
        shape = shape.rect([x, y, bar_w, bar_h], color);
    }
    shape
}

// --- metronome --------------------------------------------------------------

fn console_footer(s: &AppState, k: &Kit, layer: &mut Vec<El>) -> El {
    // The bottom bar under the takes list (and under the recording sheet while recording):
    //
    // * Armed/Failed: the record destination, the record key, then the chips — no hairline
    //   above the destination.
    // * Starting/Finishing: the hairline, the Cancel recording key, then the chips.
    // * Recording: only the chips — the sheet above carries the one Stop key.
    //
    // Review mounts no footer at all: the review sheet is the bottom surface there.
    let chips = row()
        .w_full()
        .justify_between()
        .center_y()
        .gap(space::S1)
        .child(input_chip(s, k))
        .child(metronome_chip(s, k));
    let mut footer = col()
        .key("console-footer")
        .w_full()
        .gap(space::S2)
        .pb(space::S1);
    match &s.console.capture {
        Capture::Armed | Capture::Failed { .. } => {
            if s.doc.song.is_some() {
                footer = footer.child(quick::destination(s, k, layer));
            }
            footer.child(record_key(s, k)).child(chips)
        }
        Capture::Recording { .. } => footer.child(chips),
        _ => footer
            .child(chrome::hairline(k, 1.0))
            .child(record_key(s, k))
            .child(chips),
    }
}

fn metronome_chip(s: &AppState, k: &Kit) -> El {
    let on = s.console.click;
    Button::new("Metronome")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .icon(&CLICK)
        .trailing(icon(&glyphs::CHEVRON_DOWN, 10.0))
        .pressed(on)
        .on_press(|s: &mut AppState| toggle_metronome_popover(s))
        .build(k)
        .help(if on { "Metronome on" } else { "Metronome off" })
        .key("console-metronome")
}

// --- transport --------------------------------------------------------------

/// The supplementary player strip for review and auditions outside the pinned take.
///
/// The transport reads `PlaybackState`; the playhead is a `Live<f32>` bound with `live_w_frac`, so
/// progress moves without a per-tick view commit. The elapsed clock is the console's live text
/// (capture and playback share the one timecode). The track is a real slider: a click or drag
/// seeks inside the take's trim window, and ←/→ move it in 5 s steps.
fn transport(s: &AppState, k: &Kit) -> El {
    let state = s.audio.playback.state();
    let playing = state == PlaybackState::Playing;
    let failure = match &state {
        PlaybackState::Failed(message) => Some(message.clone()),
        _ => None,
    };
    let transport_icon: &'static Icon = if playing {
        &chrome::icons::PAUSE
    } else {
        &chrome::icons::PLAY
    };
    let progress = s.audio.playback.progress();
    let duration = s.audio.playback.duration();
    let elapsed = s.audio.playback.elapsed();
    // A take owns the output (Starting/Recording/Finishing). Disable the strip's control as well
    // as guarding the action, so the button cannot invite a second audio path (#38).
    let capture_in_progress = s.console.capture.attempt().is_some();

    let mut body = row()
        .key("strip")
        .w_full()
        .h(metrics::STRIP_H)
        .fill(k.c.bg_deep)
        .gap(space::S2)
        .center_y()
        .child(
            IconButton::new(transport_icon)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label(if playing { PAUSE_LABEL } else { PLAY_LABEL })
                .disabled(capture_in_progress)
                .on_press_tx(crate::actions::toggle_playback)
                .build(k)
                .key("strip-play"),
        )
        .child(
            text(clock(elapsed))
                .key("strip-elapsed")
                .font(type_::mono_caption(k))
                .color(k.c.text_muted)
                .live_text(&s.console.elapsed_text),
        )
        .child(
            text(format!("/ {}", clock(duration)))
                .key("strip-duration")
                .font(type_::mono_caption(k))
                .color(k.c.text_faint),
        );

    body = match failure {
        Some(message) => body.child(
            text(message)
                .key("strip-failure")
                .font(type_::meta(k))
                .color(k.c.danger.fg)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        ),
        None => body.child(seek_surface(
            el().key("strip-progress")
                .grow(1.0)
                .min_w(40.0)
                .h(10.0)
                .radius(5.0)
                .fill(k.c.border_muted)
                .clip_rounded(5.0)
                // Vertical centring only: `.center()` also centres horizontally, which makes a
                // fraction-width fill grow out from the middle instead of from the left.
                .center_y()
                .child(
                    el().key("strip-progress-fill")
                        .h(4.0)
                        .w_full()
                        .radius(2.0)
                        .fill(k.c.text_accent)
                        // `live_w_frac` anchors at the element's origin (default centre); a
                        // progress bar must grow from its left edge.
                        .origin(0.0, 0.5)
                        .live_w_frac(&progress)
                        .a11y_hidden(),
                ),
            elapsed,
            duration,
        )),
    };

    body
}

fn seek_surface(surface: El, elapsed: f64, duration: f64) -> El {
    surface
        .role("slider")
        .label("Playback position")
        .range_value(elapsed, 0.0, duration)
        .range_step(5.0)
        .on_drag(|s: &mut AppState, drag: &mut rune::Drag, tx: &mut Tx| {
            if drag.w > 0.0 && drag.phase != Phase::Up {
                seek_fraction(s, (drag.x / drag.w).clamp(0.0, 1.0));
                tx.instant();
            }
        })
        .on_step(|s: &mut AppState, delta: i32, tx: &mut Tx| {
            let target = s.audio.playback.elapsed() + f64::from(delta) * 5.0;
            seek_seconds(s, target);
            tx.instant();
        })
        .on_step_limit(|s: &mut AppState, max: bool, tx: &mut Tx| {
            seek_seconds(
                s,
                if max {
                    s.audio.playback.duration()
                } else {
                    0.0
                },
            );
            tx.instant();
        })
        .on_set_value(|s: &mut AppState, value: f64, tx: &mut Tx| {
            seek_seconds(s, value);
            tx.instant();
        })
}

// --- failures ---------------------------------------------------------------

/// The player's terminal failure. It stays visible until the next audition replaces it, so a
/// dead output device or an undecodable take is never silent.
fn playback_failure(message: &str, k: &Kit) -> El {
    col().key("playback-failure").w_full().child(
        Callout::danger()
            .title("Couldn't play take")
            .description(message.to_string())
            .role("alert")
            .build(k)
            .w_full(),
    )
}

fn failure(s: &AppState, k: &Kit) -> Option<El> {
    let Capture::Failed { error, interrupted } = &s.console.capture else {
        return None;
    };
    let mut callout = if *interrupted {
        Callout::warning()
    } else {
        Callout::danger()
    };
    let (title, description) = match error.kind {
        ErrorKind::MicDenied => (copy::MIC_DENIED.to_string(), error.detail.clone()),
        ErrorKind::MicInUse => (
            if *interrupted {
                "Recording stopped".to_string()
            } else {
                "Microphone unavailable".to_string()
            },
            error.detail.clone(),
        ),
        ErrorKind::DiskFull => ("Disk full".to_string(), error.detail.clone()),
        ErrorKind::CaptureEncode => (
            copy::CAPTURE_ENCODE_FAILED.to_string(),
            error.detail.clone(),
        ),
        ErrorKind::CaptureOverflow => (copy::CAPTURE_OVERFLOW.to_string(), error.detail.clone()),
        ErrorKind::MissingFile => (copy::MISSING_FILE.to_string(), error.detail.clone()),
        ErrorKind::DecodeFailed => ("Couldn't decode take".to_string(), error.detail.clone()),
        ErrorKind::AudioOpen => (
            "Couldn't open audio output".to_string(),
            error.detail.clone(),
        ),
        ErrorKind::PlaybackBounds => ("Can't play this trim".to_string(), error.detail.clone()),
        ErrorKind::NothingToPlay => ("Nothing to play".to_string(), error.detail.clone()),
        ErrorKind::CaptureBusy => ("Stop the take first".to_string(), error.detail.clone()),
        ErrorKind::Store => ("Could not save the take".to_string(), error.detail.clone()),
    };
    callout = callout.title(title).role("alert");
    if !description.is_empty() {
        callout = callout.description(description);
    }
    if error.kind == ErrorKind::MicDenied {
        callout = callout.action(
            Button::new(copy::OPEN_SETTINGS)
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|_s: &mut AppState| {
                    // Rune's `Tx::open_url` refuses the settings URL scheme, so AppKit opens it.
                    let _ = crate::ui::system_settings::open_microphone_settings();
                })
                .build(k)
                .key("mic-open-settings"),
        );
    }
    // No "Try again" here (#51): the record key in the footer below is the one retry path — after
    // a mic-denied failure it reads as a labelled retry with the fix in its help. Dismissing the
    // callout (×) returns to Armed, where the same key records afresh.
    Some(
        col().key("console-failure").w_full().gap(space::S1).child(
            callout
                .closable()
                .on_close(|s: &mut AppState| dismiss_failure(s))
                .build(k),
        ),
    )
}

// --- helpers ----------------------------------------------------------------

/// `m:ss`, floored (a recording clock never rounds up into the next second).
pub fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0).floor() as i64;
    format!("{}:{:02}", total / 60, total % 60)
}
