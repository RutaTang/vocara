//! vocara: where the letters of a line stand that reads from the right
//! (Arabic, Hebrew), or that has words which do.
//!
//! iced takes the letters of a line to follow each other as its glyphs do,
//! each one starting at its left edge, and the line to start at the left of
//! its room: a caret stood on the wrong side of its letter, or at the left
//! of a room whose text is at the right, and so did the marked letters.
//!
//! It also says which row of a wrapped line a caret stands on, which place
//! of a row is the nearest to a point, and what a drag marks in a row with
//! words that read the other way than it ([`dragged`]).
#[cfg(not(feature = "std"))]
use alloc::{vec, vec::Vec};
use core::ops::Range;

use unicode_bidi::Level;
use unicode_segmentation::UnicodeSegmentation;

use crate::{Affinity, Cursor, Drawn, LayoutGlyph, LayoutLine};

/// Whether the letters of a row of `glyphs` do not just follow each other
/// from the left end of its room: some are read from the right, or their
/// line is (`rtl`), whose rows stand at the right, one of Latin letters
/// alone too.
pub fn turns(rtl: bool, glyphs: &[LayoutGlyph]) -> bool {
    rtl || glyphs.iter().any(|glyph| glyph.level.is_rtl())
}

/// Whether a row of `glyphs` has words that read the other way than its line
/// (`rtl`), or is one: only there has a place of the text more than one in
/// what is seen ([`Drawn`]).
pub fn mixed(rtl: bool, glyphs: &[LayoutGlyph]) -> bool {
    glyphs
        .iter()
        .any(|glyph| glyph.level.number() != u8::from(rtl))
}

/// What the caret that an edit leaves in the line `text` is drawn at:
/// `drawn` in one with letters of both directions. In any other its places
/// are one, and it keeps the name that its moves leave: one that only named
/// it otherwise would be taken for a move.
pub fn drawn_in(text: &str, drawn: Drawn) -> Drawn {
    use unicode_bidi::BidiClass::{AL, AN, EN, FSI, L, LRE, LRI, LRO, R, RLE, RLI, RLO};
    let has = |classes: &[unicode_bidi::BidiClass]| {
        text.chars()
            .any(|letter| classes.contains(&unicode_bidi::bidi_class(letter)))
    };
    // An Arabic number reads from the left by itself.
    let both_ways = has(&[AN, FSI, LRE, LRI, LRO, RLE, RLI, RLO]) || has(&[R, AL]) && has(&[L, EN]);
    if both_ways {
        drawn
    } else {
        Drawn::AsItsLine
    }
}

/// The bytes of their line that `glyphs` stand for. The first and the last
/// glyph do not tell them where words of both directions stand: those at
/// the ends are the first and the last to be seen, not to be read.
pub fn bytes(glyphs: &[LayoutGlyph]) -> Range<usize> {
    let start = glyphs.iter().map(|glyph| glyph.start).min();
    let end = glyphs.iter().map(|glyph| glyph.end).max();
    start.unwrap_or(0)..end.unwrap_or(0)
}

/// The left and the right end of `glyphs`, a row.
fn ends(glyphs: &[LayoutGlyph]) -> (f32, f32) {
    let left = glyphs.iter().map(|glyph| glyph.x);
    let right = glyphs.iter().map(|glyph| glyph.x + glyph.w);
    (
        left.fold(f32::INFINITY, f32::min),
        right.fold(f32::NEG_INFINITY, f32::max),
    )
}

/// Where a caret at the byte `index` of the line `text` stands among
/// `glyphs`, a row of it: where the letter before it ends, or where the
/// row's first starts.
pub fn edge(text: &str, glyphs: &[LayoutGlyph], index: usize) -> f32 {
    letters(text, glyphs)
        .take_while(|letter| letter.start < index)
        .last()
        .map(|letter| letter.to)
        .or_else(|| letters(text, glyphs).next().map(|letter| letter.from))
        .unwrap_or(0.0)
}

/// Where the caret at `cursor` is drawn among `glyphs`, the row of the line
/// `text` it is on ([`row`]): at the one of its places it names
/// ([`Drawn`]), where the row still has it there. After a space that has no
/// room in the row, which does not show it, the caret is at the row's end.
pub fn caret(text: &str, glyphs: &[LayoutGlyph], rtl: bool, cursor: Cursor) -> f32 {
    if !mixed(rtl, glyphs) {
        return edge(text, glyphs, cursor.index);
    }
    let named = match drawn(text, glyphs, rtl, cursor) {
        Drawn::LetterAfter => letters(text, glyphs)
            .find(|letter| letter.start == cursor.index)
            .map(|letter| letter.from),
        Drawn::RowEnd => {
            let (left, right) = ends(glyphs);
            row_end(glyphs, rtl, cursor).map(|at_the_right| if at_the_right { right } else { left })
        }
        Drawn::LetterBefore | Drawn::AsItsLine => None,
    };
    named.unwrap_or_else(|| edge(text, glyphs, cursor.index))
}

/// Which of its places the caret at `cursor` is drawn at among `glyphs`, the
/// row of the line `text` it is on: beside one of its two letters, or at the
/// row's start or end, never [`Drawn::AsItsLine`]. A letter deleted in front
/// of the caret leaves it there.
pub fn drawn(text: &str, glyphs: &[LayoutGlyph], rtl: bool, cursor: Cursor) -> Drawn {
    named(|| letters(text, glyphs), &bytes(glyphs), rtl, cursor)
}

/// The place that the caret at `cursor` is drawn at ([`Drawn`]) in a row of
/// `letters`, which shows the bytes `shown` of a line that reads from the
/// right (`rtl`) or from the left: the one a click or an edit named, while
/// the row has it there; or else beside the letter that reads as the line
/// does, the one before it if both or neither do. A number among Hebrew words
/// of an English line reads as the line does, but a letter of the line itself
/// goes before one of such a number.
fn named<L: core::borrow::Borrow<Letter>, I: Iterator<Item = L>>(
    letters: impl Fn() -> I,
    shown: &Range<usize>,
    rtl: bool,
    cursor: Cursor,
) -> Drawn {
    let (at_the_start, at_the_end) = (cursor.index <= shown.start, cursor.index >= shown.end);
    match cursor.drawn {
        // The row shows no letter before it, or not the space that is.
        Drawn::LetterBefore if at_the_start || cursor.index > shown.end => Drawn::RowEnd,
        Drawn::LetterAfter if at_the_end => Drawn::RowEnd,
        Drawn::AsItsLine | Drawn::RowEnd if at_the_start || at_the_end => Drawn::RowEnd,
        Drawn::AsItsLine | Drawn::RowEnd => {
            // How far a letter is from reading as the line does.
            let apart = |letter: L| {
                let level = letter.borrow().level;
                let nested = level.number() != u8::from(rtl);
                (level.is_rtl() != rtl, nested)
            };
            let before = letters()
                .filter(|letter| letter.borrow().start < cursor.index)
                .max_by_key(|letter| letter.borrow().start);
            let after = letters().find(|letter| letter.borrow().start == cursor.index);
            match (before.map(apart), after.map(apart)) {
                (Some(before), Some(after)) if after < before => Drawn::LetterAfter,
                _ => Drawn::LetterBefore,
            }
        }
        named => named,
    }
}

/// How a click past the letters of the row `glyphs` has the caret drawn, at
/// its start or end: there, which the letter's side may not be ([`mixed`]).
pub fn row_end_drawn(rtl: bool, glyphs: &[LayoutGlyph]) -> Drawn {
    if mixed(rtl, glyphs) {
        Drawn::RowEnd
    } else {
        Drawn::AsItsLine
    }
}

/// Whether the end of the row `glyphs` that the caret at `cursor` is at,
/// the start or the end of its text, is its right one: `None` within it.
fn row_end(glyphs: &[LayoutGlyph], rtl: bool, cursor: Cursor) -> Option<bool> {
    let Range { start, end } = bytes(glyphs);
    match cursor.index {
        _ if glyphs.is_empty() => None,
        at if at <= start => Some(rtl),
        at if at >= end => Some(!rtl),
        _ => None,
    }
}

/// Which of the two letters it is between the caret at `cursor` goes with
/// where a word is broken there over two of `rows`, those of its line: the one
/// its affinity names; or the one before it, in a line with words of both
/// directions, if the caret is drawn beside that one.
pub fn affinity(rows: &[LayoutLine], cursor: Cursor) -> Affinity {
    let both_ways = || {
        let mut glyphs = rows.iter().flat_map(|row| &row.glyphs);
        let first = glyphs.next().map(|glyph| glyph.level.is_rtl());
        glyphs.any(|glyph| Some(glyph.level.is_rtl()) != first)
    };
    if cursor.drawn == Drawn::LetterBefore && both_ways() {
        Affinity::Before
    } else {
        cursor.affinity
    }
}

/// Which of `rows`, those of its line, the caret at `cursor` stands on:
/// where one ends at the very letter that the next starts with, the one with
/// the letter it goes with ([`affinity`]); between two (the line wraps at a
/// space, which neither shows), the one that ends there.
pub fn row(rows: &[LayoutLine], cursor: Cursor) -> usize {
    let at = cursor.index;
    let after = affinity(rows, cursor).after();
    rows.windows(2)
        .take_while(|two| {
            let end = bytes(&two[0].glyphs).end;
            let start = bytes(&two[1].glyphs).start;
            start < at || start == at && (after || end < at)
        })
        .count()
}

/// The place in `glyphs`, a row of the line `text`, whose caret stands
/// nearest to `x` ([`edge`]), as a byte of the line and the side of the row
/// it is on ([`row`]); past the row, its start or its end, whichever a line
/// that reads from the right (`rtl`) or from the left has on that side; and
/// how it is drawn there.
pub fn nearest(text: &str, glyphs: &[LayoutGlyph], rtl: bool, x: f32) -> (usize, Affinity, Drawn) {
    let Range { start, end } = bytes(glyphs);
    let (left, right) = ends(glyphs);

    if x <= left || x >= right {
        return if (x <= left) == rtl && !glyphs.is_empty() {
            (end, Affinity::Before, Drawn::AsItsLine)
        } else {
            (start, Affinity::After, Drawn::AsItsLine)
        };
    }

    let turned = mixed(rtl, glyphs);
    let after_it = if turned {
        Drawn::LetterBefore
    } else {
        Drawn::AsItsLine
    };
    let at_the_first = if turned {
        Drawn::LetterAfter
    } else {
        Drawn::AsItsLine
    };
    let mut place = (start, Affinity::After, at_the_first);
    let mut nearest = (edge(text, glyphs, start) - x).abs();
    for letter in letters(text, glyphs) {
        let after = (letter.end, Affinity::Before, after_it);
        // The letter before it ends elsewhere, next to a word that reads the
        // other way.
        let before = (letter.start, Affinity::After, Drawn::LetterAfter);
        let edges = [(letter.to, after), (letter.from, before)];
        for (edge, there) in &edges[..1 + usize::from(turned)] {
            let away = (edge - x).abs();
            if away < nearest {
                nearest = away;
                place = *there;
            }
        }
    }
    place
}

/// The stretches, left and right edge, that the letters in the bytes
/// `range` of the line `text` take of `glyphs`, a row of it: one, or several
/// where words of both directions stand between the two.
pub fn selected(text: &str, glyphs: &[LayoutGlyph], range: Range<usize>) -> Vec<(f32, f32)> {
    let mut taken: Vec<(f32, f32)> = letters(text, glyphs)
        .filter(|letter| range.contains(&letter.start))
        .map(|Letter { from, to, .. }| (from.min(to), from.max(to)))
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

/// What a drag marks that was pressed where the caret at `from` is drawn
/// and is where the one at `to` is, both on the row `glyphs` of the line
/// `text`: its two ends, the pressed one first.
///
/// Past the edge of a word that reads the other way than its row, as in the
/// gap between the two, the pointer is at two places of the text: at that
/// side of the word's nearest letter, and where the row goes on. An end
/// takes the first while the other end is in the word, so that a drag from
/// the middle of the word marks up to its edge; and the second otherwise,
/// so that one over the whole word marks all of it, as in Chrome. The app
/// took the row's start or end either way: from the middle of "baby" alone
/// in a row of a Hebrew paragraph to past its right end, "ba" was marked.
pub fn dragged(
    text: &str,
    glyphs: &[LayoutGlyph],
    rtl: bool,
    from: Cursor,
    to: Cursor,
) -> (Cursor, Cursor) {
    if !mixed(rtl, glyphs) {
        return (from, to);
    }
    let row = Seen::new(text, glyphs, rtl);
    let (began, ended) = (row.gap(from), row.gap(to));
    if began == ended {
        return (from, from);
    }
    let end = |gap: usize, other: usize| {
        let places = row.places(gap);
        let around = |place: &&Place| place.gaps.start < other && other < place.gaps.end;
        let place = places.iter().rev().find(around).unwrap_or(&places[0]);
        place.cursor(from.line)
    };
    (end(began, ended), end(ended, began))
}

/// Where a selection of the bytes `marked` of the line `text` goes on to
/// when it grows to where the caret at `to` is drawn, on the row `glyphs`
/// ([`dragged`]): to the nearest letter's side in a word it lies in.
pub fn grown(
    text: &str,
    glyphs: &[LayoutGlyph],
    rtl: bool,
    marked: Range<usize>,
    to: Cursor,
) -> Cursor {
    if !mixed(rtl, glyphs) {
        return to;
    }
    let row = Seen::new(text, glyphs, rtl);
    let places = row.places(row.gap(to));
    let around = |place: &&Place| {
        place.bytes.start <= marked.start
            && marked.end <= place.bytes.end
            // From that very place, up to the word's other end.
            && !(marked.is_empty() && marked.start == place.index)
    };
    let place = places[1..].iter().rev().find(around).unwrap_or(&places[0]);
    place.cursor(to.line)
}

/// The place of the text where the row `glyphs` of the line `text` goes on
/// at the caret at `cursor`, past any word that reads the other way: for an
/// end of a selection that goes on in another row.
pub fn outermost(text: &str, glyphs: &[LayoutGlyph], rtl: bool, cursor: Cursor) -> Cursor {
    if !mixed(rtl, glyphs) {
        return cursor;
    }
    let row = Seen::new(text, glyphs, rtl);
    row.places(row.gap(cursor))[0].cursor(cursor.line)
}

/// A row as it is seen. Its gaps, between two letters and at its ends, are
/// numbered from the left: gap `n` is left of its letter `n`.
struct Seen {
    /// Its letters from the left.
    letters: Vec<Letter>,
    /// The bytes of the line it shows.
    bytes: Range<usize>,
    /// Whether the line reads from the right.
    rtl: bool,
}

/// One of the places of the text that a gap of a row stands for, and
/// whether it is after the letter before it there or before the one after.
struct Place {
    index: usize,
    affinity: Affinity,
    /// The word it is an end of, all that is seen between its letters
    /// counted in: its gaps, and its bytes of the line.
    gaps: Range<usize>,
    bytes: Range<usize>,
}

impl Seen {
    fn new(text: &str, glyphs: &[LayoutGlyph], rtl: bool) -> Self {
        let mut letters: Vec<Letter> = letters(text, glyphs).collect();
        letters.sort_by(|a, b| (a.from + a.to).total_cmp(&(b.from + b.to)));
        Self {
            letters,
            bytes: bytes(glyphs),
            rtl,
        }
    }

    /// The gap that the caret at `cursor` is drawn in ([`caret`]).
    fn gap(&self, cursor: Cursor) -> usize {
        let start = |n: usize| n + usize::from(self.letters[n].level.is_rtl());
        let end = |n: usize| n + usize::from(!self.letters[n].level.is_rtl());
        let seen = self.letters.iter().enumerate();
        let named = match named(|| self.letters.iter(), &self.bytes, self.rtl, cursor) {
            Drawn::LetterAfter => seen
                .clone()
                .find(|(_, letter)| letter.start == cursor.index)
                .map(|(n, _)| start(n)),
            Drawn::RowEnd => Some(self.row_end(cursor.index > self.bytes.start)),
            _ => None,
        };
        named
            .or_else(|| {
                seen.clone()
                    .filter(|(_, letter)| letter.start < cursor.index)
                    .max_by_key(|(_, letter)| letter.start)
                    .map(|(n, _)| end(n))
            })
            .or_else(|| {
                seen.clone()
                    .min_by_key(|(_, letter)| letter.start)
                    .map(|(n, _)| start(n))
            })
            .unwrap_or(0)
    }

    /// The gap at the start or the end of the row.
    fn row_end(&self, end: bool) -> usize {
        if self.rtl == end {
            0
        } else {
            self.letters.len()
        }
    }

    /// The places the gap `gap` stands for: where the row goes on, and then,
    /// at the edge of a word that reads the other way, the word's end there,
    /// and that of each word in it (a number in a Hebrew one) which ends
    /// there too.
    fn places(&self, gap: usize) -> Vec<Place> {
        let Self {
            letters,
            bytes,
            rtl,
        } = self;
        let left = gap.checked_sub(1).and_then(|n| letters.get(n));
        let right = letters.get(gap);
        let level =
            |letter: Option<&Letter>| letter.map_or(u8::from(*rtl), |letter| letter.level.number());
        let (left_level, right_level) = (level(left), level(right));

        // By the letter of the word around, or the row's start or end.
        let (reads_from_here, index) = if left_level <= right_level {
            match left {
                Some(letter) if letter.level.is_rtl() => (true, letter.start),
                Some(letter) => (false, letter.end),
                None if *rtl => (false, bytes.end),
                None => (true, bytes.start),
            }
        } else {
            match right {
                Some(letter) if letter.level.is_rtl() => (false, letter.end),
                Some(letter) => (true, letter.start),
                None if *rtl => (true, bytes.start),
                None => (false, bytes.end),
            }
        };
        let mut places = vec![Place {
            index,
            affinity: Affinity::from_after(reads_from_here),
            gaps: 0..letters.len(),
            bytes: bytes.clone(),
        }];

        let to_the_right = left_level < right_level;
        let least = left_level.min(right_level);
        for deep in least + 1..=left_level.max(right_level) {
            let within = |letter: &&Letter| letter.level.number() >= deep;
            let gaps = if to_the_right {
                gap..gap + letters[gap..].iter().take_while(within).count()
            } else {
                gap - letters[..gap].iter().rev().take_while(within).count()..gap
            };
            let word = &letters[gaps.clone()];
            let start = word.iter().map(|letter| letter.start).min();
            let end = word.iter().map(|letter| letter.end).max();
            let bytes = start.unwrap_or(index)..end.unwrap_or(index);
            let reads_from_here = to_the_right == (deep % 2 == 0);
            places.push(Place {
                index: if reads_from_here {
                    bytes.start
                } else {
                    bytes.end
                },
                affinity: Affinity::from_after(reads_from_here),
                gaps,
                bytes,
            });
        }
        places
    }
}

impl Place {
    /// It as a cursor in the line `line`.
    fn cursor(&self, line: usize) -> Cursor {
        Cursor::new_with_affinity(line, self.index, self.affinity)
    }
}

/// A letter (grapheme) that a row shows.
struct Letter {
    /// The bytes of the line it stands for.
    start: usize,
    end: usize,
    /// The edge it starts at and the one it ends at, its left one in a word
    /// read from the right.
    from: f32,
    to: f32,
    level: Level,
}

/// The letters (graphemes) of the line `text` that `glyphs`, a row of it,
/// show, in the text's order. Letters drawn as one glyph share its width
/// evenly.
fn letters<'a>(text: &'a str, glyphs: &'a [LayoutGlyph]) -> impl Iterator<Item = Letter> + 'a {
    let shown = bytes(glyphs);

    text[shown.clone()]
        .grapheme_indices(true)
        .filter_map(move |(at, letter)| {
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

            let (from, to) = if first.level.is_rtl() {
                (right - before, right - before - each)
            } else {
                (left + before, left + before + each)
            };
            Some(Letter {
                start: at,
                end: at + letter.len(),
                from,
                to,
                level: first.level,
            })
        })
}
