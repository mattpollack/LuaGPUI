//! The shaped text of a `gpui.ui.input`: which character is where.
//!
//! gpui shapes and wraps the lines ([`WrappedLine`]). A [`Row`] is one line on
//! the screen. An offset where a line wraps belongs to the row it starts, so
//! that every offset has one place.

use std::ops::Range;

use gpui::{Pixels, Point, SharedString, WrappedLine, point, px};

struct Row {
    /// Index into [`TextLayout::lines`].
    line: usize,
    /// Where that line starts in the text.
    line_start: usize,
    /// The row's text, without the line break.
    range: Range<usize>,
    /// How far into the unwrapped line the row starts.
    x: Pixels,
    /// The line goes on in the next row.
    wraps: bool,
}

/// Positions are relative to the top left corner of the text.
pub(crate) struct TextLayout {
    /// The input's text, even if the lines are those of the placeholder.
    pub text: SharedString,
    pub line_height: Pixels,
    lines: Vec<WrappedLine>,
    rows: Vec<Row>,
}

impl TextLayout {
    /// `lines` is `text` shaped, or the placeholder if `text` is empty.
    pub fn new(
        text: SharedString,
        lines: impl IntoIterator<Item = WrappedLine>,
        line_height: Pixels,
    ) -> Self {
        let lines: Vec<_> = lines.into_iter().collect();
        let mut rows = Vec::new();
        let mut line_start = 0;
        for (ix, line) in lines.iter().enumerate() {
            if text.is_empty() {
                break;
            }
            let layout = &line.unwrapped_layout;
            let mut start = 0;
            let ends = line.wrap_boundaries().iter().map(|b| {
                let glyph = &layout.runs[b.run_ix].glyphs[b.glyph_ix];
                (glyph.index, true)
            });
            for (end, wraps) in ends.chain([(line.len(), false)]) {
                rows.push(Row {
                    line: ix,
                    line_start,
                    range: line_start + start..line_start + end,
                    x: layout.x_for_index(start),
                    wraps,
                });
                start = end;
            }
            line_start += line.len() + 1;
        }
        if rows.is_empty() {
            rows.push(Row {
                line: 0,
                line_start: 0,
                range: 0..0,
                x: px(0.),
                wraps: false,
            });
        }
        Self {
            text,
            line_height,
            lines,
            rows,
        }
    }

    pub fn rows(&self) -> usize {
        self.rows.len()
    }

    pub fn height(&self) -> Pixels {
        self.line_height * self.rows.len()
    }

    /// The width of the longest line, if nothing wraps.
    pub fn width(&self) -> Pixels {
        let widths = self.lines.iter().map(|line| line.width());
        widths.fold(px(0.), Pixels::max)
    }

    /// The row that `offset` is in.
    pub fn row_at(&self, offset: usize) -> usize {
        let after = self.rows.partition_point(|row| row.range.start <= offset);
        after.saturating_sub(1)
    }

    /// The text of a row, and whether its line goes on in the next one: its end
    /// is then the start of the next row.
    pub fn row(&self, row: usize) -> (Range<usize>, bool) {
        (self.rows[row].range.clone(), self.rows[row].wraps)
    }

    fn x_in_row(&self, row: &Row, offset: usize) -> Pixels {
        if self.text.is_empty() {
            return px(0.);
        }
        let layout = &self.lines[row.line].unwrapped_layout;
        layout.x_for_index(offset - row.line_start) - row.x
    }

    /// The top left corner of the character at `offset`.
    pub fn position(&self, offset: usize) -> Point<Pixels> {
        let ix = self.row_at(offset);
        let row = &self.rows[ix];
        let offset = offset.min(row.range.end);
        point(self.x_in_row(row, offset), self.line_height * ix)
    }

    /// The row at a height; the first or last one if that is outside.
    pub fn row_at_y(&self, y: Pixels) -> usize {
        let row = (y / self.line_height).max(0.) as usize;
        row.min(self.rows.len() - 1)
    }

    /// The offset in a row that is closest to `x`. For a row that wraps, this
    /// may be its end, which is in the next row.
    pub fn offset_in_row(&self, row: usize, x: Pixels) -> usize {
        let row = &self.rows[row];
        if self.text.is_empty() {
            return 0;
        }
        let layout = &self.lines[row.line].unwrapped_layout;
        let offset = row.line_start + layout.closest_index_for_x(x + row.x);
        offset.clamp(row.range.start, row.range.end)
    }

    /// The rows a range covers, and from where to where: the left and right
    /// edges. A line break in the range is `line_break` wide.
    pub fn spans(
        &self,
        range: Range<usize>,
        line_break: Pixels,
    ) -> impl Iterator<Item = (usize, Pixels, Pixels)> {
        let (first, last) = (self.row_at(range.start), self.row_at(range.end));
        (first..=last).map(move |ix| {
            let row = &self.rows[ix];
            let left = self.x_in_row(row, range.start.max(row.range.start));
            let mut right = self.x_in_row(row, range.end.min(row.range.end));
            if range.end > row.range.end && !row.wraps {
                right += line_break;
            }
            (ix, left, right)
        })
    }

    /// The lines to paint, with the first row of each and how many it has.
    pub fn lines(&self) -> impl Iterator<Item = (usize, usize, &WrappedLine)> {
        let mut next = 0;
        self.lines.iter().map(move |line| {
            let (first, rows) = (next, line.wrap_boundaries().len() + 1);
            next += rows;
            (first, rows, line)
        })
    }
}
