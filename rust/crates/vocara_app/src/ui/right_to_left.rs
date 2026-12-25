//! Words that read from the right (Arabic, Hebrew), alone and among others,
//! lie where words that read from the left do, by every way the app has of
//! drawing what a user wrote, by the renderer a Mac draws with (`super::gpu`)
//! and by the software one. A line of them that fitted its room was drawn at
//! the right end of the room it had been measured in, past the edge of what
//! it was in, if it was centered or held to a side: no such line of a song
//! showed in the Focus view, nor such a take's name on its strip
//! (`vendor/iced_graphics`).

use iced::advanced::text::Alignment;
use iced::alignment::Vertical;
use iced::time::Instant;
use iced::widget::canvas::Program;
use iced::widget::{canvas, container, text, Space};
use iced::{mouse, Color, Element, Length, Pixels, Point, Rectangle, Renderer, Size, Theme};

use super::random_pages::Random;
use crate::ui::core::theme::font;
use crate::ui::core::widgets::animated::testing::Frames;
use crate::ui::core::widgets::studio_text::studio_text;

/// Hebrew, Arabic, each among Latin, first and after it, and Latin.
const WORDS: [&str; 6] = [
    "שיר ראשון",
    "مرحبا بالعالم",
    "מרחק Take 2",
    "Take 2 مرحبا",
    "تجربة 12 (soft)",
    "Verse, soft",
];

/// A room for the words in a wider window, whose ink tells where they lie.
const WINDOW: Size = Size::new(500.0, 60.0);
const ROOM: Rectangle = Rectangle {
    x: 100.0,
    y: 10.0,
    width: 300.0,
    height: 40.0,
};

const SIZE: f32 = 16.0;

/// What draws a user's words, aligned in [`ROOM`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    /// iced's text (a lyric line in the Focus view).
    Iced,
    /// [`studio_text`] (a name, a label).
    Studio,
    /// [`studio_text`] on one line, cut where too long.
    Cut,
    /// The same, cut in its middle.
    CutInTheMiddle,
    /// A canvas's text (a take's name on its clip, a marker's chip).
    Canvas,
}

struct Label(&'static str, Alignment);

impl Program<()> for Label {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let x = match self.1 {
            Alignment::Center => bounds.width / 2.0,
            Alignment::Right => bounds.width,
            _ => 0.0,
        };
        frame.fill_text(canvas::Text {
            content: self.0.into(),
            position: Point::new(x, 0.0),
            color: Color::WHITE,
            size: Pixels(SIZE),
            font: font::REGULAR,
            align_x: self.1,
            align_y: Vertical::Top,
            ..canvas::Text::default()
        });
        vec![frame.into_geometry()]
    }
}

fn shown<'a>(way: Way, words: &'static str, align: Alignment, width: f32) -> Element<'a, ()> {
    let studio = studio_text(words)
        .size(SIZE)
        .color(Color::WHITE)
        .align_x(align)
        .width(Length::Fill);
    let words: Element<'a, ()> = match way {
        Way::Iced => text(words)
            .size(SIZE)
            .color(Color::WHITE)
            .align_x(align)
            .width(Length::Fill)
            .into(),
        Way::Studio => studio.into(),
        Way::Cut => studio.ellipsis(1).into(),
        Way::CutInTheMiddle => studio.ellipsis_middle().into(),
        Way::Canvas => canvas(Label(words, align))
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    };
    iced::widget::row![
        Space::new().width(ROOM.x),
        container(words)
            .width(width)
            .height(ROOM.height)
            .padding(iced::Padding::ZERO.top(ROOM.y))
    ]
    .into()
}

/// The first and the last column of the window with ink on it.
fn ink(frames: &Frames) -> Option<(f32, f32)> {
    let column = |x: usize| {
        let (from, to) = (x as f32, x as f32 + 1.0);
        frames.ink(Point::new(from, 0.0), Point::new(to, WINDOW.height)) > 0x80
    };
    let columns = 0..WINDOW.width as usize;
    let first = columns.clone().find(|x| column(*x))?;
    let last = columns.rev().find(|x| column(*x))?;
    Some((first as f32, last as f32 + 1.0))
}

/// The windows to try: one each renderer draws, where a GPU's can run.
fn windows() -> impl Iterator<Item = (&'static str, Frames)> {
    let software = Some(("software", Frames::in_software(WINDOW)));
    let gpu = Frames::on_a_gpu(WINDOW).map(|frames| ("wgpu", frames));
    [software, gpu].into_iter().flatten()
}

#[test]
fn a_line_lies_where_it_is_aligned_whichever_way_it_reads() {
    use Alignment::{Center, Default, Left, Right};
    /// A letter's own sides, and the soft edge of its ink.
    const SIDE: f32 = 4.0;
    let mut wrong = Vec::new();
    for (renderer, mut frames) in windows() {
        for way in [
            Way::Iced,
            Way::Studio,
            Way::Cut,
            Way::CutInTheMiddle,
            Way::Canvas,
        ] {
            for words in WORDS {
                for align in [Default, Left, Center, Right] {
                    frames.frame(shown(way, words, align, ROOM.width), &[], Instant::now());
                    let ink = ink(&frames);
                    let lies = ink.is_some_and(|(from, to)| {
                        // Wide enough for all of it, and not the room's.
                        let whole = to - from > 30.0 && to - from < 250.0;
                        let (at, asked) = match align {
                            Center => ((from + to) / 2.0, ROOM.center_x()),
                            Right => (to, ROOM.x + ROOM.width),
                            _ => (from, ROOM.x),
                        };
                        whole && (at - asked).abs() <= SIDE
                    });
                    if !lies {
                        wrong.push(format!("{renderer} {way:?} {align:?} {words:?}: {ink:?}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn a_line_too_long_is_cut_inside_its_room_whichever_way_it_reads() {
    /// The room of a name: some of each of [`WORDS`] is left out of it.
    const NARROW: f32 = 60.0;
    let mut wrong = Vec::new();
    for (renderer, mut frames) in windows() {
        for way in [Way::Cut, Way::CutInTheMiddle] {
            for words in WORDS {
                for align in [Alignment::Default, Alignment::Center, Alignment::Right] {
                    frames.frame(shown(way, words, align, NARROW), &[], Instant::now());
                    let ink = ink(&frames);
                    let lies = ink.is_some_and(|(from, to)| {
                        from >= ROOM.x - 1.0 && to <= ROOM.x + NARROW + 1.0 && to - from > 30.0
                    });
                    if !lies {
                        wrong.push(format!("{renderer} {way:?} {align:?} {words:?}: {ink:?}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

/// Laid out again in a room of its own width, a line stays one line: a hair
/// less than it takes, and it would break in two.
#[test]
fn a_line_held_to_its_own_width_stays_one_line() {
    use crate::ui::core::widgets::studio_text::{lay_out, Spec};
    use iced::advanced::graphics::text::font_system;
    use iced::advanced::text::Wrapping;

    // The app's fonts.
    let _ = Frames::in_software(WINDOW);
    let mut fonts = font_system().write().expect("the font system");
    let mut broken = Vec::new();
    for words in WORDS {
        for tenth in 80..400 {
            for align_x in [Alignment::Default, Alignment::Center, Alignment::Right] {
                let size = tenth as f32 / 10.0;
                let spec = Spec {
                    content: words,
                    size,
                    line_height: size * 1.5,
                    font: font::MEDIUM,
                    align_x,
                    wrapping: Wrapping::Word,
                    letter_spacing: 0.0,
                    tabular: false,
                    max_lines: None,
                };
                let laid = lay_out(fonts.raw(), &spec, Size::new(900.0, 900.0));
                let lines = laid.buffer.layout_runs().count();
                if lines != 1 {
                    broken.push(format!("{words:?} at {size}, {align_x:?}: {lines} lines"));
                }
            }
        }
    }
    assert!(broken.is_empty(), "{}\n{}", broken.len(), broken.join("\n"));
}

/// Words of both directions wrap at their spaces, as others do: the first
/// word of a run of the other direction was never taken to the next line,
/// but stuck out of its room by all of its length, and a dialog's title by
/// the closing quote of the name in it. A quote stays with its word.
#[test]
fn a_line_of_both_directions_wraps_between_its_words_inside_its_room() {
    use crate::ui::core::widgets::studio_text::{lay_out, Spec};
    use iced::advanced::graphics::text::font_system;
    use iced::advanced::text::Wrapping;

    const TEXTS: [&str; 5] = [
        "Delete “שיר אהבה ארוך מאוד על הלילה והים והעיר הישנה 12”?",
        "Breath runs out in שיר אהבה ארוך and once more in the אהבה after it",
        "אני שר את Somewhere Over the Rainbow בכל בוקר with my sister",
        "أغنية طويلة جدا Blackbird عن الحب (soft) والحياة والليل take 12",
        "Verse, soft, then loud, then soft again and out",
    ];
    // The app's fonts.
    let _ = Frames::in_software(WINDOW);
    let mut fonts = font_system().write().expect("the font system");
    let mut wrong = Vec::new();
    for content in TEXTS {
        for wrapping in [Wrapping::Word, Wrapping::WordOrGlyph] {
            // From wider than the longest word to wider than all of them.
            for width in 110..500 {
                let width = width as f32;
                let spec = Spec {
                    content,
                    size: SIZE,
                    line_height: SIZE * 1.5,
                    font: font::REGULAR,
                    align_x: Alignment::Default,
                    wrapping,
                    letter_spacing: 0.0,
                    tabular: false,
                    max_lines: None,
                };
                let laid = lay_out(fonts.raw(), &spec, Size::new(width, 900.0));
                let mut lines = Vec::new();
                let mut widest = 0.0_f32;
                for run in laid.buffer.layout_runs() {
                    let ends = run.glyphs.iter().flat_map(|g| [g.start, g.end]);
                    let (from, to) = (ends.clone().min(), ends.max());
                    lines.push(&content[from.unwrap_or(0)..to.unwrap_or(0)]);
                    widest = widest.max(run.line_w);
                }
                let words: Vec<&str> = lines.iter().map(|line| line.trim()).collect();
                if widest > width || words.join(" ") != content {
                    wrong.push(format!("{wrapping:?} in {width}: {widest} {lines:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

/// A word longer than its room is broken inside, wherever it stands: after
/// another word of its own direction in a paragraph of the other one, such as
/// a link's after its first in a Hebrew note, its first line was left out.
#[test]
fn a_long_word_among_words_of_the_other_direction_loses_no_letter() {
    use crate::ui::core::widgets::studio_text::{lay_out, Spec};
    use iced::advanced::graphics::text::cosmic_text::Buffer;
    use iced::advanced::graphics::text::{font_system, Editor};
    use iced::advanced::text::editor::Editor as _;
    use iced::advanced::text::highlighter::PlainText;
    use iced::advanced::text::Wrapping;

    const NOTES: [&str; 6] = [
        "Words: https://docs.google.com/document/d/1A2b3C4d5E6f7G8h9I0jKlMnOpQrStUvWx/edit",
        "מילים: https://docs.google.com/document/d/1A2b3C4d5E6f7G8h9I0jKlMnOpQrStUvWx/edit",
        "كلمات https://docs.google.com/document/d/1A2b3C4d5E6f7G8h9I0jKlMnOpQrStUvWx/edit",
        "לשמוע takes/Take-12-second-verse-soft-with-reverb-and-delay.wav לפני השיעור",
        "كلمات my long_name_of_a_recording_that_never_ends_anywhere الليلة",
        "Hum אהבה-ארוכה-מאוד-על-הלילה-והים-והעיר-הישנה-שלנו-ושלהם",
    ];
    /// What is wrong with the lines of `content` in a room `width` wide.
    fn wrong(content: &str, buffer: &Buffer, width: f32) -> Option<String> {
        // The space a line ends in may have no room, and moves the line along
        // by as much where the paragraph reads from the right.
        const SPACE: f32 = 4.0;
        let mut laid = vec![0; content.len()];
        let mut outside = String::new();
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                let letters = &content[glyph.start..glyph.end];
                let within = glyph.x > -0.01 && glyph.x + glyph.w < width + SPACE;
                if !within && !letters.trim().is_empty() {
                    outside.push_str(letters);
                }
                laid[glyph.start..glyph.end]
                    .iter_mut()
                    .for_each(|n| *n += 1);
            }
        }
        let missing: String = content
            .char_indices()
            .filter(|(at, letter)| laid[*at] != 1 && !letter.is_whitespace())
            .map(|(_, letter)| letter)
            .collect();
        (!outside.is_empty() || !missing.is_empty())
            .then(|| format!("{content:?} in {width}: without {missing:?}, {outside:?} outside"))
    }

    // The app's fonts.
    let _ = Frames::in_software(WINDOW);
    let mut found = Vec::new();
    for content in NOTES {
        for width in 100..=440 {
            let width = width as f32;
            // On its card.
            for wrapping in [Wrapping::WordOrGlyph, Wrapping::Glyph] {
                let spec = Spec {
                    content,
                    size: 12.0,
                    line_height: 18.0,
                    font: font::REGULAR,
                    align_x: Alignment::Default,
                    wrapping,
                    letter_spacing: 0.0,
                    tabular: false,
                    max_lines: None,
                };
                let mut fonts = font_system().write().expect("the font system");
                let laid = lay_out(fonts.raw(), &spec, Size::new(width, 900.0));
                found.extend(wrong(content, &laid.buffer, width));
            }
            // In the note editor's field.
            let mut editor = Editor::with_text(content);
            editor.update(
                Size::new(width, 900.0),
                font::REGULAR,
                Pixels(12.0),
                Pixels(18.0).into(),
                Wrapping::WordOrGlyph,
                &mut PlainText,
            );
            found.extend(wrong(content, editor.buffer(), width));
        }
    }
    assert!(found.is_empty(), "{}\n{}", found.len(), found.join("\n"));
}

/// Random words, spaces and signs of both directions, wrapped at random
/// widths in every way there is: each letter is laid out, and the lines
/// follow one another in the text.
#[test]
fn random_lines_of_both_directions_wrap_whole() {
    use iced::advanced::graphics::text::cosmic_text::{
        Attrs, Buffer, Family, Metrics, Shaping, Wrap,
    };
    use iced::advanced::graphics::text::font_system;

    const PARTS: [&str; 28] = [
        "Take",
        "two",
        " ",
        " ",
        " ",
        "  ",
        "שיר",
        "א",
        "מרחבא",
        "مرحبا",
        "(",
        ")",
        "“",
        "”",
        "12",
        "3.5",
        ",",
        ".",
        "-",
        "—",
        "🎵",
        "\t",
        "\u{200f}",
        "a",
        "supercalifragilistic",
        "été",
        "/",
        ":",
    ];
    // The app's fonts.
    let _ = Frames::in_software(WINDOW);
    let mut held = font_system().write().expect("the font system");
    let fonts = held.raw();
    let mut random = Random::new(19);
    let mut wrong = Vec::new();
    for _ in 0..5_000 {
        let text: String = (0..=random.below(12))
            .map(|_| PARTS[random.below(PARTS.len())])
            .collect();
        let wrap = [Wrap::Word, Wrap::WordOrGlyph, Wrap::Glyph][random.below(3)];
        let width = 5.0 + random.below(260) as f32;
        let size = 11.0 + random.below(6) as f32;
        let mut buffer = Buffer::new(fonts, Metrics::new(size, size * 1.4));
        buffer.set_wrap(fonts, wrap);
        buffer.set_size(fonts, Some(width), None);
        let attrs = Attrs::new().family(Family::Name("Inter"));
        buffer.set_text(fonts, &text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        let mut laid = vec![false; text.len()];
        let mut end = 0;
        let mut in_order = true;
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                laid[glyph.start..glyph.end].fill(true);
            }
            let from = run.glyphs.iter().map(|glyph| glyph.start).min();
            in_order &= from.is_none_or(|from| from >= end);
            end = run
                .glyphs
                .iter()
                .map(|glyph| glyph.end)
                .fold(end, usize::max);
        }
        let blank = |letter: char| letter.is_whitespace() || letter == '\u{200f}';
        let lost: String = text
            .char_indices()
            .filter(|(at, letter)| !laid[*at] && !blank(*letter))
            .map(|(_, letter)| letter)
            .collect();
        if !lost.is_empty() || !in_order {
            wrong.push(format!("{wrap:?} in {width}: {text:?} without {lost:?}"));
        }
    }
    drop(held);
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}
