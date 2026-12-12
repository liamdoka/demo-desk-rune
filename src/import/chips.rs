//! Recover isolated pills missed by OCR using repeated glyphs in this screenshot.
//! Only inspect rows with recognized chords. Unboxed text falls back to Vision.
use super::{Row, Word, is_chord};
use std::collections::HashMap;

struct Chip {
    x: f32,
    width: f32,
    glyph: Vec<u8>,
}

fn detect(row: &Row, rgba: &[u8], width: usize, height: usize) -> Vec<Chip> {
    let center = (row[0].y * height as f32) as usize;
    let half = (row[0].h * height as f32 * 0.36) as usize;
    if width == 0 || half < 3 || center < half || center + half >= height {
        return vec![];
    }
    let gray = |x: usize, y: usize| i16::from(rgba[(y * width + x) * 4 + 1]);
    // A pill has a continuous background behind the glyph, unlike a plain chord.
    let background = gray(0, center);
    let top = center - half;
    let bottom = center + half;
    let mut start = None;
    let mut boxes = vec![];
    for x in 0..width {
        if (top..=bottom).all(|y| (gray(x, y) - background).abs() >= 12) {
            start.get_or_insert(x);
        } else if let Some(left) = start.take() {
            let span = x - left;
            if span < half || span > half * 16 {
                continue;
            }
            // Tight ink bounds make the key independent of padding and vertical OCR jitter.
            let mut ink = vec![];
            for y in center.saturating_sub(half * 2)..(center + half * 2).min(height) {
                for col in left..x {
                    if (gray(col, y) - background).abs() > 110 {
                        ink.push((col, y));
                    }
                }
            }
            if ink.len() < 8 {
                continue;
            }
            let min_x = ink.iter().map(|p| p.0).min().unwrap_or(left);
            let min_y = ink[0].1;
            let mut glyph = vec![0; span * half * 4];
            for (col, y) in ink {
                glyph[(y - min_y) * span + col - min_x] = 1;
            }
            glyph.truncate(glyph.iter().rposition(|&b| b == 1).unwrap_or(0) + 1);
            boxes.push(Chip {
                x: min_x as f32 / width as f32,
                width: span as f32 / width as f32,
                glyph,
            });
        }
    }
    boxes
}

fn matches(word: &Word, chip: &Chip) -> bool {
    (word.x - chip.x).abs() < chip.width * 0.55 && word.w < chip.width * 1.7
}

pub(super) fn recover(rows: &mut [Row], rgba: &[u8], w: usize, h: usize, review: &mut Vec<String>) {
    let mut labels = HashMap::new();
    let mut candidates = vec![];
    for (index, row) in rows.iter().enumerate() {
        let count = row.iter().filter(|word| is_chord(&word.text)).count();
        if count * 2 <= row.len() {
            continue;
        }
        let chips = detect(row, rgba, w, h);
        for chip in &chips {
            if let Some(word) = row
                .iter()
                .find(|word| matches(word, chip) && is_chord(&word.text))
            {
                let label = labels
                    .entry(chip.glyph.clone())
                    .or_insert(Some(word.text.clone()));
                if label.as_ref() != Some(&word.text) {
                    *label = None;
                }
            }
        }
        candidates.push((index, chips));
    }
    let mut missing = 0;
    for (index, chips) in candidates {
        let row = &mut rows[index];
        // Vision can give a single letter a very wide box when several chords
        // form one observation. Match its leading edge once, not its whole box.
        let mut assigned = vec![false; row.len()];
        for chip in chips {
            let label = labels.get(&chip.glyph).and_then(Option::as_ref);
            let nearest = row
                .iter()
                .zip(&assigned)
                .enumerate()
                .filter(|(_, (word, used))| {
                    !**used
                        && is_chord(&word.text)
                        && (word.x - chip.x).abs()
                            < chip.width * if label == Some(&word.text) { 0.9 } else { 0.55 }
                })
                .min_by(|(_, (a, _)), (_, (b, _))| {
                    (a.x - chip.x).abs().total_cmp(&(b.x - chip.x).abs())
                });
            if let Some((j, _)) = nearest {
                assigned[j] = true;
                row[j].x = chip.x;
                continue;
            }
            if let Some(label) = label {
                row.push(Word {
                    inferred: true,
                    text: label.clone(),
                    x: chip.x,
                    w: chip.width,
                    y: row[0].y,
                    h: row[0].h,
                });
            } else {
                missing += 1;
            }
        }
        row.sort_by(|a, b| a.x.total_cmp(&b.x));
        // A merged OCR token can cover several recovered chips (e.g. "GC").
        // Suppress its warning only if the labels in that box account for it exactly.
        let mut merged = vec![];
        for (i, word) in row
            .iter()
            .enumerate()
            .filter(|(_, word)| !is_chord(&word.text))
        {
            let labels = row
                .iter()
                .filter(|other| {
                    is_chord(&other.text) && other.x >= word.x && other.x < word.x + word.w
                })
                .map(|other| other.text.as_str())
                .collect::<String>();
            if labels == word.text {
                merged.push(i);
            }
        }
        for i in merged.into_iter().rev() {
            row.remove(i);
        }
    }
    if missing > 0 {
        review.push(format!(
            "Check for missing chords ({missing} unreadable chips)."
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_missing_repeats_without_duplicating_wide_ocr_boxes() {
        let mut rgba = vec![255; 100 * 100 * 4];
        for (x, y) in [(10, 20), (50, 20), (10, 70), (50, 70)] {
            for col in x..x + 14 {
                for line in y - 9..y + 9 {
                    rgba[(line * 100 + col) * 4 + 1] =
                        if (x + 5..x + 9).contains(&col) && (y - 5..y + 5).contains(&line) {
                            0
                        } else {
                            230
                        };
                }
            }
        }
        let g = |x, y, w| Word {
            text: "G".into(),
            x,
            y,
            w,
            h: 0.16,
            inferred: false,
        };
        let mut rows = vec![
            vec![g(0.15, 0.2, 0.1), g(0.55, 0.2, 0.1)],
            vec![g(0.1, 0.7, 0.35)],
        ];
        recover(&mut rows, &rgba, 100, 100, &mut vec![]);
        assert_eq!(rows[0].len(), 2);
        assert_eq!(rows[1].len(), 2);
        assert_eq!(rows[1][1].text, "G");
        assert!(rows[1][1].inferred);
        assert!(rows[1][1].x > 0.5);
    }
}
