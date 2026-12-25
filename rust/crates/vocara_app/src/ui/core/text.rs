//! iced's `text` widget module, re-exported beside [`text`](super::text) so
//! `use crate::ui::core::text;` brings both, as `use iced::widget::text;`
//! does; and the line every text is laid out on, SkParagraph's.
//!
//! **SkParagraph's lines.** Flutter (3.38.4, drawing with Skia at
//! `ea7cdbc6b986bbefcbac92fa429782e59518510f`) laid every paragraph out
//! with SkParagraph, which puts each line, and the glyphs in it, on whole
//! pixels:
//!
//! - **a run's ascent and descent** (`Run::calculateMetrics`, `Run.cpp`):
//!   its font's at its size, its line gap (CoreText's leading) split half
//!   above and half below. With a `height` (the run's style's
//!   `heightOverride`, `OneLineShaper.cpp`; a multiplier within
//!   `SK_ScalarNearlyZero` of zero counts as none), both are scaled by
//!   `height × fontSize / (ascent + descent)`, so they add up to the
//!   height and keep their proportion: Flutter's default
//!   `TextLeadingDistribution.proportional`, which every text of the app
//!   had (nothing set `even`, and an `Icon`'s `even` puts Lucide's glyphs,
//!   which have no descent, where `proportional` would);
//! - **a line's** (`InternalLineMetrics::add`, `Run.h`): the largest
//!   ascent and the largest descent of its runs;
//! - **its height** (`InternalLineMetrics::height`): their sum, rounded to
//!   the nearest whole pixel (`::round`, half away from zero, in double);
//! - **its baseline** (`TextLine::buildTextBlob`'s `correctedBaseline`,
//!   `TextLine.cpp`): the glyphs are drawn its ascent below its top,
//!   rounded to a whole pixel (`floor(ascent + 0.5)`);
//! - **its top** (`TextWrapper::breakTextIntoLines`): the sum of the
//!   rounded heights above it, so the paragraph is as tall as its lines
//!   (`ParagraphImpl::fHeight`), each on a whole pixel;
//! - **an empty paragraph** (`ParagraphImpl::computeEmptyMetrics`): its
//!   style's font's ascent, descent and line gap, with a height scaled by
//!   the height over their *rounded* sum, then rounded as a line's, its
//!   baseline half the line gap and the ascent below its top;
//! - **a `TextPainter`** (and a `RenderParagraph`) paints the paragraph at
//!   the offset it is given: its first line's top there.
//!
//! The app set no `TextHeightBehavior` and no strut, which would change the
//! first and last lines' ascent and descent, or every line's.
//!
//! The vendored cosmic-text (`rust/vendor/cosmic-text`,
//! `LayoutLine::line_box`) lays every buffer out so, so every text the app
//! draws sits on these lines: iced's `text` (whose height is its lines'),
//! [`studio_text`](super::widgets::studio_text), canvas text and the text
//! fields. A style with no `height` (a `TextPainter`'s, which inherits no
//! theme) is [`NATURAL`]: a line height of zero, as SkParagraph takes a
//! multiplier of zero. A run's ascent, descent and line gap are its font's
//! units scaled to its size in `double` and made `float`s, as CoreText
//! gave them to Skia: their last bit decides which way a line whose ascent
//! and descent add up to exactly half a pixel rounds (12.5 px at 1.4 makes
//! 18 so, 17 from a ratio scaled in `float`). The line gap is `hhea`'s with
//! its `MVAR` delta, as CoreText's leading is, whatever a face's `OS/2`
//! table asks for (Lucide asks for its typographic line gap, 90 units, but
//! CoreText's is `hhea`'s, 0); Inter's and Lucide's are zero, and the
//! system UI font's, which the `TextPainter` labels are set in
//! ([`system_font`](super::system_font)), its own. Skia then places each
//! glyph's baseline on the nearest device pixel
//! (`SkGlyphPositionRoundingSpec`, `SubRunContainer.cpp`: half a pixel
//! added, then floored), which the vendored cosmic-text's
//! `LayoutGlyph::physical` does too, for both renderers.
//!
//! What is not identical: the metrics are the ones cosmic-text shapes
//! with, the same as CoreText's for the bundled faces (`hhea`'s), but not
//! checked against CoreText's here, off a Mac (the system UI font's are, on
//! a Mac: `system_font`'s macOS tests).

use iced::advanced::graphics::text::cosmic_text::{self, Buffer, LineBox, Metrics};
use iced::advanced::graphics::text::{font_system, to_attributes, Version};
use iced::{Font, Pixels};
use std::borrow::Cow;
use std::cell::RefCell;

pub use iced::widget::text::*;

/// A text style without a `height`: its lines are its font's own ascent,
/// descent and line gap tall (SkParagraph's height multiplier of zero), as
/// a `TextPainter`'s text was, which inherits no theme. A line height of
/// zero.
pub const NATURAL: LineHeight = LineHeight::Absolute(Pixels(0.0));

/// The line one line of text in `font` at `size` px and `line_height` lays
/// out on: SkParagraph's (see the module docs), its height and baseline
/// whole pixels, measured by the font's own metrics (whatever glyphs it
/// has). It is the line `TextPainter.preferredLineHeight` measured (a
/// space's), which `RenderEditable` sized a field's lines by. Takes the
/// font system's lock: never call it with that lock held.
pub fn line_box(font: Font, size: f32, line_height: LineHeight) -> LineBox {
    type Measured = (Font, u32, u32, Version, LineBox);
    thread_local! {
        static LINES: RefCell<Vec<Measured>> = const { RefCell::new(Vec::new()) };
    }
    let height = line_height.to_absolute(Pixels(size)).0;
    let measured = |lines: &[Measured], version: Version| {
        lines.iter().find_map(|(f, s, h, v, line)| {
            (*f == font && *s == size.to_bits() && *h == height.to_bits() && *v == version)
                .then_some(*line)
        })
    };
    let version = font_system().read().expect("Read font system").version();
    if let Some(line) = LINES.with(|lines| measured(&lines.borrow(), version)) {
        return line;
    }
    let mut fonts = font_system().write().expect("Write font system");
    let version = fonts.version();
    LINES.with(|lines| {
        if let Some(line) = measured(&lines.borrow(), version) {
            return line;
        }
        let fonts = fonts.raw();
        let mut buffer = Buffer::new(fonts, Metrics::new(size, height));
        // No text: its one line is measured by the font itself
        // (`BufferLine::layout`), as a line of text in it, not as an empty
        // paragraph.
        let shaping = cosmic_text::Shaping::Advanced;
        buffer.set_text(fonts, "", &to_attributes(font), shaping, None);
        let line = buffer
            .lines
            .first()
            .and_then(|line| line.layout_opt())
            .and_then(|layout| layout.first())
            .map(|layout| layout.line_box(height, false))
            .unwrap_or_default();
        let mut lines = lines.borrow_mut();
        lines.retain(|(_, _, _, v, _)| *v == version);
        lines.push((font, size.to_bits(), height.to_bits(), version, line));
        line
    })
}

/// Starts a stretch of text whose letters are put in order on their own,
/// by its first letter's direction (U+2068, the first strong isolate).
const FIRST_STRONG_ISOLATE: char = '\u{2068}';

/// Ends the last such stretch begun (U+2069, the pop directional isolate).
const POP_ISOLATE: char = '\u{2069}';

/// Whether `c` is of a script read from the right (Hebrew, Arabic, Syriac,
/// Thaana and the others of their Unicode blocks).
fn is_from_the_right(c: char) -> bool {
    matches!(
        c,
        '\u{590}'..='\u{8FF}'
            | '\u{FB1D}'..='\u{FDFF}'
            | '\u{FE70}'..='\u{FEFC}'
            | '\u{10800}'..='\u{10FFF}'
            | '\u{1E800}'..='\u{1EFFF}'
    )
}

/// `name` for a line it is put in with other words ("Lead · 0:39"), so that
/// it reads there as it does alone. The line's numbers and dots took the
/// direction of a Hebrew or an Arabic name beside them, and a line that
/// starts with one read from the right as a whole. The characters that see
/// to it show nothing; they are for a text to draw, never for one to keep.
pub fn isolated(name: &str) -> Cow<'_, str> {
    if name.contains(is_from_the_right) {
        Cow::Owned(format!("{FIRST_STRONG_ISOLATE}{name}{POP_ISOLATE}"))
    } else {
        Cow::Borrowed(name)
    }
}

/// `text`, a sentence of the app's, with each name it quotes [`isolated`]
/// between its quotation marks: "Delete “שיר 12 (גרסה 3) final”?" showed
/// that name's words in another order than its card. One with letters read
/// from the right outside of any quotation marks too is a user's own (a
/// lyric line, a note), and stays as the field it was typed in shows it.
pub fn with_names_isolated(text: Cow<'_, str>) -> Cow<'_, str> {
    let mut names = Vec::new();
    let mut from = 0;
    // A name with quotation marks of its own is one name.
    let mut depth = 0_usize;
    for (at, c) in text.char_indices() {
        match c {
            '\u{201c}' => {
                if depth == 0 {
                    from = at + c.len_utf8();
                }
                depth += 1;
            }
            '\u{201d}' if depth > 0 => {
                depth -= 1;
                if depth == 0 && text[from..at].contains(is_from_the_right) {
                    names.push(from..at);
                }
            }
            _ if depth == 0 && is_from_the_right(c) => return text,
            _ => {}
        }
    }
    if names.is_empty() {
        return text;
    }
    let mut said = String::with_capacity(text.len() + 6 * names.len());
    let mut done = 0;
    for name in names {
        said.push_str(&text[done..name.start]);
        said.push_str(&isolated(&text[name.clone()]));
        done = name.end;
    }
    said.push_str(&text[done..]);
    Cow::Owned(said)
}

/// `text` without the characters [`isolated`] put in it.
pub fn without_isolates(text: &str) -> String {
    text.replace([FIRST_STRONG_ISOLATE, POP_ISOLATE], "")
}

/// Where `name` is without the characters that [`isolated`] put around it.
pub fn inside_isolates(name: &str) -> std::ops::Range<usize> {
    if name.starts_with(FIRST_STRONG_ISOLATE) && name.ends_with(POP_ISOLATE) {
        FIRST_STRONG_ISOLATE.len_utf8()..name.len() - POP_ISOLATE.len_utf8()
    } else {
        0..name.len()
    }
}

#[cfg(test)]
mod tests;
