use super::{Import, Phase, Stage, Target, cancel, choose, confirm};
use crate::app::AppState;
use crate::theme::{self, metrics, type_};
use crate::ui::{chords, chrome};
use rune::{Cx, El, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input};
use rune_kit::shell::{SplitView, Toolbar};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, Progress, SegmentedControl};

pub fn screen(s: &AppState, cx: &mut Cx<AppState>, k: &Kit) -> El {
    let phase = &s.import.phase;
    let saving = matches!(phase, Phase::Saving(_));
    let appending = s.import.target == Target::Current;
    let mut actions = row().gap(8.0).center_y().child(
        Button::new("Cancel")
            .control_size(ControlSize::Small)
            .disabled(saving)
            .on_press(cancel)
            .build(k)
            .key("import-cancel"),
    );
    let body = if matches!(phase, Phase::Review | Phase::Saving(_)) {
        actions = actions.child(
            Button::new(if saving {
                "Importing…"
            } else if appending {
                "Append to Song"
            } else {
                "Create Song"
            })
            .control_size(ControlSize::Small)
            .variant(ButtonVariant::Submit)
            .disabled(
                saving
                    || (appending && s.doc.song.is_none())
                    || (!appending && !s.import.valid_capo())
                    || s.library.scanning
                    || s.library.archive_write.is_some()
                    || super::library::capture_blocks_navigation(s)
                    || s.doc.pending_song.is_some()
                    || s.import.lines.is_empty(),
            )
            .on_press(confirm)
            .build(k)
            .key(if appending {
                "import-append"
            } else {
                "import-create"
            }),
        );
        review(s, cx, k)
    } else if matches!(phase, Phase::Reading(_)) {
        if s.import.stage == Stage::Preparing {
            progress(&s.import, k).w_full()
        } else {
            review(s, cx, k)
        }
    } else if *phase == Phase::Failed {
        chrome::empty_state(
            k,
            chrome::EmptyState {
                key: "import-error",
                icon: None,
                title: "Couldn’t import screenshot",
                hint: s.import.error.as_deref().unwrap_or_default(),
                action: Some(
                    Button::new("Choose Another Image…")
                        .on_press(choose)
                        .build(k)
                        .key("import-retry"),
                ),
            },
        )
        .w_full()
        .h_full()
        .fill(k.c.bg_base)
    } else {
        return el();
    };
    let toolbar = Toolbar::new()
        .center(
            text(if appending {
                "Append Screenshot"
            } else {
                "Import Screenshot"
            })
            .font(type_::title(k))
            .color(k.c.text_base),
        )
        .trailing(actions);
    SplitView::new(body)
        .titlebar_inset(cx.titlebar_inset())
        .toolbar(toolbar)
        .flat_main(true)
        .build(k)
        .key("import-screen")
}

fn progress(d: &Import, k: &Kit) -> El {
    let (label, value) = match d.stage {
        Stage::Preparing => ("Preparing screenshot…", None),
        Stage::Recognizing(value) => ("Recognizing lyrics and chords…", value),
        Stage::Formatting => ("Formatting song…", None),
    };
    col()
        .key("import-reading")
        .grow(1.0)
        .min_w(0.0)
        .w(0.0)
        .h_full()
        .fill(k.c.bg_base)
        .items_center()
        .justify_center()
        .child(
            col()
                .w(308.0)
                .gap(12.0)
                .child(
                    Progress::new(value)
                        .label(label)
                        .show_value()
                        .build(k)
                        .key("import-progress"),
                )
                .child(
                    text("Processing on this Mac")
                        .font(type_::label(k))
                        .color(k.c.text_muted),
                ),
        )
}

fn field(
    k: &Kit,
    key: &str,
    label: &str,
    value: &TextEdit,
    edit: fn(&mut AppState) -> &mut TextEdit,
) -> El {
    el().h(30.0)
        .radius(k.radius.sm)
        .border(1.0, k.c.border_base)
        .fill(k.c.bg_base)
        .px(8.0)
        .center_y()
        .child(
            text_input(value, type_::label(k))
                .single_line()
                .w_full()
                .key(key.to_owned())
                .label(label.to_owned())
                .color(k.c.text_base)
                .caret(k.c.text_base, k.selection())
                .placeholder(label.to_owned(), k.c.text_faint)
                .on_edit(edit)
                .on_input_change(|s: &mut AppState, _: &mut Tx| s.import.validate()),
        )
}

fn review(s: &AppState, cx: &mut Cx<AppState>, k: &Kit) -> El {
    let d = &s.import;
    let dark = crate::ui::dark(s, cx);
    let scale = cx.env().scale;
    let source = col()
        .key("import-original")
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .fill(k.c.bg_deep)
        .child(
            row()
                .h(54.0)
                .px(18.0)
                .center_y()
                .justify_between()
                .w_full()
                .child(text("Original").font(type_::title(k)).color(k.c.text_base))
                .child(
                    Button::new(if d.zoom { "Fit Image" } else { "Zoom In" })
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState, _: &mut Tx| s.import.zoom = !s.import.zoom)
                        .build(k)
                        .key("import-zoom"),
                ),
        )
        .child(chrome::hairline(k, scale))
        .child({
            let (pane_width, height) = cx
                .layout_with("import-original", |r| (r[2], r[3]))
                .unwrap_or((480.0, 720.0));
            let (w, h) = d.image.size();
            let width = (pane_width - 36.0).max(1.0);
            let width = if d.zoom {
                width * 1.75
            } else {
                width.min((height - 92.0).max(1.0) * w as f32 / h.max(1) as f32)
            };
            col()
                .key(if d.zoom {
                    "import-zoom-scroll"
                } else {
                    "import-image-scroll"
                })
                .grow(1.0)
                .min_h(0.0)
                .w_full()
                .scroll_xy()
                .child(
                    col()
                        .padding(18.0)
                        .w(pane_width.max(width + 36.0))
                        .items_center()
                        .child(
                            el().key("import-image")
                                .role("image")
                                .label("Original screenshot")
                                .pixels(&d.image)
                                .w(width)
                                .h(width * h as f32 / w.max(1) as f32)
                                .radius(k.radius.sm),
                        ),
                )
        });
    let split = row()
        .key("import-review")
        .w_full()
        .h_full()
        .child(source)
        .child(chrome::vline(k, scale));
    if matches!(d.phase, Phase::Reading(_)) {
        return split.child(progress(d, k));
    }
    let appending = d.target == Target::Current;
    let song_name = s.doc.song.as_ref().map(|song| song.name.as_str());
    let target = SegmentedControl::new(&["New Song", "Current Song"], Some(usize::from(appending)))
        .label("Destination")
        .width(Some(232.0))
        .on_pick(|s: &mut AppState, index, _| {
            let target = if index == 1 {
                Target::Current
            } else {
                Target::New
            };
            if s.import.target == target {
                return;
            }
            s.import.target = target;
            s.import.validate();
        });
    let mut target_row = row()
        .key("import-target-row")
        .w_full()
        .px(18.0)
        .h(54.0)
        .center_y()
        .gap(10.0)
        .child(text("Add to").font(type_::label(k)).color(k.c.text_muted))
        .child(target.build(k).key("import-target"));
    target_row = if appending {
        target_row.child(
            text(song_name.unwrap_or("Open a song to append"))
                .font(type_::label(k))
                .color(if song_name.is_some() {
                    k.c.text_base
                } else {
                    k.c.text_muted
                })
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
    } else {
        target_row.child(el().grow(1.0))
    };
    let mut draft = col()
        .key("import-draft")
        .w(0.0)
        .min_w(0.0)
        .grow(1.0)
        .h_full()
        .fill(k.c.bg_base)
        .child(
            target_row.child(
                Button::new(if d.editing { "Preview" } else { "Edit Sheet" })
                    .control_size(ControlSize::Small)
                    .disabled(d.editing && d.lines.is_empty())
                    .on_press(|s: &mut AppState, tx: &mut Tx| {
                        s.import.editing = !s.import.editing;
                        if s.import.editing {
                            tx.focus_when_shown("import-markup", false);
                        }
                    })
                    .build(k)
                    .key("import-toggle"),
            ),
        )
        .child(chrome::hairline(k, scale).key("import-target-rule"));
    if !appending {
        draft = draft
            .child(
                row()
                    .key("import-title-row")
                    .w_full()
                    .px(18.0)
                    .h(54.0)
                    .center_y()
                    .gap(10.0)
                    .child(
                        field(k, "import-title", "Song title", &d.title, |s| {
                            &mut s.import.title
                        })
                        .grow(1.0)
                        .min_w(0.0)
                        .w(0.0),
                    )
                    .child(text("Capo").font(type_::label(k)).color(k.c.text_muted))
                    .child(
                        field(k, "import-capo", "Capo", &d.capo, |s| &mut s.import.capo).w(52.0),
                    ),
            )
            .child(chrome::hairline(k, scale).key("import-title-rule"));
    }
    let help = if d.editing {
        if appending {
            "Put {Verse} on its own line to start a section; leading lines continue the last one. Place [G] before the syllable where it starts."
        } else {
            "Put {Verse} on its own line. Place [G] before the word or syllable where it starts."
        }
    } else if appending {
        if song_name.is_some() {
            "The lines are added after the last line. Leading lines continue the last section; add {Verse} to start one."
        } else {
            "Open a song in the workspace, then append this sheet to it."
        }
    } else if !d.inferred.is_empty() {
        "Check the outlined chords. They were matched by shape. Use Edit Sheet to make corrections."
    } else {
        "Compare the chords and lyrics with the original. Use Edit Sheet to correct them."
    };
    draft = draft.child(
        text(help)
            .key("import-help")
            .font(type_::label(k))
            .color(k.c.text_muted)
            .wrap()
            .w_full()
            .px(20.0)
            .py(12.0),
    );
    if let Some(message) = &d.error {
        draft = draft.child(
            text(message.clone())
                .key("import-validation")
                .role("alert")
                .wrap()
                .px(20.0)
                .font(type_::label(k))
                .color(theme::record_red(dark)),
        );
    } else if !d.hint.is_empty() {
        draft = draft.child(
            text(d.hint.clone())
                .key("import-hint")
                .wrap()
                .px(20.0)
                .font(type_::label(k))
                .color(k.c.text_base),
        );
    }
    draft = draft.child(if d.editing {
        editor(d, k)
    } else {
        preview(s, k, dark)
    });
    split.child(draft)
}

fn editor(d: &Import, k: &Kit) -> El {
    col()
        .key("import-edit-scroll")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec::default())
        .child(
            col().w_full().px(20.0).py(12.0).child(
                text_input(&d.markup, type_::mono_body(k))
                    .key("import-markup")
                    .label("Lyrics, sections and inline chords")
                    .w_full()
                    .wrap_anywhere()
                    .color(k.c.text_base)
                    .caret(k.c.text_base, k.selection())
                    .spellcheck(false)
                    .return_inserts_newline(true)
                    .on_edit(|s: &mut AppState| &mut s.import.markup)
                    .on_input_change(|s: &mut AppState, _: &mut Tx| {
                        s.import.hint.clear();
                        s.import.inferred.clear();
                        s.import.validate();
                    }),
            ),
        )
}

fn preview(s: &AppState, k: &Kit, dark: bool) -> El {
    let (style, chip) = chords::line_styles(s);
    let mut body = col().px(20.0).py(12.0).gap(10.0);
    let mut ordinal = 0;
    for (i, line) in s.import.lines.iter().enumerate() {
        if let Some(mark) = &line.section {
            body = body.child(
                chrome::section_tag(k, dark, mark.kind, &mark.title)
                    .key(format!("import-section-{i}"))
                    .mt(if i == 0 { 0.0 } else { 10.0 }),
            );
        }
        let mut line_view = col().key(format!("import-line-{i}")).gap(2.0);
        if !line.chords.is_empty() {
            let mut spaced = line.chords.clone();
            if s.lyric_edit_policy.space_chords {
                chords::resolve_chords_in_line(
                    &line.lyrics,
                    &mut spaced,
                    style,
                    chip,
                    crate::domain::ChordDisplay::identity(),
                );
            }
            let rects = chords::painted_rects(&line.lyrics, &spaced, style, chip);
            let mut lane = row().h(metrics::CHIP_H);
            let mut width = 0.0_f32;
            for (j, (chord, (x, right))) in spaced.iter().zip(rects).enumerate() {
                width = width.max(right);
                let mut pill = text(chord.name.clone())
                    .font(chip)
                    .color(k.c.text_base)
                    .key(format!("import-chord-{i}-{j}"))
                    .label(format!("Chord {}", chord.name))
                    .absolute(x, 0.0)
                    .h(metrics::CHIP_H)
                    .px(metrics::CHIP_INSET)
                    .center_y()
                    .radius(3.0)
                    .fill(theme::chip_bg(dark));
                if s.import.inferred.binary_search(&ordinal).is_ok() {
                    pill = pill
                        .border(1.0, theme::focus_ring(s.theme, dark))
                        .label(format!("Chord {}, matched by shape", chord.name));
                }
                ordinal += 1;
                lane = lane.child(pill);
            }
            line_view = line_view.child(lane.w(width));
        }
        if !line.lyrics.is_empty() || line.chords.is_empty() {
            line_view = line_view.child(
                text(line.lyrics.clone())
                    .font(style)
                    .color(k.c.text_base)
                    .min_h(18.0),
            );
        }
        body = body.child(line_view);
    }
    col()
        .key("import-preview")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll_xy()
        .child(body)
}
