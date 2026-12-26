//! vocara: where the letters of a line stand that reads from the right
//! (Arabic, Hebrew), or that has words which do.
//!
//! iced takes the letters of a line to follow each other as its glyphs do,
//! each one starting at its left edge, and the line to start at the left of
//! its room: a caret stood on the wrong side of its letter, or at the left
//! of a room whose text is at the right, and so did the marked letters.
//!
//! It also says which row of a wrapped line a caret stands on, and which
//! place of a row is the nearest to a point.
#[cfg(not(feature = "std"))]
use alloc::vec::Vec;
use core::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::{Affinity, Cursor, LayoutGlyph, LayoutLine};

/// Whether the letters of a row of `glyphs` do not just follow each other
/// from the left end of its room: some are read from the right, or their
/// line is (`rtl`), whose rows stand at the right, one of Latin letters
/// alone too.
pub fn turns(rtl: bool, glyphs: &[LayoutGlyph]) -> bool {
    rtl || glyphs.iter().any(|glyph| glyph.level.is_rtl())
}

/// The bytes of their line that `glyphs` stand for. The first and the last
/// glyph do not tell them where words of both directions stand: those at
/// the ends are the first and the last to be seen, not to be read.
pub fn bytes(glyphs: &[LayoutGlyph]) -> Range<usize> {
    let start = glyphs.iter().map(|glyph| glyph.start).min();
    let end = glyphs.iter().map(|glyph| glyph.end).max();
    start.unwrap_or(0)..end.unwrap_or(0)
}

/// Where a caret at the byte `index` of the line `text` stands among
/// `glyphs`, a row of it: where the letter before it ends, or where the
/// row's first starts.
pub fn edge(text: &str, glyphs: &[LayoutGlyph], index: usize) -> f32 {
    letters(text, glyphs)
        .take_while(|(at, _)| *at < index)
        .last()
        .map(|(_, (_, end))| end)
        .or_else(|| letters(text, glyphs).next().map(|(_, (start, _))| start))
        .unwrap_or(0.0)
}

/// Which of `rows`, those of its line, the caret at `cursor` stands on:
/// where one ends at the very letter that the next starts with, the one the
/// cursor's affinity names; between two (the line wraps at a space, which
/// neither shows), the one that ends there.
pub fn row(rows: &[LayoutLine], cursor: Cursor) -> usize {
    let at = cursor.index;
    rows.windows(2)
        .take_while(|two| {
            let end = bytes(&two[0].glyphs).end;
            let start = bytes(&two[1].glyphs).start;
            start < at || start == at && (cursor.affinity.after() || end < at)
        })
        .count()
}

/// The place in `glyphs`, a row of the line `text`, whose caret stands
/// nearest to `x` ([`edge`]), as a byte of the line and the side of the row
/// it is on ([`row`]); past the row, its start or its end, whichever a line
/// that reads from the right (`rtl`) or from the left has on that side.
pub fn nearest(text: &str, glyphs: &[LayoutGlyph], rtl: bool, x: f32) -> (usize, Affinity) {
    let Range { start, end } = bytes(glyphs);
    let left = glyphs
        .iter()
        .map(|glyph| glyph.x)
        .fold(f32::INFINITY, f32::min);
    let right = glyphs
        .iter()
        .map(|glyph| glyph.x + glyph.w)
        .fold(f32::NEG_INFINITY, f32::max);

    if x <= left || x >= right {
        return if (x <= left) == rtl && !glyphs.is_empty() {
            (end, Affinity::Before)
        } else {
            (start, Affinity::After)
        };
    }

    let mut place = (start, Affinity::After);
    let mut nearest = (edge(text, glyphs, start) - x).abs();
    for (at, (_, end)) in letters(text, glyphs) {
        let away = (end - x).abs();
        if away < nearest {
            let letter = text[at..].graphemes(true).next().map_or(0, str::len);
            nearest = away;
            place = (at + letter, Affinity::Before);
        }
    }
    place
}

/// The stretches, left and right edge, that the letters in the bytes
/// `range` of the line `text` take of `glyphs`, a row of it: one, or several
/// where words of both directions stand between the two.
pub fn selected(text: &str, glyphs: &[LayoutGlyph], range: Range<usize>) -> Vec<(f32, f32)> {
    let mut taken: Vec<(f32, f32)> = letters(text, glyphs)
        .filter(|(at, _)| range.contains(at))
        .map(|(_, (from, to))| (from.min(to), from.max(to)))
        .collect();

    taken.sort_by(|a, b| a.0.total_cmp(&b.0));
    taken.dedup_by(|next, last| {
        // Rounding, no letter is as thin.
        let touches = next.0 <= last.1 + 0.1;

        if touches {
            last.1 = last.1.max(next.1);
        }

        touches
    });

    taken
}

/// The letters (graphemes) of the line `text` that `glyphs`, a row of it,
/// show, in the text's order: the byte each starts at, and the edge it
/// starts at and the one it ends at, its left one in a word read from the
/// right. Letters drawn as one glyph share its width evenly.
fn letters<'a>(
    text: &'a str,
    glyphs: &'a [LayoutGlyph],
) -> impl Iterator<Item = (usize, (f32, f32))> + 'a {
    let shown = bytes(glyphs);

    text[shown.clone()]
        .grapheme_indices(true)
        .filter_map(move |(at, _)| {
            let at = shown.start + at;
            let mut drawn = glyphs
                .iter()
                .filter(|glyph| (glyph.start..glyph.end).contains(&at));
            let first = drawn.next()?;
            let (left, right) = drawn.fold((first.x, first.x + first.w), |(left, right), glyph| {
                (left.min(glyph.x), right.max(glyph.x + glyph.w))
            });

            let shared = &text[first.start..first.end];
            let each = (right - left) / shared.graphemes(true).count().max(1) as f32;
            let before = shared[..at - first.start].graphemes(true).count() as f32 * each;

            Some((
                at,
                if first.level.is_rtl() {
                    (right - before, right - before - each)
                } else {
                    (left + before, left + before + each)
                },
            ))
        })
}
