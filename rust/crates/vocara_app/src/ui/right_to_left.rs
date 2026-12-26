//! Words that read from the right (Arabic, Hebrew), alone and among others,
//! lie where words that read from the left do, by every way the app has of
//! drawing what a user wrote, by the renderer a Mac draws with (`super::gpu`)
//! and by the software one. A line of them that fitted its room was drawn at
//! the right end of the room it had been measured in, past the edge of what
//! it was in, if it was centered or held to a side: no such line of a song
//! showed in the Focus view, nor such a take's name on its strip
//! (`vendor/iced_graphics`).

use iced::advanced::graphics::text::cosmic_text::{LayoutGlyph, LayoutRun};
use iced::advanced::graphics::text::{font_system, letters};
use iced::advanced::text::{Alignment, Wrapping};
use iced::alignment::Vertical;
use iced::time::Instant;
use iced::widget::canvas::Program;
use iced::widget::{canvas, container, Space};
use iced::{mouse, Color, Element, Length, Pixels, Point, Rectangle, Renderer, Size, Theme};
use unicode_segmentation::UnicodeSegmentation as _;

use super::random_pages::Random;
use crate::ui::core::text;
use crate::ui::core::text::{isolated, with_names_isolated, without_isolates};
use crate::ui::core::theme::font;
use crate::ui::core::widgets::animated::testing::Frames;
use crate::ui::core::widgets::studio_text::{
    lay_out, lay_out_quoted, quoted, studio_text, Laid, Spec,
};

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
    ink_between(frames, 0.0, WINDOW.height)
}

/// The same between the rows `top` and `bottom` of it.
fn ink_between(frames: &Frames, top: f32, bottom: f32) -> Option<(f32, f32)> {
    let column = |x: usize| {
        let (from, to) = (x as f32, x as f32 + 1.0);
        frames.ink(Point::new(from, top), Point::new(to, bottom)) > 0x80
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

/// A lyric, a note: a short Hebrew line stood at the left of its room, and
/// one of two rows at the right.
#[test]
fn what_is_written_in_lines_stands_at_the_side_it_is_read_from() {
    const LINE: f32 = 20.0;
    let (left, right) = (ROOM.x, ROOM.x + ROOM.width);
    let texts: [(&str, &[f32]); 8] = [
        ("שיר ראשון", &[right]),
        ("Verse, soft", &[left]),
        ("Take 2 مرحبا", &[left]),
        ("12 שיר", &[right]),
        ("שיר ראשון\nVerse, soft", &[right, left]),
        ("Verse, soft\nمرحبا بالعالم", &[left, right]),
        (
            "שיר אהבה ארוך מאוד על הלילה והים והעיר הישנה",
            &[right, right],
        ),
        // Cut at the end of its second row, below.
        (
            "Verse that is far too long for the two rows of the room it has, and שיר after it",
            &[left, left],
        ),
    ];
    let mut wrong = Vec::new();
    for (renderer, mut frames) in windows() {
        for (words, sides) in texts {
            for rows in [None, Some(2)] {
                let mut lines = studio_text(words)
                    .size(SIZE)
                    .line_height(Pixels(LINE))
                    .font(font::REGULAR)
                    .color(Color::WHITE)
                    .prose();
                if let Some(rows) = rows {
                    lines = lines.ellipsis(rows);
                }
                let room = container(lines)
                    .width(ROOM.width)
                    .padding(iced::Padding::ZERO.top(ROOM.y));
                let view: Element<'_, ()> =
                    iced::widget::row![Space::new().width(ROOM.x), room].into();
                frames.frame(view, &[], Instant::now());
                for (i, side) in sides.iter().enumerate() {
                    let top = ROOM.y + i as f32 * LINE;
                    let ink = ink_between(&frames, top, top + LINE);
                    let lies = ink.is_some_and(|(from, to)| {
                        let at = if *side == left { from } else { to };
                        from >= left - 1.0 && to <= right + 1.0 && (at - side).abs() <= 4.0
                    });
                    if !lies {
                        wrong.push(format!("{renderer} {rows:?} {words:?}, row {i}: {ink:?}"));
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

/// The first word of each line starts at the margin that its paragraph is
/// read from, whatever space the line ends with. Before a word too long for a
/// line, and where two spaces stand, a line ends with one: after a word that
/// reads the other way than its paragraph it stood between that word and the
/// margin, and on a label, where it had no room at the end of the line, it
/// moved the lines read from the right past theirs.
#[test]
fn a_space_at_the_end_of_a_line_leaves_its_words_at_the_margin() {
    use iced::advanced::graphics::text::cosmic_text::Buffer;
    use iced::advanced::graphics::text::Editor;
    use iced::advanced::text::editor::Editor as _;
    use iced::advanced::text::highlighter::PlainText;

    const LINK: &str = "docs.example.com/songs/1A2b3C4d5E6f7G8h9I0jKlMnOpQrStUvWx";
    const LONG: &str = "אהבה־ארוכה־מאוד־על־הלילה־והים־והעיר־הישנה־שלנו־ושלהם";
    let texts = [
        format!("מילים: see {LINK} לפני השיעור"),
        format!("שיר יפה  על baby  baby  12  אהבה {LONG} וגשם {LONG}"),
        format!("كلمات take 12 {LINK} الليلة "),
        format!("Hum שיר יפה {LONG} and then {LINK}"),
        format!("One  two שיר  יפה  12  three {LINK} "),
    ];
    // The app's fonts.
    let _ = Frames::in_software(WINDOW);
    let mut wrong = Vec::new();
    let mut spaces = 0;
    let mut look = |content: &str, buffer: &Buffer, width: f32, on: &str| {
        for run in buffer.layout_runs() {
            let words = |glyph: &&LayoutGlyph| !content[glyph.start..glyph.end].trim().is_empty();
            let drawn = run.glyphs.iter().filter(words);
            let away = if run.rtl {
                width - drawn.map(|g| g.x + g.w).fold(0.0, f32::max)
            } else {
                drawn.map(|g| g.x).fold(width, f32::min)
            };
            let shown = &content[letters::bytes(run.glyphs)];
            spaces += usize::from(shown.ends_with(' '));
            if away.abs() > 0.01 {
                wrong.push(format!(
                    "{shown:?} in {width}, {on}: {away} from its margin"
                ));
            }
        }
    };
    for content in &texts {
        for room in 100..=440 {
            let bounds = Size::new(room as f32, 900.0);
            let laid = {
                let mut fonts = font_system().write().expect("the font system");
                lay_out(fonts.raw(), &label(content), bounds)
            };
            // It is drawn from the left of its room.
            let box_width = laid.min_bounds.width.min(bounds.width);
            look(content, &laid.buffer, box_width, "a label");
            let mut editor = Editor::with_text(content);
            let (size, line_height) = (Pixels(SIZE), Pixels(SIZE * 1.5).into());
            editor.update(
                bounds,
                font::REGULAR,
                size,
                line_height,
                Wrapping::WordOrGlyph,
                &mut PlainText,
            );
            look(content, editor.buffer(), bounds.width, "a field");
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    assert!(spaces > 1000, "{spaces} lines that end with a space");
}

/// Lines with a space at their end where they wrap (before a word too long for
/// a line, or two spaces), where they are broken, and where the text ends. The
/// last one's long word begins on the line of the first two where that has
/// room for a letter of it.
const WITH_SPACES: [&str; 7] = [
    "Home baby  song and communicationscommunications a ",
    "Home baby ",
    "One  two \nthree   \nfour communicationscommunications",
    "שיר אהבה  baby ישראליםישראליםישראליםישראלים וגשם ",
    "Take שיר יפה  ",
    "שיר ok communicationscommunications   שיר ",
    "שיר אהבה communicationscommunications",
];

/// A line is centered by its words, and ends with one at the right margin or
/// starts with one at the left, whatever spaces it ends with, as in a
/// browser. The spaces were counted: "Home" over a word too long for a line
/// was half a space left of the center.
#[test]
fn the_spaces_a_line_ends_with_do_not_move_its_words() {
    // The app's fonts.
    let _ = Frames::in_software(WINDOW);
    let mut wrong = Vec::new();
    let mut spaces = 0;
    for content in WITH_SPACES {
        for align_x in [Alignment::Center, Alignment::Right, Alignment::Left] {
            for wrapping in [Wrapping::WordOrGlyph, Wrapping::Word, Wrapping::None] {
                for room in 60..=300 {
                    let spec = Spec {
                        align_x,
                        wrapping,
                        ..label(content)
                    };
                    let laid = {
                        let mut fonts = font_system().write().expect("the font system");
                        lay_out(fonts.raw(), &spec, Size::new(room as f32, 900.0))
                    };
                    // It is held to its room by the middle or the side of
                    // the box of this width.
                    let box_width = laid.min_bounds.width;
                    let lines: Vec<&str> = content.split('\n').collect();
                    for run in laid.buffer.layout_runs() {
                        let line = lines[run.line_i];
                        let shown = letters::bytes(run.glyphs);
                        let words = shown.start..line[..shown.end].trim_end().len();
                        spaces += usize::from(words.end < shown.end);
                        let words = run.glyphs.iter().filter(|g| words.contains(&g.start));
                        let left = words.clone().map(|g| g.x).fold(f32::MAX, f32::min);
                        let right = words.map(|g| g.x + g.w).fold(f32::MIN, f32::max);
                        let away = match align_x {
                            Alignment::Center => (left + right - box_width) / 2.0,
                            Alignment::Right => right - box_width,
                            _ => left,
                        };
                        if away.abs() > 0.01 {
                            wrong.push(format!(
                                "{:?} in {room}, {align_x:?}, {wrapping:?}: {away}",
                                &line[shown]
                            ));
                        }
                    }
                }
            }
        }
    }
    let first = &wrong[..wrong.len().min(20)];
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), first.join("\n"));
    assert!(spaces > 1000, "{spaces} lines that end with a space");
}

/// A line that wraps starts with a word, as in a browser: every space before
/// it is the line's above, which may have no room to show it. Of those without
/// room two were left out, and the third was at the next line's start, or
/// alone in a line of its own; after a word that sticks out of its line, for
/// it is too long for one and is not broken, the second was.
#[test]
fn a_line_that_wraps_starts_with_a_word() {
    use iced::advanced::graphics::text::Editor;
    use iced::advanced::text::editor::Editor as _;
    use iced::advanced::text::highlighter::PlainText;

    // The app's fonts.
    let _ = Frames::in_software(WINDOW);
    let gaps = [" ", "  ", "   ", "    ", "       "];
    let words = [
        ["Home", "baby", "communicationscommunications", "song", "12"],
        ["שיר", "אהבה", "ישראליםישראליםישראליםישראלים", "וגשם", "12"],
        ["Home", "שיר", "communicationscommunications", "אהבה", "ok"],
        ["שיר", "Home", "ישראליםישראליםישראליםישראלים", "baby", "יפה"],
    ];
    let texts = words.map(|words| gaps.map(|gap| words.join(gap) + gap));
    let mut wrapped = 0;
    let mut look = |content: &str, runs: Vec<LayoutRun<'_>>, height: Option<f32>, on: &str| {
        for (n, run) in runs.iter().enumerate().skip(1) {
            let start = letters::bytes(run.glyphs).start;
            assert!(
                !content[start..].starts_with(' '),
                "line {n} of {content:?} on {on}"
            );
            wrapped += 1;
        }
        // A line is as high as its fonts make it, which are the machine's for
        // Hebrew.
        let lines: f32 = runs.iter().map(|run| run.line_height).sum();
        assert!(
            height.is_none_or(|height| (height - lines).abs() < 0.1),
            "{content:?} on {on}: {height:?} high, {lines} of lines"
        );
    };
    for content in texts.iter().flatten() {
        for room in (60..=300).step_by(3) {
            let bounds = Size::new(room as f32, 900.0);
            for wrapping in [Wrapping::WordOrGlyph, Wrapping::Word] {
                let spec = Spec {
                    wrapping,
                    ..label(content)
                };
                let laid = {
                    let mut fonts = font_system().write().expect("the font system");
                    lay_out(fonts.raw(), &spec, bounds)
                };
                let runs = laid.buffer.layout_runs().collect();
                let on = format!("a label {room} wide, {wrapping:?}");
                // Its box is as wide as a word too long for its room, where
                // it does not cut one, and holds fewer lines.
                let height = (wrapping != Wrapping::Word).then_some(laid.min_bounds.height);
                look(content, runs, height, &on);
            }
            let mut editor = Editor::with_text(content);
            editor.update(
                bounds,
                font::REGULAR,
                Pixels(SIZE),
                Pixels(SIZE * 1.5).into(),
                Wrapping::WordOrGlyph,
                &mut PlainText,
            );
            let runs = editor.buffer().layout_runs().collect();
            let on = format!("a field {room} wide");
            look(content, runs, Some(editor.min_bounds().height), &on);
        }
    }
    assert!(wrapped > 10_000, "{wrapped}");
}

/// A label of `content` as the app lays one out.
fn label(content: &str) -> Spec<'_> {
    Spec {
        content,
        size: SIZE,
        line_height: SIZE * 1.5,
        font: font::REGULAR,
        align_x: Alignment::Default,
        wrapping: Wrapping::WordOrGlyph,
        letter_spacing: 0.0,
        tabular: false,
        max_lines: None,
    }
}

/// Two spaces typed at the end of a full line have no room in it: it does not
/// show them, and the caret after them is at its end. After a last word that
/// reads the other way than its paragraph it was at that word's other side.
#[test]
fn the_caret_after_spaces_a_line_has_no_room_for_is_at_its_end() {
    use iced::advanced::graphics::text::Editor;
    use iced::advanced::text::editor::{Cursor, Editor as _, Position, Selection};
    use iced::advanced::text::highlighter::PlainText;

    // The app's fonts.
    let _ = Frames::in_software(WINDOW);
    for (line, from_the_right) in [
        ("שיר יפה ok", true),
        ("Home שיר", false),
        ("שיר יפה", true),
        ("Home ok", false),
    ] {
        let text = format!("{line}  ");
        let mut editor = Editor::with_text(&text);
        let mut caret = |width: f32| {
            editor.update(
                Size::new(width, 900.0),
                font::REGULAR,
                Pixels(SIZE),
                Pixels(SIZE * 1.5).into(),
                Wrapping::WordOrGlyph,
                &mut PlainText,
            );
            let end = Position {
                line: 0,
                column: text.len(),
            };
            editor.move_to(Cursor {
                position: end,
                selection: None,
            });
            let drawn = editor.buffer().layout_runs().next().expect("a line");
            let shown = letters::bytes(drawn.glyphs).end;
            let Selection::Caret(caret) = editor.selection() else {
                panic!("{text:?}: no caret");
            };
            (shown, drawn.line_w, caret.x)
        };
        let (_, with_spaces, _) = caret(900.0);
        let room = with_spaces - 5.0;
        let (shown, words, x) = caret(room);
        assert_eq!(shown, line.len(), "{text:?} in {room}: room for spaces");
        let end = if from_the_right { room - words } else { words };
        assert!((x - end).abs() < 0.1, "{text:?} in {room}: {x} for {end}");
    }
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
        let mut laid = vec![0; content.len()];
        let mut outside = String::new();
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                let letters = &content[glyph.start..glyph.end];
                let within = glyph.x > -0.01 && glyph.x + glyph.w < width + 0.01;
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

    const PARTS: [&str; 31] = [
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
        // What ends a paragraph but no line here.
        "\u{2029}",
        "\u{85}",
        "\u{1c}",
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
        let blank =
            |letter: char| letter.is_whitespace() || matches!(letter, '\u{200f}' | '\u{1c}');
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

/// Whatever a user pastes or a file holds, it is drawn, clicked and gone
/// through: a paragraph separator that ends no line, before words read the
/// other way, stopped the app, and so did a number nested as deep in words
/// of the other direction as Unicode lets it.
#[test]
fn no_text_stops_the_app_whatever_is_in_it() {
    use iced::advanced::graphics::text::cosmic_text::{
        Affinity, Attrs, Buffer, Cursor, Family, Metrics, Motion, Shaping, Wrap,
    };
    use std::panic::{catch_unwind, AssertUnwindSafe};

    const PARTS: [&str; 40] = [
        "Take",
        "2",
        "12 – 16",
        " ",
        " ",
        "  ",
        "שיר",
        "مرحبا",
        "لا",
        "لله",
        "(",
        "]",
        "\t",
        "\u{1c}",
        "\u{1d}",
        "\u{1e}",
        "\u{1f}",
        "\u{85}",
        "\u{b}",
        "\u{c}",
        "\u{2028}",
        "\u{2029}",
        "\u{200e}",
        "\u{200f}",
        "\u{61c}",
        "\u{202a}",
        "\u{202b}",
        "\u{202c}",
        "\u{202d}",
        "\u{202e}",
        "\u{2066}",
        "\u{2067}",
        "\u{2069}",
        "\u{200d}",
        "\u{0}",
        "\u{7}",
        "👩‍👩‍👧",
        "e\u{301}\u{323}",
        "\u{5b8}",
        "\u{fffd}",
    ];
    let motions = [
        Motion::Left,
        Motion::Right,
        Motion::Up,
        Motion::Down,
        Motion::Home,
        Motion::End,
        Motion::LeftWord,
        Motion::RightWord,
        Motion::PageUp,
        Motion::PageDown,
    ];
    // The app's fonts.
    let _ = Frames::in_software(WINDOW);
    let mut held = font_system().write().expect("the font system");
    let fonts = held.raw();
    let mut random = Random::new(20);
    // The deepest a number is nested, in words read from the left in words
    // read from the right and so on, and alone on a row of some widths.
    let nested = "\u{202b}\u{202a}".repeat(63) + "12 12 12 12";
    let mut texts = vec![nested; 100];
    texts.extend((0..4_000).map(|_| -> String {
        let parts = 0..=random.below(14);
        parts.map(|_| PARTS[random.below(PARTS.len())]).collect()
    }));
    let mut stopped = Vec::new();
    for text in texts {
        let wrap = [Wrap::Word, Wrap::WordOrGlyph, Wrap::Glyph, Wrap::None][random.below(4)];
        let width = random.below(200) as f32;
        let gone_through = catch_unwind(AssertUnwindSafe(|| {
            let mut buffer = Buffer::new(fonts, Metrics::new(12.0, 16.0));
            buffer.set_wrap(fonts, wrap);
            buffer.set_size(fonts, Some(width), Some(60.0));
            let attrs = Attrs::new().family(Family::Name("Inter"));
            buffer.set_text(fonts, &text, &attrs, Shaping::Advanced, None);
            buffer.shape_until_scroll(fonts, false);
            for _ in 0..4 {
                let x = random.below(220) as f32 - 10.0;
                let y = random.below(80) as f32 - 10.0;
                let _ = buffer.hit(x, y);
            }
            let line = random.below(buffer.lines.len());
            let words = buffer.lines[line].text();
            let mut index = random.below(words.len() + 1);
            while !words.is_char_boundary(index) {
                index -= 1;
            }
            let affinity = [Affinity::Before, Affinity::After][random.below(2)];
            let mut cursor = Cursor::new_with_affinity(line, index, affinity);
            let mut x = None;
            for _ in 0..12 {
                let motion = motions[random.below(motions.len())];
                if let Some(moved) = buffer.cursor_motion(fonts, cursor, x, motion) {
                    (cursor, x) = moved;
                }
                buffer.shape_until_cursor(fonts, cursor, false);
            }
        }));
        if gone_through.is_err() {
            stopped.push(format!("{wrap:?} in {width}: {text:?}"));
        }
    }
    drop(held);
    assert!(
        stopped.is_empty(),
        "{}\n{}",
        stopped.len(),
        stopped.join("\n")
    );
}

/// A click in a letter puts the caret at the letter's nearer end, in the two
/// that Arabic draws as one ("لا") too: each of them took the click for the
/// other.
#[test]
fn a_click_in_a_letter_lands_at_its_nearer_end() {
    // The app's fonts.
    let _ = Frames::in_software(WINDOW);
    let mut fonts = font_system().write().expect("the font system");
    let mut wrong = Vec::new();
    let mut drawn_as_one = 0;
    for text in [
        "السلام عليكم بالعالم لا",
        "Take لا 2 of الأول",
        "لا Home",
        "שיר לא 12 (שלי)",
        "Home one",
    ] {
        let laid = lay_out(fonts.raw(), &spec(text, None), Size::new(400.0, 40.0));
        let Some(run) = laid.buffer.layout_runs().next() else {
            panic!("{text}: no line");
        };
        for (at, letter) in text.grapheme_indices(true) {
            let shown_by = |glyph: &&LayoutGlyph| (glyph.start..glyph.end).contains(&at);
            let glyph = run.glyphs.iter().find(shown_by).expect("its glyph");
            let end = at + letter.len();
            drawn_as_one += usize::from(glyph.end > end);
            let [(left, right)] = letters::selected(text, run.glyphs, at..end)[..] else {
                panic!("{text}: {letter} is not in one place");
            };
            for (part, lands) in [(0.1, at), (0.4, at), (0.6, end), (0.9, end)] {
                let along = if glyph.level.is_rtl() {
                    1.0 - part
                } else {
                    part
                };
                let x = left + (right - left) * along;
                let cursor = laid.buffer.hit(x, SIZE / 2.0).expect("a place");
                if cursor.index != lands {
                    wrong.push(format!(
                        "{text}: {letter} at {part}, {cursor:?} for {lands}"
                    ));
                }
            }
        }
    }
    drop(fonts);
    // Whether two letters are drawn as one is up to the font, on a Mac its own.
    if !cfg!(target_os = "macos") {
        assert_eq!(drawn_as_one, 5, "letters drawn with the one after them");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What shows nothing: the marks and the isolates that say how to read.
const UNSEEN: [char; 10] = [
    '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2067}',
    '\u{2068}', '\u{2069}',
];

/// The letters each line of `laid` shows, from left to right: which letter
/// of the text each is, what it is, a letter of several characters or two
/// that are drawn as one by the first, and the font's shape it is drawn with
/// (a bracket's, or its mirror image). Spaces are left out.
fn shown_letters(laid: &Laid) -> Vec<Vec<(usize, char, u16)>> {
    let mut before = 0;
    let mut letters = Vec::new();
    for line in &laid.buffer.lines {
        let is_shown = |(_, c): &(usize, char)| !c.is_whitespace() && !UNSEEN.contains(c);
        let of_line: Vec<_> = line.text().char_indices().filter(is_shown).collect();
        letters.push((before, of_line.clone()));
        before += of_line.len();
    }
    let line = |run: LayoutRun<'_>| {
        let (before, of_line) = &letters[run.line_i];
        let glyph = |g: &LayoutGlyph| (g.x, g.start, g.glyph_id);
        let mut drawn: Vec<(f32, usize, u16)> = run.glyphs.iter().map(glyph).collect();
        drawn.sort_by(|a, b| a.0.total_cmp(&b.0));
        drawn.dedup_by_key(|(_, at, _)| *at);
        let letter = |(_, at, shape)| {
            let n = of_line.iter().position(|(start, _)| *start == at)?;
            Some((before + n, of_line[n].1, shape))
        };
        drawn.into_iter().filter_map(letter).collect()
    };
    laid.buffer.layout_runs().map(line).collect()
}

/// `content` as a text of the app is laid out, over `max_lines` lines.
fn spec(content: &str, max_lines: Option<usize>) -> Spec<'_> {
    Spec {
        content,
        size: SIZE,
        line_height: SIZE,
        font: font::REGULAR,
        align_x: Alignment::Default,
        wrapping: Wrapping::WordOrGlyph,
        letter_spacing: 0.0,
        tabular: false,
        max_lines,
    }
}

/// A text cut to a few lines shows each of them as the whole text does: a
/// line of a Hebrew note that began with a Latin word read from the left
/// once the note was cut, that word at the line's other end.
#[test]
fn the_lines_of_a_shortened_text_read_as_those_of_the_whole_do() {
    // The app's fonts.
    let _ = Frames::in_software(WINDOW);
    let mut fonts = font_system().write().expect("the font system");
    let mut wrong = Vec::new();
    let mut tried = 0;
    let mut texts = vec![
        "לשיר כאן בלחש ואז vibrato רחב עד סוף השורה, בלי belting, ולנשום לפני הבית השני 12",
        "غن هنا بهدوء ثم vibrato واسع حتى نهاية السطر بدون belting وتنفس قبل المقطع 12 الثاني",
        "Sing שיר אהבה softly, then אהבה ישנה louder, and breathe before the שיר again, slowly",
        "Verse, soft, then loud, then soft again and out, and once more from the start of it",
        "Sung: שיר אהבה, אהבה ישנה, ושוב שיר (12), וגשם, of ערב, and בעיר, 9, גדולה, more, still",
        "Kept “שיר 12 (גרסה 3) final, 4 אהבה (ישנה) take 7 וגשם של ערב 9 again” as it was",
        "“Take 2 של שיר 12 (גרסה 3) final, 4 אהבה (ישנה) take 7 וגשם” is kept, and “אהבה 5” too",
        // With marks of the user's own, which reach over several lines.
        "\u{202b}Verse שיר אהבה, 12\u{202c} then \u{2067}Bridge שיר (3) loud, 4 soft\u{2069} and out, 5 שיר",
        "\u{202b}\u{202a}Verse one, two and three\u{202c} אהבה, 12, ישנה, 4 גשם\u{202c} then, softer, out",
        "שורה אחת\nSinging שיר 12 and more of it here, over a few lines at least, שוב ושוב ושוב",
        // Two numbers with a dash, a comma or a bracket between.
        "תיבות 12 – 16 לשיר בעדינות, חזרה 0:45 - 1:10 בלי מיקרופון, אחר כך 10:30, 11:15 ועוד פעם",
        "(12) take של שיר, אחר כך (גרסה 3) – 4 / 5 ועוד [7], 8 (9) פעמיים עד סוף הבית השני",
        "طبقة 3 / 4 من الصوت (12) – 16 ثم العودة إلى البداية 0:45 - 1:10 مرة أخرى مع المجموعة",
    ]
    .into_iter()
    .map(|text| (text.to_string(), 3))
    .collect::<Vec<_>>();
    // And notes of any of these, each at a few widths.
    const PARTS: &str = "שיר אהבה גדולה שָׁלוֹם (גרסה גרסה) العالم مرحبا ١٢ ، 3) (3 12 3.5 10:30 50% $5 \
                         +3 -2 1/2 Love song (live) “Home” ABC-12 , . ? ! – … a [x] https://a.b/c?d=1";
    let parts: Vec<&str> = PARTS.split(' ').collect();
    let mut random = Random::new(12);
    texts.extend((0..250).map(|_| {
        let words = 0..4 + random.below(20);
        let words: Vec<&str> = words.map(|_| parts[random.below(parts.len())]).collect();
        (words.join(" "), 77)
    }));
    for (text, step) in texts {
        let text = with_names_isolated(text.as_str().into());
        for width in (110..420).step_by(step) {
            let room = Size::new(width as f32, 900.0);
            let whole = lay_out(fonts.raw(), &spec(&text, None), room);
            let widths = |laid: &Laid| -> Vec<f32> {
                laid.buffer.layout_runs().map(|run| run.line_w).collect()
            };
            let (whole, wide) = (shown_letters(&whole), widths(&whole));
            for most in 1..5 {
                if whole.len() <= most {
                    continue;
                }
                tried += 1;
                let laid = lay_out(fonts.raw(), &spec(&text, Some(most)), room);
                let says = laid.shown.as_deref().unwrap_or_default();
                let says_marks = says.contains(['\u{200e}', '\u{202d}', '\u{202e}']);
                // Nor does what tells a line how to read take room on it.
                let as_wide = widths(&laid)[..most - 1]
                    .iter()
                    .zip(&wide)
                    .all(|(cut, whole)| (cut - whole).abs() < 0.5);
                let mut cut = shown_letters(&laid);
                // Its last line ends in "…" where the whole text's goes on:
                // what both have on it, but for the letters beside the cut,
                // which join no other.
                let last = cut.pop().unwrap_or_default();
                let end = last.iter().map(|(n, ..)| *n).max().unwrap_or(0);
                let alike = |line: &[(usize, char, u16)]| -> Vec<(usize, char, u16)> {
                    let first = whole[most - 1].iter().map(|(n, ..)| *n);
                    let (from, to) = (first.clone().min(), first.max());
                    let kept = |n: usize| Some(n) >= from && Some(n) <= to && n + 2 < end;
                    line.iter().copied().filter(|(n, ..)| kept(*n)).collect()
                };
                if cut[..] != whole[..most - 1]
                    || alike(&last) != alike(&whole[most - 1])
                    || says_marks
                    || !as_wide
                {
                    wrong.push(format!("{most} lines in {width}: {says:?}"));
                }
            }
        }
    }
    drop(fonts);
    assert!(tried > 1000, "{tried} tried");
    assert!(
        wrong.is_empty(),
        "{} of {tried}\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Names with words, numbers and brackets of both directions.
const NAMES: [&str; 6] = [
    "שיר 12 (גרסה 3) final",
    "Take שיר 2",
    "12 שיר",
    "مرحبا 12, 3",
    "(אהבה) take",
    "Best “שיר 2” yet",
];

/// A name in a sentence reads as it does on its card: "12 שיר" in "Delete
/// “12 שיר”?" took the sentence's direction, and its words changed places.
#[test]
fn a_name_in_a_sentence_reads_as_it_does_alone() {
    let _ = Frames::in_software(WINDOW);
    let mut fonts = font_system().write().expect("the font system");
    let wide = Size::new(2_000.0, 900.0);
    let mut line = |content: &str| {
        let laid = lay_out(fonts.raw(), &spec(content, None), wide);
        let lines = shown_letters(&laid);
        assert_eq!(lines.len(), 1, "{content}");
        (
            lines[0].iter().map(|(_, c, _)| *c).collect::<String>(),
            laid.min_bounds.width,
        )
    };
    for name in NAMES {
        let (alone, width) = line(name);
        let other = "שיר";
        for (before, after) in [
            ("Delete “", "”?".to_string()),
            ("“", "”, Nov 1, 9:05 AM".to_string()),
            ("“", format!("”, “{other}”, “{name}” and 2 more")),
            ("Merge “", format!("” into “{other}”?")),
        ] {
            let sentence = format!("{before}{name}{after}");
            let drawn = with_names_isolated(sentence.as_str().into());
            assert_eq!(without_isolates(&drawn), sentence);
            let (says, _) = line(&drawn);
            let start = before.replace(' ', "");
            // The sentence reads from the left, the name after its quote.
            assert!(
                says.starts_with(&format!("{start}{alone}”")),
                "{sentence}: {says}"
            );
        }
        // And beside other words, without quotation marks.
        let (says, together) = line(&format!("{} · 3 takes", isolated(name)));
        assert_eq!(says, format!("{alone}·3takes"));
        // What sees to it takes no room.
        let (_, rest) = line(" · 3 takes");
        assert!(
            (together - width - rest).abs() < 0.5,
            "{name}: {together} for {width} + {rest}"
        );
    }
}

/// Only what the app says is seen to: what a user writes in letters read
/// from the right is shown as the field it is typed in shows it, and the
/// rest needs nothing.
#[test]
fn a_users_own_words_are_drawn_as_they_were_written() {
    for text in [
        "Delete “Take 2 (soft)”?",
        "She sang “la la",
        "לשיר “Take 2 שיר” בלחש",
        "“שיר” ואז",
        "שיר 12",
        "",
    ] {
        let drawn = with_names_isolated(text.into());
        assert!(matches!(drawn, std::borrow::Cow::Borrowed(_)), "{text}");
        assert_eq!(drawn, text);
    }
}

/// Every text of the app sees to the names in it, the one of a dialog's
/// title that cuts them too, and says what it was given: nothing that shows
/// nothing is found in it, or copied from it.
#[test]
fn each_way_to_write_a_sentence_shows_its_names_as_they_read_alone() {
    let sentence = "Delete “12 שיר take”?";
    let isolated = with_names_isolated(sentence.into()).into_owned();
    // iced's own text, given what is to be drawn, and the sentence as it is.
    let plain = |content: String| -> Element<'static, ()> {
        iced::widget::text(content)
            .size(SIZE)
            .line_height(1.0)
            .color(Color::WHITE)
            .into()
    };
    let studio = || studio_text(sentence).size(SIZE).color(Color::WHITE);
    let ways: [(&str, &dyn Fn() -> Element<'static, ()>); 4] = [
        ("text", &|| {
            text(sentence).size(SIZE).color(Color::WHITE).into()
        }),
        ("studio text", &|| studio().into()),
        ("cut at its end", &|| studio().ellipsis(2).into()),
        ("cut in its name", &|| studio().ellipsis_quoted(2).into()),
    ];
    for (renderer, mut frames) in windows() {
        let mut drawn = |view: &dyn Fn() -> Element<'static, ()>| {
            let now = Instant::now();
            frames.drawn(view, now, now);
            frames.pixels().to_vec()
        };
        let right = drawn(&|| plain(isolated.clone()));
        let wrong = drawn(&|| plain(sentence.to_string()));
        assert!(right != wrong, "{renderer}: the name’s words change places");
        for (way, view) in &ways {
            assert!(drawn(*view) == right, "{renderer}, {way}");
        }
    }
    // What a text says is what it was given.
    let mut ui = iced_test::simulator::<(), _, _>(studio().ellipsis(1));
    assert!(ui.find(sentence).is_ok());
}

/// A name too long for its question is cut in its middle, and what is left
/// of it reads as before.
#[test]
fn a_long_name_cut_in_a_question_still_reads_from_its_own_side() {
    let _ = Frames::in_software(WINDOW);
    let mut fonts = font_system().write().expect("the font system");
    let question = "Delete “שיר אהבה ארוך take 12 על הלילה, הים והעיר (גרסה 3) final”?";
    let drawn = with_names_isolated(question.into());
    // What sees to the name is not a letter of it that the cut could keep.
    assert_eq!(
        quoted(&drawn).map(|name| &drawn[name]),
        quoted(question).map(|name| &question[name])
    );
    let mut cut = Vec::new();
    for width in 160..360 {
        let room = Size::new(width as f32, 900.0);
        let laid = lay_out_quoted(fonts.raw(), &spec(&drawn, Some(1)), room);
        let says = without_isolates(laid.shown.as_deref().expect("cut"));
        let name = says
            .strip_prefix("Delete “")
            .and_then(|s| s.strip_suffix("”?"));
        let name = name.unwrap_or_else(|| panic!("{width}: {says}"));
        let letters = |content: &str| -> String {
            let laid = lay_out(fonts.raw(), &spec(content, None), Size::new(2_000.0, 900.0));
            shown_letters(&laid)[0].iter().map(|(_, c, _)| *c).collect()
        };
        let mut letters = letters;
        let alone = letters(name);
        let said: String = shown_letters(&laid)[0].iter().map(|(_, c, _)| *c).collect();
        assert_eq!(said, format!("Delete“{alone}”?"), "{width}");
        cut.push((width, says));
    }
    drop(fonts);
    // The text says so too, without what sees to it.
    for (width, says) in cut {
        let question = studio_text(question)
            .size(SIZE)
            .font(font::REGULAR)
            .width(width as f32)
            .ellipsis_quoted(1);
        let mut ui = iced_test::simulator::<(), _, _>(question);
        assert!(ui.find(says.as_str()).is_ok(), "{width}: {says}");
    }
}
