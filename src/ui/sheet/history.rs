//! Chord snapshots paired with Rune's native text history.

use crate::domain::{Chord, Line};

const LIMIT: usize = 48;

struct Snapshot {
    text: String,
    chords: Vec<Vec<Chord>>,
}

impl Snapshot {
    fn capture(text: String, lines: &[Line]) -> Self {
        Self {
            text,
            chords: lines.iter().map(|line| line.chords.clone()).collect(),
        }
    }
}

#[derive(Default)]
pub(crate) struct ChordHistory {
    entries: Vec<Snapshot>,
    index: usize,
    field: (usize, usize),
}

pub(super) enum HistoryChange {
    Edit,
    Restored,
    OutsideHistory,
}

impl ChordHistory {
    pub(super) fn reset(&mut self, text: String, lines: &[Line], field: (usize, usize)) {
        self.entries = vec![Snapshot::capture(text, lines)];
        self.index = 0;
        self.field = field;
    }

    /// Recognize native history navigation before applying any current edit policy.
    /// The direction matters: freshly typing text seen earlier must not restore
    /// that text's old chords. A new edit can also clear an entire redo tail.
    pub(super) fn restore(
        &mut self,
        text: &str,
        lines: &mut [Line],
        field: (usize, usize),
        fresh: bool,
    ) -> HistoryChange {
        let (undo, redo) = self.field;
        self.field = field;
        if fresh {
            return HistoryChange::Edit;
        }
        let matches = |i: &usize| {
            let entry = &self.entries[*i];
            entry.text == text && entry.chords.len() == lines.len()
        };
        let target = if field.1 > redo {
            (0..self.index).rev().find(matches)
        } else if field.1 + 1 == redo && field.0 == undo + 1 {
            ((self.index + 1)..self.entries.len()).find(matches)
        } else {
            None
        };
        let Some(index) = target else {
            return if field.1 > redo {
                HistoryChange::OutsideHistory
            } else {
                HistoryChange::Edit
            };
        };
        for (line, chords) in lines.iter_mut().zip(&self.entries[index].chords) {
            line.chords.clone_from(chords);
        }
        self.index = index;
        HistoryChange::Restored
    }

    pub(super) fn record(&mut self, text: String, lines: &[Line]) {
        self.entries.truncate(self.index + 1);
        self.entries.push(Snapshot::capture(text, lines));
        if self.entries.len() > LIMIT {
            self.entries.remove(0);
        }
        self.index = self.entries.len() - 1;
    }

    /// Update a line after chords change without a separate native text step
    /// (e.g. clipboard attachments or a chord edit before the next keystroke).
    pub(super) fn update_line(&mut self, text: &str, index: usize, chords: &[Chord]) {
        if let Some(entry) = self.entries.get_mut(self.index)
            && entry.text == text
            && let Some(snapshot) = entry.chords.get_mut(index)
        {
            snapshot.clear();
            snapshot.extend_from_slice(chords);
        }
    }
}
