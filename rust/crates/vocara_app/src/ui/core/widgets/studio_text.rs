//! Text as Flutter's `Text` set it where iced's `text` widget cannot: with
//! letter spacing (`TextStyle.letterSpacing`), tabular figures
//! (`FontFeature.tabularFigures()`) and the ellipsis overflow
//! (`overflow: TextOverflow.ellipsis`, with or without `maxLines`).
//!
//! iced lays its text out with cosmic-text but exposes none of them. This
//! widget builds the cosmic-text buffer itself, with what iced's paragraph
//! sets (metrics, the font's attributes, wrapping, alignment), plus
//! cosmic-text's own letter spacing and OpenType features, and draws it as a
//! raw buffer (`iced::advanced::graphics::text::Raw`). It always shapes
//! fully (`Shaping::Advanced`), as the whole app does (iced's
//! `advanced-shaping` feature): kerning, ligatures, font fallback and
//! non-Latin scripts, as Flutter shaped every text.
//!
//! - **Letter spacing**: Flutter's paragraph (SkParagraph) adds the spacing
//!   after every glyph, the last one included, so a spaced line is
//!   `spacing × glyphs` wider than a solid one (and a centred one sits half
//!   a spacing left of the solid line's centre). cosmic-text adds it to each
//!   glyph's advance: the same.
//! - **Tabular figures** ([`StudioText::tabular`]): the font's `tnum`
//!   feature, which the bundled Inter faces carry: every digit takes the
//!   same advance, so a number keeps its width as it changes.
//! - **Ellipsis** ([`StudioText::ellipsis`]): SkParagraph's. The text wraps
//!   into at most `max_lines` lines at the width it is given (one line never
//!   wraps). When text is left over, the last line keeps the longest run of
//!   its shaping clusters that fits with "…" after it (`TextLine::
//!   createEllipsis`), and the "…" is set without the spacing, as
//!   SkParagraph shapes it apart. With one line that is Flutter's `maxLines:
//!   1` / `softWrap: false` ellipsis: the whole text when it fits, else the
//!   longest prefix that fits followed by "…". A `Text` with an ellipsis and
//!   no `maxLines` is one line too (SkParagraph ends the paragraph at its
//!   first line then), so `ellipsis(1)` ports it.
//! - **Middle ellipsis** ([`StudioText::ellipsis_middle`]): one line,
//!   which, when too long, keeps its start and its end and puts the "…"
//!   between them, as Finder cuts a long file name ("Long Reverb … Ellipsis
//!   copy"): a name and its copy cut at the end read alike. It leaves out
//!   whole words where they fit so, their numbers last ([`middle_cut`]).
//! - **Quoted ellipsis** ([`StudioText::ellipsis_quoted`]): a question that
//!   names something ("Delete “Long … copy”?"), over a few lines, which cuts
//!   that name in its middle by the same rule: the words around the name
//!   are the question, and always show whole.
//! - **Quoted names** read as they do alone, whichever way the letters in
//!   them do ([`text::with_names_isolated`]).
//! - **Lines**: SkParagraph's, as every text's (the vendored cosmic-text
//!   lays the buffer out so: [`crate::ui::core::text`]): each a whole
//!   pixel tall, its baseline a whole pixel below its top, at the style's
//!   `height` ([`StudioText::line_height`]; 1 by default, the theme's).
//!
//! Its width is the laid-out text's, as iced's `text`: an ellipsized line
//! as wide as what it shows (at most the width it was given), a spaced one
//! with its trailing spacing. Widget operations see the full text (as a
//! Flutter finder reads `Text.data`), then, when it was cut, the text shown
//! and a [`Cut`] mark (what a tooltip that shows a name only where it is
//! cut asks: `MaterialTooltip::when_cut`).
//!
//! A canvas label with letter spacing or tabular figures is drawn with
//! [`fill_spaced_text`] / [`fill_tabular_text`].

use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

use iced::advanced::graphics::text::cosmic_text::{
    self, Attrs, Buffer, FeatureTag, FontFeatures, FontSystem, Metrics, Wrap,
};
use iced::advanced::graphics::text::{
    self as graphics_text, font_system, letters, Raw, Renderer as _, Version,
};
use iced::advanced::layout::{self, Layout};
use iced::advanced::text::{Alignment, LineHeight, Renderer as _, Wrapping};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{renderer, Widget};
use iced::alignment::Vertical;
use iced::widget::canvas::Text;
use iced::{mouse, Color, Element, Font, Length, Pixels, Point, Rectangle, Renderer, Size, Theme};

use crate::ui::core::text;

/// The ellipsis SkParagraph appends (`ParagraphStyle`'s default, U+2026).
pub const ELLIPSIS: &str = "\u{2026}";

/// How far past its width a laid-out line may reach before it overflows:
/// cosmic-text sums advances in `f32`.
const EPSILON: f32 = 0.01;

/// Every text is shaped fully: kerned, as Flutter set it.
const SHAPING: cosmic_text::Shaping = cosmic_text::Shaping::Advanced;

/// `FontFeature.tabularFigures()`.
const TABULAR_FIGURES: FeatureTag = FeatureTag::new(b"tnum");

/// A run of text, styled and laid out as Flutter's `Text` (see the module
/// docs). Build it with [`studio_text`].
pub struct StudioText<'a> {
    content: Cow<'a, str>,
    size: Option<Pixels>,
    line_height: LineHeight,
    font: Option<Font>,
    width: Length,
    height: Length,
    align_x: Alignment,
    align_y: Vertical,
    wrapping: Wrapping,
    color: Option<Color>,
    letter_spacing: f32,
    tabular: bool,
    max_lines: Option<usize>,
    /// Where it is cut when too long.
    cut: CutAt,
    /// Whether each paragraph stands at its own side ([`Self::prose`]).
    prose: bool,
}

/// Where a text too long for its lines is cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CutAt {
    /// At its end ([`StudioText::ellipsis`]).
    End,
    /// In its middle ([`StudioText::ellipsis_middle`]).
    Middle,
    /// In the middle of the name it quotes ([`StudioText::ellipsis_quoted`]).
    Quoted,
}

/// Text with the app's defaults: the renderer's font and size, Flutter's
/// line height under the app's Material theme (1.0, see
/// [`crate::ui::core::text`]), no letter spacing, proportional figures, and
/// no ellipsis (it wraps at words, breaking a word longer than its line
/// inside it, as SkParagraph did: iced's wraps at words only).
pub fn studio_text<'a>(content: impl Into<Cow<'a, str>>) -> StudioText<'a> {
    StudioText {
        content: content.into(),
        size: None,
        line_height: LineHeight::Relative(1.0),
        font: None,
        width: Length::Shrink,
        height: Length::Shrink,
        align_x: Alignment::Default,
        align_y: Vertical::Top,
        wrapping: Wrapping::WordOrGlyph,
        color: None,
        letter_spacing: 0.0,
        tabular: false,
        max_lines: None,
        cut: CutAt::End,
        prose: false,
    }
}

impl<'a> StudioText<'a> {
    /// The font size, in logical pixels.
    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.size = Some(size.into());
        self
    }

    /// The line height (`TextStyle.height` is `LineHeight::Relative`).
    pub fn line_height(mut self, line_height: impl Into<LineHeight>) -> Self {
        self.line_height = line_height.into();
        self
    }

    pub fn font(mut self, font: impl Into<Font>) -> Self {
        self.font = Some(font.into());
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// Centres the text both ways in its bounds.
    pub fn center(self) -> Self {
        self.align_x(Alignment::Center).align_y(Vertical::Center)
    }

    pub fn align_x(mut self, alignment: impl Into<Alignment>) -> Self {
        self.align_x = alignment.into();
        self
    }

    pub fn align_y(mut self, alignment: impl Into<Vertical>) -> Self {
        self.align_y = alignment.into();
        self
    }

    /// How the text wraps when it has no ellipsis (an ellipsized text wraps
    /// at words, breaking a word too long for a line, as Flutter did).
    pub fn wrapping(mut self, wrapping: Wrapping) -> Self {
        self.wrapping = wrapping;
        self
    }

    /// The text's color; the renderer's text color when unset.
    pub fn color(mut self, color: impl Into<Color>) -> Self {
        self.color = Some(color.into());
        self
    }

    /// What a user writes in lines (a lyric, a note), across all the width
    /// it is given: each paragraph stands at the side of it that it is read
    /// from, as in the field it was written in. By its longest line alone,
    /// a Hebrew one that filled the width stood at the right, its second
    /// line too, and a short one beside it at the left, where names stand.
    pub fn prose(mut self) -> Self {
        self.width = Length::Fill;
        self.prose = true;
        self
    }

    /// `TextStyle.letterSpacing`: logical pixels after every glyph.
    pub fn letter_spacing(mut self, spacing: f32) -> Self {
        self.letter_spacing = spacing;
        self
    }

    /// `fontFeatures: [FontFeature.tabularFigures()]`: the font's `tnum`.
    pub fn tabular(mut self) -> Self {
        self.tabular = true;
        self
    }

    /// `overflow: TextOverflow.ellipsis` with `maxLines: max_lines` (`1`
    /// for one line, and for an ellipsis with no `maxLines`).
    pub fn ellipsis(mut self, max_lines: usize) -> Self {
        self.max_lines = Some(max_lines.max(1));
        self.cut = CutAt::End;
        self
    }

    /// One line, which, when too long, keeps its start and its end with
    /// "…" between them (see the module docs): for a name, whose end tells
    /// it from another ("Bus copy").
    pub fn ellipsis_middle(mut self) -> Self {
        self.max_lines = Some(1);
        self.cut = CutAt::Middle;
        self
    }

    /// At most `max_lines` lines, which, when too long, cut the name the
    /// text quotes ([`quoted`]) in its middle (see the module docs): for a
    /// dialog's question, whose end ("”?") a cut at the end took. A text
    /// that quotes nothing is cut at its end.
    pub fn ellipsis_quoted(mut self, max_lines: usize) -> Self {
        self.max_lines = Some(max_lines.max(1));
        self.cut = CutAt::Quoted;
        self
    }
}

// ---------------------------------------------------------------- layout

/// What a text is laid out from, besides the room it has.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Spec<'s> {
    pub content: &'s str,
    pub size: f32,
    pub line_height: f32,
    pub font: Font,
    pub align_x: Alignment,
    pub wrapping: Wrapping,
    pub letter_spacing: f32,
    pub tabular: bool,
    pub max_lines: Option<usize>,
}

/// A laid-out text: the buffer to draw, its size, and the text it shows
/// when the ellipsis cut it.
#[derive(Debug)]
pub(crate) struct Laid {
    pub buffer: Buffer,
    pub min_bounds: Size,
    pub shown: Option<String>,
}

/// The font attributes of `font` at `size`, with `spacing` px after every
/// glyph (cosmic-text takes it in ems) and, when `tabular`, the `tnum`
/// feature.
fn attributes(font: Font, size: f32, spacing: f32, tabular: bool) -> Attrs<'static> {
    let mut attrs = graphics_text::to_attributes(font);
    if spacing != 0.0 && size > 0.0 {
        attrs = attrs.letter_spacing(spacing / size);
    }
    if tabular {
        let mut features = FontFeatures::new();
        let _ = features.enable(TABULAR_FIGURES);
        attrs = attrs.font_features(features);
    }
    attrs
}

/// A buffer of `spans` with the spec's metrics, in `bounds` (as iced's
/// paragraph, a line starting below the height is not laid out).
fn buffer(
    font_system: &mut FontSystem,
    spec: &Spec<'_>,
    bounds: Size,
    wrap: Wrap,
    spans: &[(&str, Attrs<'static>)],
) -> Buffer {
    let mut buffer = Buffer::new(font_system, Metrics::new(spec.size, spec.line_height));
    buffer.set_size(font_system, Some(bounds.width), Some(bounds.height));
    buffer.set_wrap(font_system, wrap);
    let default_attrs = attributes(spec.font, spec.size, spec.letter_spacing, spec.tabular);
    buffer.set_rich_text(
        font_system,
        spans.iter().map(|(text, attrs)| (*text, attrs.clone())),
        &default_attrs,
        SHAPING,
        None,
    );
    buffer
}

/// One laid-out line: the paragraph (hard line) it is in, its byte range
/// in that paragraph, and its width.
#[derive(Debug, Clone, Copy)]
struct Line {
    paragraph: usize,
    start: usize,
    end: usize,
    width: f32,
    /// Whether its paragraph reads from the right.
    from_the_right: bool,
}

fn lines(buffer: &Buffer) -> Vec<Line> {
    buffer
        .layout_runs()
        .map(|run| {
            let start = run.glyphs.iter().map(|g| g.start).min().unwrap_or(0);
            let end = run.glyphs.iter().map(|g| g.end).max().unwrap_or(start);
            Line {
                paragraph: run.line_i,
                start,
                end,
                width: run.line_w,
                from_the_right: run.rtl,
            }
        })
        .collect()
}

/// Shaping clusters: each one's byte range, the x of its leftmost glyph
/// and its advance.
pub(crate) type Clusters = Vec<(Range<usize>, f32, f32)>;

/// The shaping clusters of a one-paragraph buffer's glyphs, in logical
/// order: each one's byte range, the x of its leftmost glyph and its
/// advance (its glyphs' advances, spacing included). A cluster's glyphs
/// share their `start`.
fn glyph_clusters(buffer: &Buffer) -> Clusters {
    let mut glyphs: Vec<(usize, usize, f32, f32)> = buffer
        .layout_runs()
        .flat_map(|run| run.glyphs.iter().map(|g| (g.start, g.end, g.x, g.w)))
        .collect();
    glyphs.sort_by_key(|g| g.0);
    let mut clusters: Vec<(Range<usize>, f32, f32)> = Vec::new();
    for (start, end, x, w) in glyphs {
        match clusters.last_mut() {
            Some(cluster) if cluster.0.start == start => {
                cluster.0.end = cluster.0.end.max(end);
                cluster.1 = cluster.1.min(x);
                cluster.2 += w;
            }
            _ => clusters.push((start..end, x, w)),
        }
    }
    clusters
}

/// The shaping clusters of one unwrapped line, in logical order: each
/// one's byte range and advance.
fn clusters(buffer: &Buffer) -> Vec<(usize, usize, f32)> {
    glyph_clusters(buffer)
        .into_iter()
        .map(|(range, _, advance)| (range.start, range.end, advance))
        .collect()
}

/// The byte length of the longest run of `clusters` (from the first) whose
/// advances fit in `room`: the cut `TextLine::createEllipsis` makes.
pub(crate) fn fitting_prefix(clusters: &[(usize, usize, f32)], room: f32) -> usize {
    let mut used = 0.0;
    let mut cut = 0;
    for &(start, end, advance) in clusters {
        if used + advance > room + EPSILON {
            return start;
        }
        used += advance;
        cut = end;
    }
    cut
}

/// The text in `bytes` of the paragraph of `line`, to be laid out as a
/// paragraph of its own and read as it is in `whole`: what it reads beside
/// it there sets the way of its first number and its last comma, and one
/// bracket of a pair the other's, so each word is told its own way, which
/// `whole` has as levels (UAX #9: a number in a Hebrew word's line, 2, is
/// in the Hebrew, 1, which is in the Latin, 0). So are the letters of the
/// paragraph's own way: a dash between two numbers of a Hebrew line, untold,
/// took the numbers' way, and "12 – 16" changed round. The characters that
/// tell it show nothing.
fn read_as_laid_out(whole: &Buffer, line: &Line, bytes: Range<usize>) -> String {
    /// What starts a word read from the left (U+202D, the left-to-right
    /// override) and one read from the right (U+202E), and ends it (U+202C).
    const FROM_THE_LEFT: char = '\u{202D}';
    const FROM_THE_RIGHT: char = '\u{202E}';
    const END: char = '\u{202C}';

    let paragraph = whole.lines[line.paragraph].text();
    let mut levels: Vec<(usize, u8)> = whole
        .layout_runs()
        .filter(|run| run.line_i == line.paragraph)
        .flat_map(|run| run.glyphs.iter().map(|g| (g.start, g.level.number())))
        .filter(|(at, _)| bytes.contains(at))
        .collect();
    levels.sort_unstable();
    levels.dedup_by_key(|(at, _)| *at);
    // The left-to-right mark and the right-to-left mark: the paragraph's own
    // way, whichever its first word is.
    let (own, mark) = if line.from_the_right {
        (1, '\u{200F}')
    } else {
        (0, '\u{200E}')
    };
    let start = |level: u8| match level % 2 {
        0 => FROM_THE_LEFT,
        _ => FROM_THE_RIGHT,
    };
    let mut told = String::from_iter([mark, start(own)]);
    let mut level = own;
    let ends = levels.iter().skip(1).map(|(at, _)| *at).chain([bytes.end]);
    for (&(at, new), end) in levels.iter().zip(ends) {
        let new = new.max(own);
        while level > new {
            told.push(END);
            level -= 1;
        }
        while level < new {
            level += 1;
            told.push(start(level));
        }
        // Any that the text brings along are in the levels already.
        let tells = |c: char| {
            matches!(
                c,
                '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            )
        };
        told.extend(paragraph[at..end].chars().filter(|c| !tells(*c)));
    }
    told.extend((own..=level).map(|_| END));
    told
}

/// Lays `spec` out in `bounds` (see the module docs).
pub(crate) fn lay_out(font_system: &mut FontSystem, spec: &Spec<'_>, bounds: Size) -> Laid {
    let styled = attributes(spec.font, spec.size, spec.letter_spacing, spec.tabular);
    let finish = |font_system: &mut FontSystem, mut buffer: Buffer, shown: Option<String>| {
        let min_bounds = graphics_text::align(&mut buffer, font_system, spec.align_x);
        Laid {
            buffer,
            min_bounds,
            shown,
        }
    };
    let Some(max_lines) = spec.max_lines.filter(|_| bounds.width.is_finite()) else {
        let wrap = graphics_text::to_wrap(spec.wrapping);
        let plain = buffer(font_system, spec, bounds, wrap, &[(spec.content, styled)]);
        return finish(font_system, plain, None);
    };
    let wrap = if max_lines == 1 {
        Wrap::None
    } else {
        Wrap::WordOrGlyph
    };
    // Every line, however tall the room: whether text is left over does
    // not depend on the height.
    let whole = buffer(
        font_system,
        spec,
        Size::new(bounds.width, f32::INFINITY),
        wrap,
        &[(spec.content, styled.clone())],
    );
    let laid_lines = lines(&whole);
    // Text is left over past the last line, or the one line is too long. (A
    // wrapped line is wider than the room only when one cluster is, which
    // SkParagraph clips without an ellipsis.)
    let overflows = laid_lines.len() > max_lines
        || (max_lines == 1
            && laid_lines
                .first()
                .is_some_and(|line| line.width > bounds.width + EPSILON));
    if !overflows {
        let mut fitted = whole;
        fitted.set_size(font_system, Some(bounds.width), Some(bounds.height));
        return finish(font_system, fitted, None);
    }
    let paragraph_text = |paragraph: usize| {
        whole
            .lines
            .get(paragraph)
            .map(|line| line.text())
            .unwrap_or_default()
    };
    // The lines before the last stay as laid out (each ending where it
    // wrapped); the last runs on with the rest of its paragraph, cut. Each
    // is a paragraph of its own as it is drawn, which is told how to read
    // where words of both directions are in the text: by its own first word
    // alone, a line of a Hebrew note that began with a Latin one read from
    // the left, that word at the wrong end.
    let turns = whole
        .layout_runs()
        .any(|run| letters::turns(run.rtl, run.glyphs));
    let alone = |line: &Line, end: usize| {
        let bytes = line.start..end;
        if turns {
            Cow::Owned(read_as_laid_out(&whole, line, bytes))
        } else {
            Cow::Borrowed(&paragraph_text(line.paragraph)[bytes])
        }
    };
    let mut kept = String::new();
    let mut drawn = String::new();
    for line in &laid_lines[..max_lines - 1] {
        let paragraph = paragraph_text(line.paragraph);
        let text = paragraph[line.start..line.end].trim_end();
        kept.push_str(text);
        kept.push('\n');
        drawn.push_str(&alone(line, line.start + text.len()));
        drawn.push('\n');
    }
    let last = laid_lines[max_lines - 1];
    let rest = &paragraph_text(last.paragraph)[last.start..];
    let solid = attributes(spec.font, spec.size, 0.0, false);
    let ellipsis = buffer(
        font_system,
        spec,
        Size::INFINITE,
        Wrap::None,
        &[(ELLIPSIS, solid.clone())],
    );
    let ellipsis_width = lines(&ellipsis).first().map_or(0.0, |line| line.width);
    let unwrapped = buffer(
        font_system,
        spec,
        Size::INFINITE,
        Wrap::None,
        &[(rest, styled.clone())],
    );
    let rest_clusters = clusters(&unwrapped);
    let mut cut = fitting_prefix(&rest_clusters, bounds.width - ellipsis_width);
    loop {
        let head = format!("{drawn}{}", alone(&last, last.start + cut));
        let shown = buffer(
            font_system,
            spec,
            bounds,
            Wrap::None,
            &[(&head, styled.clone()), (ELLIPSIS, solid.clone())],
        );
        // Shaped together, the cut line can kern a hair wider than its
        // clusters summed: give back a cluster until it fits.
        let too_wide = lines(&shown)
            .last()
            .is_some_and(|line| line.width > bounds.width + EPSILON);
        let shorter = rest_clusters.iter().rev().find(|c| c.0 < cut).map(|c| c.0);
        match (too_wide, shorter) {
            (true, Some(shorter)) => cut = shorter,
            _ => {
                let says = format!("{kept}{}{ELLIPSIS}", &rest[..cut]);
                return finish(font_system, shown, Some(says));
            }
        }
    }
}

/// Where `text`, one line of `clusters` (each its byte range and advance)
/// too long for `room`, is cut for a middle ellipsis: the byte its head
/// ends at and the byte its tail starts at. Between whole words where that
/// fits ([`word_cut`]), else at a letter ([`letter_cut`]). Every middle cut
/// in the app is one of these.
pub(crate) fn middle_cut(
    text: &str,
    clusters: &[(usize, usize, f32)],
    room: f32,
) -> (usize, usize) {
    word_cut(text, clusters, room).unwrap_or_else(|| letter_cut(text, clusters, room))
}

/// The cut that leaves out whole words, the spaces it falls at kept beside
/// the "…" ("Take … 2 copy"): without them it read as another's whole name
/// ("Take 2 copy"). Of the cuts that fit, the one with the most numbers,
/// which tell names alike apart ("Take 1 … copy", not "Take … copy"), then
/// the most text, more of its end where two tie. Its start takes a third of
/// the room at least, and so does its end where a cut has it so: the most
/// text alone was nearly all of a name's end, and "The … Opera (duet,
/// Christine’s part)" had lost what it is known by. `None` where no cut does
/// (a long word at the start, or little room).
fn word_cut(text: &str, clusters: &[(usize, usize, f32)], room: f32) -> Option<(usize, usize)> {
    /// A word: its byte range, where it starts and ends along the line, and
    /// how many of the words up to it have a number.
    struct Word {
        start: usize,
        end: usize,
        from: f32,
        to: f32,
        numbers: usize,
    }
    /// What a cut keeps, the best of them the greatest: whether its end has
    /// a third of the room, how many numbers, and how much text.
    type Kept = (bool, usize, f32);
    let mut words: Vec<Word> = Vec::new();
    let mut x = 0.0;
    let mut in_word = false;
    for &(start, end, advance) in clusters {
        let part = text.get(start..end).unwrap_or_default();
        let space = part.chars().all(char::is_whitespace);
        if !space {
            match words.last_mut() {
                Some(word) if in_word => (word.end, word.to) = (end, x + advance),
                _ => words.push(Word {
                    start,
                    end,
                    from: x,
                    to: x + advance,
                    numbers: 0,
                }),
            }
        }
        in_word = !space;
        x += advance;
    }
    let mut numbers = 0;
    for word in &mut words {
        let has_number = text
            .get(word.start..word.end)
            .is_some_and(|w| w.contains(char::is_numeric));
        numbers += usize::from(has_number);
        word.numbers = numbers;
    }
    let mut best: Option<(Kept, (usize, usize))> = None;
    // The head is the words before `next`, the tail those after `last`, the
    // first word left out and the last one.
    for (next, before) in words.iter().skip(1).zip(&words) {
        let head = next.from;
        let Some(last) = words
            .iter()
            .take(words.len() - 1)
            .find(|w| w.start >= next.start && head + (x - w.to) <= room + EPSILON)
        else {
            break;
        };
        if head < room / 3.0 {
            continue;
        }
        let tail = x - last.to;
        let kept = (
            tail >= room / 3.0,
            before.numbers + numbers - last.numbers,
            head + tail,
        );
        if best.is_none_or(|(most, _)| kept > most) {
            best = Some((kept, (next.start, last.end)));
        }
    }
    best.map(|(_, cut)| cut)
}

/// The cut at a letter: the head takes half the room, or its first letter
/// where that has room at all (one letter of a name is its first; with room
/// for the last alone, none is kept), and the tail what the head leaves, the spaces either side of the
/// "…" dropped. Whole clusters
/// only, so a glyph is never split; no number is cut, which would read as
/// another ("Take 1…" of "Take 12"), unless it is all there is on its side.
/// Between two whole words the head gives up a letter, so the cut does not
/// read as a whole name (see [`word_cut`]).
fn letter_cut(text: &str, clusters: &[(usize, usize, f32)], room: f32) -> (usize, usize) {
    let is = |of: fn(char) -> bool, c: Option<char>| c.is_some_and(of);
    let before = |at: usize| text.get(..at).and_then(|t| t.chars().next_back());
    let after = |at: usize| text.get(at..).and_then(|t| t.chars().next());
    let in_number = |at: usize| is(char::is_numeric, before(at)) && is(char::is_numeric, after(at));

    let Some(&(_, first, _)) = clusters.first().filter(|c| c.2 <= room + EPSILON) else {
        return (0, clusters.last().map_or(0, |c| c.1));
    };
    let mut head = fitting_prefix(clusters, room / 2.0).max(first);
    if in_number(head) {
        let start = text[..head].trim_end_matches(char::is_numeric).len();
        if start > 0 {
            head = start;
        }
    }
    let used: f32 = clusters
        .iter()
        .take_while(|c| c.1 <= head)
        .map(|c| c.2)
        .sum();
    let mut left = room - used;
    let mut tail = clusters.last().map_or(head, |c| c.1);
    for &(start, _, advance) in clusters.iter().rev() {
        if start < head || advance > left + EPSILON {
            break;
        }
        left -= advance;
        tail = start;
    }
    if tail > head && in_number(tail) {
        let number = text[tail..].len() - text[tail..].trim_start_matches(char::is_numeric).len();
        if tail + number < text.len() {
            tail += number;
        }
    }
    head = text.get(..head).map_or(head, |t| t.trim_end().len());
    tail = text
        .get(tail..)
        .map_or(tail, |t| text.len() - t.trim_start().len());
    let whole_words = is(char::is_whitespace, after(head)) && is(char::is_whitespace, before(tail));
    if whole_words {
        // The head's last cluster, unless it is all the head has.
        let last = clusters.iter().rev().find(|c| c.1 <= head);
        head = last.map(|c| c.0).filter(|&at| at > 0).unwrap_or(head);
    }
    (head, tail.max(head))
}

/// [`lay_out`] for a middle ellipsis: one line, whole when it fits, else
/// its start and its end around "…" ([`middle_cut`]). Text in more than
/// one paragraph is cut at the end, as [`lay_out`] cuts it.
pub(crate) fn lay_out_middle(font_system: &mut FontSystem, spec: &Spec<'_>, bounds: Size) -> Laid {
    let one_line = Spec {
        max_lines: Some(1),
        ..spec.clone()
    };
    if !bounds.width.is_finite() {
        return lay_out(font_system, &one_line, bounds);
    }
    let styled = attributes(spec.font, spec.size, spec.letter_spacing, spec.tabular);
    let unwrapped = buffer(
        font_system,
        spec,
        Size::INFINITE,
        Wrap::None,
        &[(spec.content, styled.clone())],
    );
    let fits = lines(&unwrapped)
        .first()
        .is_none_or(|line| line.width <= bounds.width + EPSILON);
    // Text in more than one paragraph (a line feed, or any other paragraph
    // separator: U+2029, U+001C–U+001E, U+0085, or a lone CR in text that
    // is not all ASCII) is cut at its first paragraph's end, as a one-line
    // ellipsis cuts it: each paragraph's glyphs count their bytes from its
    // own start, so its cut would mix the paragraphs' offsets, and it sliced
    // inside a character.
    if fits || unwrapped.lines.len() > 1 {
        return lay_out(font_system, &one_line, bounds);
    }
    let solid = attributes(spec.font, spec.size, 0.0, false);
    let ellipsis = buffer(
        font_system,
        spec,
        Size::INFINITE,
        Wrap::None,
        &[(ELLIPSIS, solid.clone())],
    );
    let ellipsis_width = lines(&ellipsis).first().map_or(0.0, |line| line.width);
    let all = clusters(&unwrapped);
    let mut room = bounds.width - ellipsis_width;
    loop {
        let (head, tail) = middle_cut(spec.content, &all, room.max(0.0));
        // Whole clusters of one paragraph fall between characters; a cut
        // that did not would slice inside one, so the text is cut at its
        // end instead, a cut that holds.
        let (Some(head_text), Some(tail_text)) =
            (spec.content.get(..head), spec.content.get(tail..))
        else {
            return lay_out(font_system, &one_line, bounds);
        };
        let shown = buffer(
            font_system,
            spec,
            bounds,
            Wrap::None,
            &[
                (head_text, styled.clone()),
                (ELLIPSIS, solid.clone()),
                (tail_text, styled.clone()),
            ],
        );
        // Shaped together, the cut line can kern a hair wider than its
        // clusters summed: give back a pixel of room until it fits.
        let too_wide = lines(&shown)
            .first()
            .is_some_and(|line| line.width > bounds.width + EPSILON);
        if too_wide && room > 1.0 {
            room -= 1.0;
            continue;
        }
        let mut shown = shown;
        let min_bounds = graphics_text::align(&mut shown, font_system, spec.align_x);
        return Laid {
            buffer: shown,
            min_bounds,
            shown: Some(format!("{head_text}{ELLIPSIS}{tail_text}")),
        };
    }
}

/// Where the name `text` quotes is in it: between its first “ and its last
/// ”, so a name with quotes of its own is one name.
pub(crate) fn quoted(text: &str) -> Option<Range<usize>> {
    let start = text.find('\u{201c}')? + '\u{201c}'.len_utf8();
    let end = text.rfind('\u{201d}')?;
    let name = text::inside_isolates(text.get(start..end)?);
    (!name.is_empty()).then_some(start + name.start..start + name.end)
}

/// [`lay_out`] for a quoted ellipsis: whole when it fits its lines, else
/// the name it quotes cut in its middle ([`middle_cut`]), to the most of it
/// that leaves the rest its place. Text that quotes no name, whose name is
/// in more than one paragraph (see [`lay_out_middle`]), or whose words
/// around the name alone are too long, is cut at its end.
pub(crate) fn lay_out_quoted(font_system: &mut FontSystem, spec: &Spec<'_>, bounds: Size) -> Laid {
    let whole = lay_out(font_system, spec, bounds);
    let (Some(_), Some(range)) = (&whole.shown, quoted(spec.content)) else {
        return whole;
    };
    let styled = attributes(spec.font, spec.size, spec.letter_spacing, spec.tabular);
    let solid = attributes(spec.font, spec.size, 0.0, false);
    let name = &spec.content[range.clone()];
    let unwrapped = buffer(
        font_system,
        spec,
        Size::INFINITE,
        Wrap::None,
        &[(name, styled.clone())],
    );
    if unwrapped.lines.len() > 1 {
        return whole;
    }
    let all = clusters(&unwrapped);
    let max_lines = spec.max_lines.unwrap_or(1);
    let wrap = if max_lines == 1 {
        Wrap::None
    } else {
        Wrap::WordOrGlyph
    };
    // The text with `room` px of its name, if that fits its lines.
    let mut cut_to = |room: usize| -> Option<(Buffer, String)> {
        let (head, tail) = middle_cut(name, &all, room as f32);
        let head = spec.content.get(..range.start + head)?;
        let tail = spec.content.get(range.start + tail..)?;
        let shown = buffer(
            font_system,
            spec,
            Size::new(bounds.width, f32::INFINITY),
            wrap,
            &[
                (head, styled.clone()),
                (ELLIPSIS, solid.clone()),
                (tail, styled.clone()),
            ],
        );
        let laid = lines(&shown);
        let fits =
            laid.len() <= max_lines && laid.iter().all(|line| line.width <= bounds.width + EPSILON);
        fits.then(|| (shown, format!("{head}{ELLIPSIS}{tail}")))
    };
    // How much of the name fits depends on where the lines wrap, so it is
    // found by trying: halving what is left between a room that fits and
    // one that does not, down to a pixel.
    let mut best = None;
    let (mut fits, mut over) = (0, (bounds.width * max_lines as f32).ceil() as usize + 1);
    while over - fits > 1 {
        let room = fits + (over - fits) / 2;
        match cut_to(room) {
            Some(shown) => (best, fits) = (Some(shown), room),
            None => over = room,
        }
    }
    let Some((mut shown, text)) = best.or_else(|| cut_to(0)) else {
        return whole;
    };
    shown.set_size(font_system, Some(bounds.width), Some(bounds.height));
    let min_bounds = graphics_text::align(&mut shown, font_system, spec.align_x);
    Laid {
        buffer: shown,
        min_bounds,
        shown: Some(text),
    }
}

/// The width of `content` on one line as [`StudioText`] sets it in `font`
/// at `size`: what a menu measures its rows by. Remembered per text for the
/// font system's version, as a menu is built with every view. Takes the
/// font system's lock: never call it with that lock held.
pub(crate) fn line_width(content: &str, size: f32, font: Font) -> f32 {
    type Measured = (String, u32, Font, Version, f32);
    thread_local! {
        static WIDTHS: std::cell::RefCell<Vec<Measured>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }
    let version = font_system().read().expect("Read font system").version();
    let known = WIDTHS.with(|w| {
        w.borrow()
            .iter()
            .find(|(c, s, f, v, _)| {
                c == content && *s == size.to_bits() && *f == font && *v == version
            })
            .map(|m| m.4)
    });
    if let Some(width) = known {
        return width;
    }
    let (_, measured) = line(content, size, LineHeight::Relative(1.0), font, false);
    WIDTHS.with(|w| {
        let mut w = w.borrow_mut();
        if w.len() >= 256 {
            w.clear();
        }
        w.push((
            content.to_string(),
            size.to_bits(),
            font,
            version,
            measured.width,
        ));
    });
    measured.width
}

/// One unwrapped line of `content` laid out as [`StudioText`] lays it out,
/// for a widget that places its own text: the buffer to draw with
/// [`draw_line`], and its size.
pub(crate) fn line(
    content: &str,
    size: f32,
    line_height: LineHeight,
    font: Font,
    tabular: bool,
) -> (Arc<Buffer>, Size) {
    let spec = Spec {
        content,
        size,
        line_height: line_height.to_absolute(Pixels(size)).0,
        font,
        align_x: Alignment::Default,
        wrapping: Wrapping::None,
        letter_spacing: 0.0,
        tabular,
        max_lines: None,
    };
    let mut font_system = font_system().write().expect("Write font system");
    let laid = lay_out(font_system.raw(), &spec, Size::INFINITE);
    (Arc::new(laid.buffer), laid.min_bounds)
}

/// Draws a [`line`] with its top-left at `position`.
pub(crate) fn draw_line(
    renderer: &mut Renderer,
    buffer: &Arc<Buffer>,
    position: Point,
    color: Color,
    viewport: Rectangle,
) {
    renderer.fill_raw(Raw {
        buffer: Arc::downgrade(buffer),
        position,
        color,
        clip_bounds: viewport,
    });
}

// ---------------------------------------------------------------- canvas

/// `content` set on one line as [`StudioText`] sets it: each shaping
/// cluster's byte range, x and advance, and the line's width. `None` for
/// text in more than one paragraph (see [`lay_out_middle`]), whose glyphs
/// count their bytes from their own paragraph's start.
pub(crate) fn line_clusters(
    font_system: &mut FontSystem,
    spec: &Spec<'_>,
) -> Option<(Clusters, f32)> {
    let one_line = Spec {
        wrapping: Wrapping::None,
        max_lines: None,
        ..spec.clone()
    };
    let laid = lay_out(font_system, &one_line, Size::INFINITE);
    (laid.buffer.lines.len() == 1).then(|| (glyph_clusters(&laid.buffer), laid.min_bounds.width))
}

/// `frame.fill_text(text)` with `spacing` px after every glyph
/// (`TextStyle.letterSpacing` on a `TextPainter`): see [`fill_canvas_text`].
pub fn fill_spaced_text(frame: &mut iced::widget::canvas::Frame, text: Text, spacing: f32) {
    fill_canvas_text(frame, text, spacing);
}

/// `frame.fill_text(text)` with tabular figures (`fontFeatures:
/// [FontFeature.tabularFigures()]` on a `TextPainter`). A canvas's text
/// carries no OpenType features, so it is set in a copy of its face whose
/// every run takes `tnum` ([`tabular_font`]): the font's own tabular
/// figures, shaped as HarfBuzz shaped them for SkParagraph.
pub fn fill_tabular_text(frame: &mut iced::widget::canvas::Frame, text: Text) {
    let font = tabular_font(text.font);
    frame.fill_text(Text { font, ..text });
}

/// A font that sets text as `font` does, with tabular figures: a copy of
/// the face `font` resolves to, added to the font system under a family of
/// its own, at the face's instance with the `tnum` feature on every run
/// (cosmic-text's `FaceInstance::features`). One copy per font, made the
/// first time it is asked for; `font` itself if it names no family or the
/// font system has no face for it. Takes the font system's lock: never call
/// it with that lock held.
pub fn tabular_font(font: Font) -> Font {
    use std::sync::Mutex;
    static COPIES: Mutex<Vec<(Font, Font)>> = Mutex::new(Vec::new());

    let mut copies = COPIES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, copy)) = copies.iter().find(|(of, _)| *of == font) {
        return *copy;
    }
    let mut fonts = font_system().write().expect("Write font system");
    let copy = tabular_copy(fonts.raw(), font, copies.len()).unwrap_or(font);
    copies.push((font, copy));
    copy
}

/// [`tabular_font`]'s copy of `font`'s face, the `index`th made.
fn tabular_copy(fonts: &mut FontSystem, font: Font, index: usize) -> Option<Font> {
    use cosmic_text::fontdb::{self, FaceInfo, Language, Query};
    use cosmic_text::FaceInstance;

    let iced::font::Family::Name(name) = font.family else {
        return None;
    };
    let weight = fontdb::Weight(crate::ui::core::system_font::weight_value(font.weight));
    let id = fonts.db().query(&Query {
        families: &[fontdb::Family::Name(name)],
        weight,
        stretch: fontdb::Stretch::Normal,
        style: fontdb::Style::Normal,
    })?;
    let info = fonts.db().face(id)?.clone();
    let family: &'static str =
        Box::leak(format!(".Vocara tabular {index} {name}").into_boxed_str());
    let instance = fonts.face_instance(id).cloned().unwrap_or(FaceInstance {
        coords: Vec::new(),
        untracked: false,
        features: Vec::new(),
    });
    let copy = fonts.db_mut().push_face_info(FaceInfo {
        families: vec![(family.to_string(), Language::English_UnitedStates)],
        ..info
    });
    fonts.set_face_instance(
        copy,
        Some(FaceInstance {
            features: vec![(*b"tnum", 1)],
            ..instance
        }),
    );
    Some(Font {
        family: iced::font::Family::Name(family),
        ..font
    })
}

/// `frame.fill_text(text)` set as [`StudioText`] sets it, with `spacing` px
/// after every glyph. A canvas draws its own text, which takes no letter
/// spacing, so the line is laid out here and each cluster drawn where it
/// landed. The alignment is the laid-out line's.
pub fn fill_canvas_text(frame: &mut iced::widget::canvas::Frame, text: Text, spacing: f32) {
    if spacing == 0.0 || text.content.is_empty() {
        frame.fill_text(text);
        return;
    }
    let one_line = {
        let mut font_system = font_system().write().expect("Write font system");
        let spec = Spec {
            content: &text.content,
            size: text.size.0,
            line_height: text.line_height.to_absolute(text.size).0,
            font: text.font,
            align_x: Alignment::Default,
            wrapping: Wrapping::None,
            letter_spacing: spacing,
            tabular: false,
            max_lines: None,
        };
        line_clusters(font_system.raw(), &spec)
    };
    // Text in paragraphs of its own is the canvas's to draw, unspaced: its
    // clusters' bytes are each paragraph's, and sliced from the whole text
    // they cut inside a character.
    let Some((clusters, width)) = one_line else {
        frame.fill_text(text);
        return;
    };
    let left = match text.align_x {
        Alignment::Center => text.position.x - width / 2.0,
        Alignment::Right => text.position.x - width,
        Alignment::Default | Alignment::Left | Alignment::Justified => text.position.x,
    };
    for (range, x, _) in clusters {
        frame.fill_text(Text {
            content: text.content[range].to_string(),
            position: Point::new(left + x, text.position.y),
            align_x: Alignment::Left,
            ..text.clone()
        });
    }
}

// ---------------------------------------------------------------- widget

/// What the last layout was made from.
#[derive(Debug, Clone, PartialEq)]
struct Key {
    content: String,
    bounds: Size,
    size: f32,
    line_height: f32,
    font: Font,
    align_x: Alignment,
    wrapping: Wrapping,
    letter_spacing: f32,
    tabular: bool,
    max_lines: Option<usize>,
    cut: CutAt,
    prose: bool,
    version: Version,
}

/// The widget's tree state: the last layout and what it was made from.
#[derive(Default)]
struct State {
    laid: LaidText,
    /// The layout before it. A parent that measures a label, then gives it
    /// the room there is (a marker's chip on its lane), lays it out twice in
    /// each frame: both had it shaped again, for every marker of a song.
    before: LaidText,
}

/// A text laid out, and what for.
#[derive(Default)]
struct LaidText {
    key: Option<Key>,
    buffer: Option<Arc<Buffer>>,
    min_bounds: Size,
    shown: Option<String>,
}

impl StudioText<'_> {
    fn spec(&self, renderer: &Renderer) -> Spec<'_> {
        let size = self.size.unwrap_or_else(|| renderer.default_size()).0;
        Spec {
            content: &self.content,
            size,
            line_height: self.line_height.to_absolute(Pixels(size)).0,
            font: self.font.unwrap_or_else(|| renderer.default_font()),
            align_x: self.align_x,
            wrapping: self.wrapping,
            letter_spacing: self.letter_spacing,
            tabular: self.tabular,
            max_lines: self.max_lines,
        }
    }
}

impl<M> Widget<M, Theme, Renderer> for StudioText<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        // Only as it is drawn: what it says stays as it was written.
        let content = text::with_names_isolated(Cow::Borrowed(&self.content));
        let spec = Spec {
            content: &content,
            ..self.spec(renderer)
        };
        layout::sized(limits, self.width, self.height, |limits| {
            let bounds = limits.max();
            let mut font_system = font_system().write().expect("Write font system");
            let key = Key {
                content: spec.content.to_string(),
                bounds,
                size: spec.size,
                line_height: spec.line_height,
                font: spec.font,
                align_x: spec.align_x,
                wrapping: spec.wrapping,
                letter_spacing: spec.letter_spacing,
                tabular: spec.tabular,
                max_lines: spec.max_lines,
                cut: self.cut,
                prose: self.prose,
                version: font_system.version(),
            };
            if state.laid.key.as_ref() != Some(&key) {
                std::mem::swap(&mut state.laid, &mut state.before);
            }
            if state.laid.key.as_ref() != Some(&key) {
                #[cfg(test)]
                testing::LAID_OUT.with(|n| n.set(n.get() + 1));
                let mut laid = match self.cut {
                    CutAt::End => lay_out(font_system.raw(), &spec, bounds),
                    CutAt::Middle => lay_out_middle(font_system.raw(), &spec, bounds),
                    CutAt::Quoted => lay_out_quoted(font_system.raw(), &spec, bounds),
                };
                if self.prose && bounds.width.is_finite() {
                    // A paragraph read from the right lies at the end of the
                    // width its buffer has.
                    laid.min_bounds.width = bounds.width;
                    laid.buffer.set_size(
                        font_system.raw(),
                        Some(laid.min_bounds.width),
                        Some(laid.min_bounds.height),
                    );
                }
                state.laid = LaidText {
                    key: Some(key),
                    buffer: Some(Arc::new(laid.buffer)),
                    min_bounds: laid.min_bounds,
                    shown: match &content {
                        Cow::Borrowed(_) => laid.shown,
                        Cow::Owned(_) => laid.shown.map(|shown| text::without_isolates(&shown)),
                    },
                };
            }
            state.laid.min_bounds
        })
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = &tree.state.downcast_ref::<State>().laid;
        let Some(buffer) = &state.buffer else {
            return;
        };
        let position = layout
            .bounds()
            .anchor(state.min_bounds, self.align_x, self.align_y);
        draw_line(
            renderer,
            buffer,
            position,
            self.color.unwrap_or(style.text_color),
            *viewport,
        );
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), &self.content);
        if let Some(shown) = &tree.state.downcast_ref::<State>().laid.shown {
            operation.text(None, layout.bounds(), shown);
            operation.custom(None, layout.bounds(), &mut Cut);
        }
    }
}

/// What a [`StudioText`] its ellipsis cut reports to operations (as
/// `custom` state), after the text it shows.
pub struct Cut;

/// Whether a text in `element`, as laid out at `layout`, was cut short
/// ([`Cut`]): its ellipsis left some of it out.
pub fn is_cut<M>(
    element: &mut Element<'_, M>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
) -> bool {
    /// Whether the operation went over a [`Cut`].
    struct Seen(bool);

    impl Operation for Seen {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }

        fn custom(
            &mut self,
            _id: Option<&iced::advanced::widget::Id>,
            _bounds: Rectangle,
            state: &mut dyn std::any::Any,
        ) {
            self.0 |= state.is::<Cut>();
        }
    }

    let mut seen = Seen(false);
    element
        .as_widget_mut()
        .operate(tree, layout, renderer, &mut seen);
    seen.0
}

impl<'a, M: 'a> From<StudioText<'a>> for Element<'a, M> {
    fn from(text: StudioText<'a>) -> Self {
        Element::new(text)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! Loading the app's faces into the font system every test shares, and
    //! laying text out with them, for tests that measure text.

    use super::*;
    use crate::ui::core::theme::font;

    thread_local! {
        /// How many times a [`StudioText`] was laid out on this thread,
        /// rather than kept as it was.
        pub(crate) static LAID_OUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Loads Inter (every weight the app bundles); loading twice is a no-op.
    pub(crate) fn load_fonts() {
        font::install();
    }

    /// A one-line spec of `content` in Inter at `size` and `weight`.
    pub(crate) fn spec(content: &str, size: f32, font: Font) -> Spec<'_> {
        Spec {
            content,
            size,
            line_height: LineHeight::default().to_absolute(Pixels(size)).0,
            font,
            align_x: Alignment::Default,
            wrapping: Wrapping::None,
            letter_spacing: 0.0,
            tabular: false,
            max_lines: None,
        }
    }

    /// `spec` laid out in `width` (unbounded height).
    pub(crate) fn laid(spec: &Spec<'_>, width: f32) -> Laid {
        load_fonts();
        let mut font_system = font_system().write().expect("Write font system");
        lay_out(font_system.raw(), spec, Size::new(width, f32::INFINITY))
    }
}

#[cfg(test)]
mod tests;
