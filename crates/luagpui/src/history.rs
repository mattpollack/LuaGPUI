//! Undo and redo for `gpui.ui.input`: a list of the user's edits.

use std::ops::Range;
use std::time::{Duration, Instant};

/// A pause this long while typing starts a new undo step.
const PAUSE: Duration = Duration::from_secs(1);
/// Undo steps kept per input.
const LIMIT: usize = 1000;

/// What kind of edit it is. A run of the same kind is one undo step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Type,
    Delete,
    /// Always a step of its own: paste, cut, a line break.
    Other,
}

/// A selection, and whether the cursor is at its start.
pub(crate) type Selection = (Range<usize>, bool);

/// `inserted` took the place of `removed`, at byte offset `at`.
#[derive(Debug, Clone)]
pub(crate) struct Change {
    pub at: usize,
    pub removed: String,
    pub inserted: String,
    /// The selection before the edit.
    pub before: Selection,
    pub kind: Kind,
    pub time: Instant,
}

impl Change {
    /// Extends this change by the one that came right after it, or gives it
    /// back if they are not in the same place.
    fn merge(&mut self, next: Change) -> Result<(), Change> {
        let end = self.at + self.inserted.len();
        let next_end = next.at + next.removed.len();
        if next.at >= self.at && next_end <= end {
            // Typing on, or an input method replacing what it composed.
            let range = next.at - self.at..next_end - self.at;
            self.inserted.replace_range(range, &next.inserted);
        } else if self.inserted.is_empty() && next.inserted.is_empty() && next_end == self.at {
            self.removed.insert_str(0, &next.removed); // backspace
            self.at = next.at;
        } else if self.inserted.is_empty() && next.inserted.is_empty() && next.at == self.at {
            self.removed.push_str(&next.removed); // delete
        } else {
            return Err(next);
        }
        self.time = next.time;
        Ok(())
    }
}

/// The changes only fit the text they were made in: [`History::clear`] them
/// when it is replaced.
#[derive(Default)]
pub(crate) struct History {
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// The latest step may still grow.
    open: bool,
}

impl History {
    /// `composing`: an input method replaces the text it is composing, which
    /// never starts a new step.
    pub fn record(&mut self, change: Change, composing: bool) {
        self.redo.clear();
        let (open, kind) = (self.open, change.kind);
        self.open = kind != Kind::Other;
        let change = match self.undo.last_mut() {
            Some(last)
                if open
                    && (composing
                        || (last.kind == kind
                            && kind != Kind::Other
                            && change.time.duration_since(last.time) < PAUSE)) =>
            {
                match last.merge(change) {
                    Ok(()) => {
                        if last.removed == last.inserted {
                            self.undo.pop(); // a cancelled composition
                            self.open = false;
                        }
                        return;
                    }
                    Err(change) => change,
                }
            }
            _ => change,
        };
        if self.undo.len() == LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(change);
    }

    /// Ends the current run: the next edit is a new step.
    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The change to revert (or with `redo`, to make again).
    pub fn step(&mut self, redo: bool) -> Option<Change> {
        self.open = false;
        let (from, to) = match redo {
            true => (&mut self.redo, &mut self.undo),
            false => (&mut self.undo, &mut self.redo),
        };
        let change = from.pop()?;
        to.push(change.clone());
        Some(change)
    }
}
