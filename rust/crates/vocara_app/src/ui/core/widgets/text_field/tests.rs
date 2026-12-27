//! The text fields' tests: Flutter's macOS caret (its place, size, color,
//! blink and layer), the right-click menu (the word it selects, the items it
//! offers, what they do, what closes it, how it looks and fades), the caret
//! margin a multi-line field wraps short by, and the read-only field.

use std::time::Duration;

use iced::advanced::clipboard::{self, Clipboard};
use iced::advanced::renderer::{self as core_renderer, Headless};
use iced::advanced::InputMethod;
use iced::event;
use iced::keyboard::{self, key::Named};
use iced::time::Instant;
use iced::widget::{button, column, container, text_input::Value, Space};
use iced::{
    mouse, window, Color, Element, Event, Length, Padding, Point, Rectangle, Renderer, Size,
};
use iced_test::runtime::user_interface::{self, UserInterface};

use super::caret;
use super::editor::{self, Action, Cursor, Edit, Position};
use super::input;
use super::toolbar::{self, Item};
use super::*;
use crate::ui::core::motion::Curve;
use crate::ui::core::theme::{self, app_theme, font, Studio, DEFAULT_TEXT_SIZE};
use crate::ui::core::widgets::animated::testing::{near, over, BACKGROUND};
use crate::ui::core::widgets::pan_zoom::testing::{set_event_time, tick, Sent, Trackpad};
use crate::ui::core::widgets::studio_text::testing::{laid, load_fonts, spec};
use iced_winit::gesture::Phase;

const MS: Duration = Duration::from_millis(1);

#[derive(Debug, Clone, PartialEq)]
enum Msg {
    Input(String),
    Edit(Action),
    Tap,
}

/// A clipboard of one text.
#[derive(Default)]
struct Board(Option<String>);

impl Clipboard for Board {
    fn read(&self, _kind: clipboard::Kind) -> Option<String> {
        self.0.clone()
    }

    fn write(&mut self, _kind: clipboard::Kind, contents: String) {
        self.0 = Some(contents);
    }
}

/// A window as the app runs it: the view rebuilt each frame into the last
/// frame's tree, events with the pointer where it is, a frame at the
/// test's time, the drawing read back; with a clipboard.
struct Window {
    renderer: Renderer,
    cache: user_interface::Cache,
    size: Size,
    /// Its scale factor: how many pixels a point is drawn on.
    scale: f32,
    cursor: Point,
    board: Board,
    pixels: Vec<u8>,
    /// When the last frame asked for the next.
    redraw: window::RedrawRequest,
    /// Where it asked for what an input method composes to be shown.
    composes: Option<Rectangle>,
}

impl Window {
    fn new(size: Size) -> Self {
        load_fonts();
        let renderer = iced_test::futures::futures::executor::block_on(
            <Renderer as Headless>::new(font::REGULAR, DEFAULT_TEXT_SIZE.into(), None),
        )
        .expect("a headless renderer");
        Self {
            renderer,
            cache: user_interface::Cache::default(),
            size,
            scale: 1.0,
            cursor: Point::new(-100.0, -100.0),
            board: Board::default(),
            pixels: Vec::new(),
            redraw: window::RedrawRequest::Wait,
            composes: None,
        }
    }

    /// Builds `view`, puts the pointer at `at`, feeds it `events` and a
    /// frame at `now`, and draws it: what it published, and whether the
    /// events were captured.
    fn run<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        at: Point,
        events: &[Event],
        now: Instant,
    ) -> (Vec<M>, Vec<event::Status>) {
        self.run_with(view, at, true, events, &[], now)
    }

    /// [`Window::run`] with the pointer already at `at`: no move is handed
    /// in before `events`, as when the pointer is still.
    fn run_in_place<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        at: Point,
        events: &[Event],
        now: Instant,
    ) -> (Vec<M>, Vec<event::Status>) {
        self.run_with(view, at, false, events, &[], now)
    }

    /// [`Window::run`] for wheel events with the gestures the run loop
    /// hands along (`pan_zoom::testing`), handled at `now`.
    fn run_sent<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        at: Point,
        sent: &[Sent],
        now: Instant,
    ) -> (Vec<M>, Vec<event::Status>) {
        let events: Vec<Event> = sent.iter().map(|(event, _)| event.clone()).collect();
        let wheels: Vec<_> = sent.iter().map(|(_, wheel)| *wheel).collect();
        set_event_time(Some(now));
        let ran = self.run_with(view, at, true, &events, &wheels, now);
        set_event_time(None);
        ran
    }

    fn run_with<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        at: Point,
        moved: bool,
        events: &[Event],
        wheels: &[Option<iced_winit::gesture::Wheel>],
        now: Instant,
    ) -> (Vec<M>, Vec<event::Status>) {
        self.cursor = at;
        let cursor = mouse::Cursor::Available(at);
        let mut ui = UserInterface::build(
            view,
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut messages = Vec::new();
        let mut all = Vec::new();
        if moved {
            all.push(Event::Mouse(mouse::Event::CursorMoved { position: at }));
        }
        all.extend_from_slice(events);
        let (renderer, board) = (&mut self.renderer, &mut self.board);
        // The events handled at `now`, a click counted from it: on the wall
        // clock, a double click came apart when the machine was busy.
        set_event_time(Some(now));
        let arrivals = iced_winit::gesture::arrivals(cursor, &all);
        let (_, statuses) = iced_winit::gesture::update_each(&all, wheels, &arrivals, |events| {
            let cursor = iced_winit::gesture::cursor(cursor);
            ui.update(events, cursor, renderer, board, &mut messages)
        });
        let (frame, _) = ui.update(
            &[Event::Window(window::Event::RedrawRequested(now))],
            cursor,
            &mut self.renderer,
            &mut self.board,
            &mut messages,
        );
        (self.redraw, self.composes) = match frame {
            user_interface::State::Updated {
                redraw_request,
                input_method,
                ..
            } => {
                let composes = match input_method {
                    InputMethod::Enabled { cursor, .. } => Some(cursor),
                    InputMethod::Disabled => None,
                };
                (redraw_request, composes)
            }
            user_interface::State::Outdated => (window::RedrawRequest::NextFrame, None),
        };
        ui.draw(
            &mut self.renderer,
            &app_theme(),
            &core_renderer::Style {
                text_color: Color::WHITE,
            },
            cursor,
        );
        self.pixels = self.renderer.screenshot(
            Size::new(
                (self.size.width * self.scale) as u32,
                (self.size.height * self.scale) as u32,
            ),
            self.scale,
            BACKGROUND,
        );
        self.cache = ui.into_cache();
        set_event_time(None);
        (messages, statuses[usize::from(moved)..].to_vec())
    }

    /// The color drawn at pixel `(x, y)`.
    fn pixel(&self, x: u32, y: u32) -> Color {
        let i = ((y * (self.size.width * self.scale) as u32 + x) * 4) as usize;
        let p = &self.pixels[i..i + 4];
        Color::from_rgba8(p[0], p[1], p[2], f32::from(p[3]) / 255.0)
    }
}

fn press(button: mouse::Button) -> Event {
    Event::Mouse(mouse::Event::ButtonPressed(button))
}

fn release(button: mouse::Button) -> Event {
    Event::Mouse(mouse::Event::ButtonReleased(button))
}

/// A primary click.
fn click() -> [Event; 2] {
    [press(mouse::Button::Left), release(mouse::Button::Left)]
}

/// A right-click.
fn right_click() -> [Event; 2] {
    [press(mouse::Button::Right), release(mouse::Button::Right)]
}

fn escape() -> Event {
    iced_test::simulator::press_key(keyboard::Key::Named(Named::Escape), None)
}

/// The width of `text` at 14 px in Inter, as the fields lay it out.
fn width(text: &str) -> f32 {
    laid(&spec(text, 14.0, font::REGULAR), f32::INFINITY)
        .min_bounds
        .width
}

/// Where the fields' text starts and its line is: a field at (20, 20) with
/// the studio inset (10 across, 6 down) and 14 px lines.
const TEXT_X: f32 = 30.0;
const LINE_TOP: f32 = 26.0;
const LINE: f32 = 14.0;
const MIDDLE: f32 = LINE_TOP + LINE / 2.0;

/// A single-line studio field holding `value`, at (20, 20), 260 wide.
fn field(value: &str) -> Element<'_, Msg> {
    container(
        text_input("", value)
            .on_input(Msg::Input)
            .size(14)
            .line_height(1.0)
            .padding(theme::FIELD_PADDING)
            .caret_color(Studio::ACCENT)
            .style(theme::studio_input),
    )
    .width(280)
    .padding(Padding {
        top: 20.0,
        left: 20.0,
        ..Padding::ZERO
    })
    .into()
}

fn window() -> Window {
    Window::new(Size::new(400.0, 200.0))
}

/// The point to click on an item of a menu of `count` items opened by a
/// right-click at `anchor` in `window`.
fn item_point(anchor: Point, count: usize, index: usize, window: Size) -> Point {
    let at = toolbar::place(anchor, toolbar::size(count), window);
    Point::new(
        at.x + toolbar::PADDING + 20.0,
        at.y + toolbar::PADDING + (index as f32 + 0.5) * toolbar::item_height(),
    )
}

// ------------------------------------------------------------------ caret

#[test]
fn the_caret_is_two_pixels_wide_a_pixel_taller_each_way_and_after_the_last_letter() {
    for scale in [1.0, 2.0] {
        caret::set_scale_factor(scale);
        // Centred on the edge between two letters, and before the first.
        let r = caret::rect(10.0, 40.0, 0.0, 14.0, 100.0);
        assert_eq!((r.x, r.y, r.width, r.height), (9.0, -1.0, 2.0, 16.0));
        assert_eq!(caret::rect(0.0, 40.0, 0.0, 14.0, 100.0).x, -1.0);
        assert_eq!(caret::rect(0.0, 0.0, 0.0, 14.0, 100.0).x, -1.0);
        // From the last letter's edge on, after it.
        assert_eq!(caret::rect(40.0, 40.0, 0.0, 14.0, 100.0).x, 40.0);
        // Never right of the text's box less the caret's room.
        assert_eq!(caret::rect(120.0, 40.0, 0.0, 14.0, 100.0).x, 100.0);
    }
    caret::set_scale_factor(1.0);
}

/// The place after a text's last letter, summed letter by letter, comes out
/// up to 0.0002 px short of the line's width, summed word by word, in about
/// half of the texts of some words at 12 px: the caret took that place for
/// one between two letters, and covered a pixel of the last one. At the end
/// of a text it starts at the edge, whatever the text, at each size a field
/// is set in.
#[test]
fn the_caret_starts_at_the_end_of_any_text() {
    fn placed<'a>(field: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
        container(field)
            .width(660)
            .padding(Padding {
                top: 20.0,
                left: 20.0,
                ..Padding::ZERO
            })
            .into()
    }
    let one_line = |text: &str, size: f32| {
        placed(
            text_input("", text)
                .on_input(Msg::Input)
                .size(size)
                .line_height(1.0)
                .padding(theme::FIELD_PADDING)
                .caret_color(Studio::ACCENT),
        )
    };
    fn lines(content: &Content, size: f32) -> Element<'_, Msg> {
        placed(
            text_editor(content)
                .on_action(Msg::Edit)
                .size(size)
                .line_height(1.0)
                .padding(theme::FIELD_PADDING)
                .caret_color(Studio::ACCENT),
        )
    }
    let modifiers = |held| Event::Keyboard(keyboard::Event::ModifiersChanged(held));
    let to_the_end = [
        modifiers(keyboard::Modifiers::COMMAND),
        key(Named::ArrowDown),
        key(Named::ArrowRight),
        modifiers(keyboard::Modifiers::default()),
    ];
    // On half pixels, a caret 1 px left of the edge is two of them off.
    caret::set_scale_factor(2.0);
    let mut wrong = Vec::new();
    for size in [12.0, 13.0, 14.0] {
        for text in [
            "drill",
            "Take 12 copy",
            "Until all is still",
            "Hold the last note until all is still",
            "Lead vocal, second verse, warmer and closer to the mic",
            "Keep the jaw loose, let the breath go first, then the tone, and count to four",
        ] {
            for multi_line in [false, true] {
                let mut window = Window::new(Size::new(700.0, 80.0));
                window.scale = 2.0;
                let mut content = Content::with_text(text);
                let t0 = tick();
                let at = Point::new(TEXT_X + 5.0, MIDDLE);
                let mut frame = |window: &mut Window, events: &[Event], now: Instant| {
                    if multi_line {
                        for message in window.run(lines(&content, size), at, events, now).0 {
                            if let Msg::Edit(action) = message {
                                content.perform(action);
                            }
                        }
                    } else {
                        window.run(one_line(text, size), at, events, now);
                    }
                };
                frame(&mut window, &click(), t0);
                frame(&mut window, &to_the_end, t0 + 1000 * MS);
                // The first of its pixels, on a row through the line.
                let row = |window: &Window| -> Vec<Color> {
                    let y = (MIDDLE * 2.0) as u32;
                    (0..1400).map(|x| window.pixel(x, y)).collect()
                };
                frame(&mut window, &[], t0 + 1100 * MS);
                let shown = row(&window);
                frame(&mut window, &[], t0 + 1600 * MS);
                let hidden = row(&window);
                let caret = (0..1400).find(|&x| shown[x] != hidden[x]).expect("a caret");
                let end = laid(&spec(text, size, font::REGULAR), f32::INFINITY)
                    .min_bounds
                    .width;
                // On the whole pixel nearest to it: either one from a half.
                if (caret as f32 - (TEXT_X + end) * 2.0).abs() > 0.51 {
                    wrong.push((text, size, multi_line));
                }
            }
        }
    }
    caret::set_scale_factor(1.0);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Two device pixels left of the glyph edge, the caret at the end of
/// "drill" covered all of its last "l" at 1x, and the text read "dril"; at
/// the start of "lamp" it covered the "l" at 1x and 2x. A field, and a
/// multi-line one's two lines, with the caret at every place in them: what
/// it covers is never much more than half of an "l" (a 2 px caret on whole
/// pixels is up to half a pixel off the 2 px between two of them), and
/// after the last letter of a line nothing at all.
#[test]
fn the_caret_covers_no_letter_beside_it() {
    // How much is drawn at a pixel, 0 to 1.
    let ink = |c: Color| (c.r + c.g + c.b) / 3.0;
    let at = Point::new(TEXT_X + 60.0, MIDDLE);
    let home = || {
        let mut start = vec![Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::COMMAND,
        ))];
        start.extend([key(Named::ArrowUp), key(Named::ArrowLeft)]);
        start.push(Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::default(),
        )));
        start
    };
    for scale in [1.0, 2.0] {
        caret::set_scale_factor(scale);
        // The ink under the caret, over an "l"'s, at every place in `text`.
        let covered = |text: &str, multi_line: bool| -> Vec<f32> {
            let mut window = window();
            window.scale = scale;
            let mut content = Content::with_text(text);
            let t0 = tick();
            let mut frame = |window: &mut Window, events: &[Event], now: Instant| {
                if multi_line {
                    for message in window.run(prose(&content, false), at, events, now).0 {
                        if let Msg::Edit(action) = message {
                            content.perform(action);
                        }
                    }
                } else {
                    window.run(field(text), at, events, now);
                }
            };
            frame(&mut window, &click(), t0);
            frame(&mut window, &home(), t0 + 1000 * MS);
            let (w, h) = ((300.0 * scale) as u32, (LINE_TOP + 3.0 * LINE) * scale);
            let shot = |window: &Window| -> Vec<Color> {
                (((LINE_TOP - 2.0) * scale) as u32..h as u32)
                    .flat_map(|y| (((TEXT_X - 5.0) * scale) as u32..w).map(move |x| (x, y)))
                    .map(|(x, y)| window.pixel(x, y))
                    .collect()
            };
            (0..=text.chars().count() as u32)
                .map(|place| {
                    let now = t0 + (2000 + place * 2000) * MS;
                    if place > 0 {
                        frame(&mut window, &[key(Named::ArrowRight)], now);
                    }
                    // Shown, then hidden by its blink.
                    let now = now + 1000 * MS;
                    frame(&mut window, &[], now);
                    let shown = shot(&window);
                    frame(&mut window, &[], now + 500 * MS);
                    let hidden = shot(&window);
                    let under: Vec<f32> = shown
                        .iter()
                        .zip(&hidden)
                        .filter(|(shown, hidden)| shown != hidden)
                        .map(|(_, hidden)| ink(*hidden))
                        .collect();
                    assert!(!under.is_empty(), "{text:?} at {place}: no caret");
                    // Over the field's fill, which the caret's ends, taller
                    // than any letter, always cover.
                    let fill = under.iter().copied().fold(f32::INFINITY, f32::min);
                    // An "l": its stem about 1.1 points wide, 10 tall.
                    under.iter().map(|ink| ink - fill).sum::<f32>() / (scale * scale * 1.1 * 10.0)
                })
                .collect()
        };
        for (text, multi_line) in [("drill", false), ("lamp ill", false), ("drill\nlill", true)] {
            let covered = covered(text, multi_line);
            for (place, covered) in covered.iter().enumerate() {
                let last = matches!(text.chars().nth(place), None | Some('\n'));
                let most = if last { 0.02 } else { 0.6 };
                assert!(
                    *covered <= most,
                    "{covered} of an l in {text:?} at {place}, {scale}x, multi-line {multi_line}"
                );
            }
        }
    }
    caret::set_scale_factor(1.0);
}

#[test]
fn a_focused_field_draws_flutters_caret_over_its_text_and_blinks_it() {
    let mut window = window();
    let start = Instant::now();
    // A click puts the caret at the start of an empty field, centred on it.
    window.run(field(""), Point::new(150.0, MIDDLE), &click(), start);
    let t0 = Instant::now();
    window.run(field(""), Point::new(150.0, MIDDLE), &[], t0 + 100 * MS);
    let (x, top) = (TEXT_X as u32 - 1, LINE_TOP as u32);
    // Two pixels of the accent, from a pixel above the line to a pixel
    // below it, round at the ends.
    for y in top + 1..top + LINE as u32 - 1 {
        assert!(near(window.pixel(x, y), Studio::ACCENT), "({x}, {y})");
        assert!(
            near(window.pixel(x + 1, y), Studio::ACCENT),
            "({}, {y})",
            x + 1
        );
    }
    assert!(near(window.pixel(x + 2, top + 7), BACKGROUND));
    assert!(near(window.pixel(x - 1, top + 7), BACKGROUND));
    let cap = window.pixel(x, top - 1);
    assert!(
        cap.r > 0.05 && !near(cap, Studio::ACCENT),
        "a rounded cap above the line: {cap:?}"
    );
    assert!(near(window.pixel(x, top - 2), BACKGROUND));
    assert!(near(window.pixel(x, top + LINE as u32 + 1), BACKGROUND));
    // Hidden for the next 500 ms, shown again after them.
    window.run(field(""), Point::new(150.0, MIDDLE), &[], t0 + 600 * MS);
    assert!(near(window.pixel(x, top + 7), BACKGROUND));
    window.run(field(""), Point::new(150.0, MIDDLE), &[], t0 + 1100 * MS);
    assert!(near(window.pixel(x, top + 7), Studio::ACCENT));
}

/// A caret's blink restarts, shown, when its click or key is handled, on
/// the events' clock (`caret::blink_from`), in a one-line and a multi-line
/// field. Restarted at the wall clock's time instead, a frame a test drew
/// at the time it handed its key in found the caret in its hidden half
/// whenever a busy machine had taken 500 ms since, and two tests failed
/// now and then.
#[test]
fn a_carets_blink_restarts_when_its_click_or_key_is_handled() {
    caret::set_scale_factor(1.0);
    let shown = |window: &Window| {
        (TEXT_X as u32..(TEXT_X + 100.0) as u32)
            .any(|x| near(window.pixel(x, MIDDLE as u32), Studio::ACCENT))
    };
    let at = Point::new(TEXT_X + 60.0, MIDDLE);
    let t0 = Instant::now();
    let mut one = window();
    one.run(field("abc"), at, &click(), t0);
    assert!(shown(&one), "clicked");
    one.run(field("abc"), at, &[], t0 + 600 * MS);
    assert!(!shown(&one), "its hidden half");
    one.run(field("abc"), at, &[key(Named::ArrowLeft)], t0 + 5000 * MS);
    assert!(shown(&one), "a key: shown afresh");
    one.run(field("abc"), at, &[], t0 + 5600 * MS);
    assert!(!shown(&one), "hidden after 500 ms");
    one.run(field("abc"), at, &[], t0 + 6000 * MS);
    assert!(shown(&one), "and shown again");

    let mut content = Content::with_text("abc");
    let mut many = window();
    let mut run = |events: &[Event], ms: u32| {
        let (messages, _) = many.run(prose(&content, false), at, events, t0 + ms * MS);
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        shown(&many)
    };
    assert!(run(&click(), 0), "clicked, multi-line");
    assert!(!run(&[], 600), "its hidden half, multi-line");
    assert!(run(&[key(Named::ArrowLeft)], 5000), "a key, multi-line");
    assert!(!run(&[], 5600), "hidden after 500 ms, multi-line");
    assert!(run(&[], 6000), "and shown again, multi-line");
}

#[test]
fn the_caret_sits_on_the_glyph_edge_over_the_glyphs() {
    caret::set_scale_factor(1.0);
    let mut window = window();
    // Between the two W's, whose diagonals reach the edge between them.
    let edge = TEXT_X + width("W");
    window.run(field("WW"), Point::new(edge, MIDDLE), &click(), tick());
    window.run(field("WW"), Point::new(edge, MIDDLE), &[], tick());
    let left = (edge - 1.0).round() as u32;
    for y in LINE_TOP as u32 + 1..(LINE_TOP + LINE) as u32 - 1 {
        // Painted over the text (`paintCursorAboveText`): the accent,
        // whatever the glyphs drew there.
        assert!(near(window.pixel(left, y), Studio::ACCENT), "({left}, {y})");
        assert!(
            near(window.pixel(left + 1, y), Studio::ACCENT),
            "({}, {y})",
            left + 1
        );
    }
}

#[test]
fn a_selection_shows_no_caret_and_an_unfocused_window_none_either() {
    let mut window = window();
    let at = Point::new(TEXT_X + 2.0, MIDDLE);
    window.run(field("alpha"), at, &click(), tick());
    // Select all: no caret.
    window.run(
        field("alpha"),
        at,
        &[
            Event::Keyboard(keyboard::Event::ModifiersChanged(
                keyboard::Modifiers::COMMAND,
            )),
            iced_test::simulator::press_key(keyboard::Key::Character("a".into()), None),
            Event::Keyboard(keyboard::Event::ModifiersChanged(
                keyboard::Modifiers::default(),
            )),
        ],
        tick(),
    );
    let x = TEXT_X as u32;
    assert!(!near(window.pixel(x, LINE_TOP as u32 + 7), Studio::ACCENT));
    // The caret back at the start (a click left of the text, far enough
    // from the last not to be a double click), then the window loses
    // focus: no caret.
    let at = Point::new(TEXT_X, MIDDLE + 7.0);
    window.run(field("alpha"), at, &click(), tick());
    window.run(field("alpha"), at, &[], tick());
    let caret_x = TEXT_X as u32;
    assert!(near(
        window.pixel(caret_x, LINE_TOP as u32 + 7),
        Studio::ACCENT
    ));
    window.run(
        field("alpha"),
        at,
        &[Event::Window(window::Event::Unfocused)],
        tick(),
    );
    assert!(!near(
        window.pixel(caret_x, LINE_TOP as u32 + 7),
        Studio::ACCENT
    ));
}

/// The arrow key `named` pressed so many `times`, with or without ⇧ held.
fn arrows(named: Named, times: usize, shift: bool) -> Vec<Event> {
    let held = |modifiers| Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers));
    let mut events = Vec::new();
    if shift {
        events.push(held(keyboard::Modifiers::SHIFT));
    }
    events.extend((0..times).map(|_| key(named)));
    if shift {
        events.push(held(keyboard::Modifiers::default()));
    }
    events
}

// The caret of a Hebrew name stood on the right of the letter it had
// passed, and ← moved it to the right.
#[test]
fn the_caret_in_a_name_read_from_the_right_stands_where_the_next_letter_goes() {
    caret::set_scale_factor(1.0);
    let at = Point::new(TEXT_X + 150.0, MIDDLE);
    // Where the caret is after `places` ← or → from the start, and what a
    // letter typed there makes of the text.
    let after = |text: &str, arrow: Named, places: usize| {
        let mut window = window();
        window.run(field(text), at, &click(), tick());
        let mut keys = vec![key(Named::ArrowUp)];
        keys.extend(arrows(arrow, places, false));
        window.run(field(text), at, &keys, tick());
        window.run(field(text), at, &[], tick());
        let x = (0..300)
            .find(|x| near(window.pixel(*x, MIDDLE as u32), Studio::ACCENT))
            .expect("a caret");
        let typed = input_of(window.run(field(text), at, &[typed("x")], tick()).0);
        (x as f32 - TEXT_X, typed.expect("typed"))
    };
    let close = |x: f32, edge: f32| (x + caret::WIDTH / 2.0 - edge).abs() <= 1.5;
    let hebrew = "שיר יפה";
    let line = width(hebrew);
    for places in 0..=hebrew.chars().count() {
        let before: String = hebrew.chars().take(places).collect();
        let rest: String = hebrew.chars().skip(places).collect();
        let (x, typed) = after(hebrew, Named::ArrowLeft, places);
        assert_eq!(typed, format!("{before}x{rest}"));
        let edge = line - width(&before);
        assert!(close(x, edge), "after {places}: {x} for {edge}");
    }
    // Hebrew in a name read from the left: past its first letter, the caret
    // is on that letter's left; past its last, where the name goes on, as in
    // Chrome.
    let mixed = "Take שיר ok";
    let (take, word) = (width("Take "), width("שיר"));
    for (places, edge) in [
        (0, 0.0),
        (5, take),
        (6, take + word - width("ש")),
        (8, take + word),
        (9, take + word + width(" ")),
        (11, width(mixed)),
    ] {
        let (x, _) = after(mixed, Named::ArrowRight, places);
        assert!(close(x, edge), "{mixed}, after {places}: {x} for {edge}");
    }
}

// A Hebrew name selected, as a rename's dialog opens on it, looked like one
// that was not.
#[test]
fn letters_selected_in_a_name_read_from_the_right_are_shown_selected() {
    let at = Point::new(TEXT_X + 150.0, MIDDLE);
    // The stretches of the line drawn as selected, with the letters `from`
    // up to `to` selected.
    let shown = |text: &str, forward: Named, from: usize, to: usize| -> Vec<(f32, f32)> {
        let mut window = window();
        window.run(field(text), at, &click(), tick());
        let mut keys = vec![key(Named::ArrowUp)];
        keys.extend(arrows(forward, from, false));
        keys.extend(arrows(forward, to - from, true));
        window.run(field(text), at, &keys, tick());
        window.run(field(text), at, &[], tick());
        // Along the line's last row, under the letters.
        let row = (LINE_TOP + LINE) as u32 - 1;
        let empty = window.pixel(TEXT_X as u32 + 200, row);
        let mut found: Vec<(f32, f32)> = Vec::new();
        for x in TEXT_X as u32 - 5..TEXT_X as u32 + 200 {
            if window.pixel(x, row) == empty {
                continue;
            }
            let x = x as f32 - TEXT_X;
            match found.last_mut().filter(|last| last.1 == x) {
                Some(last) => last.1 = x + 1.0,
                None => found.push((x, x + 1.0)),
            }
        }
        found
    };
    let hebrew = "שיר יפה";
    let line = width(hebrew);
    let mixed = "Take שיר ok";
    let (take, word) = (width("Take "), width("שיר"));
    let first = width("ש");
    for (text, forward, from, to, stretches) in [
        (hebrew, Named::ArrowLeft, 0, 7, vec![(0.0, line)]),
        (
            hebrew,
            Named::ArrowLeft,
            0,
            3,
            vec![(line - width("שיר"), line)],
        ),
        (mixed, Named::ArrowRight, 0, 11, vec![(0.0, width(mixed))]),
        (
            mixed,
            Named::ArrowRight,
            2,
            6,
            vec![(width("Ta"), take), (take + word - first, take + word)],
        ),
    ] {
        let found = shown(text, forward, from, to);
        assert_eq!(
            found.len(),
            stretches.len(),
            "{text} {from}..{to}: {found:?}"
        );
        for (found, right) in found.iter().zip(&stretches) {
            assert!(
                (found.0 - right.0).abs() <= 1.0 && (found.1 - right.1).abs() <= 1.0,
                "{text} {from}..{to}: {found:?} for {right:?}"
            );
        }
    }
}

/// Lines of a field of several: read from the right, which start at the
/// field's right end, from the left, and with words of the other direction.
const BOTH_WAYS: [&str; 5] = ["Home one", "שיר יפה", "Home שיר ok", "12 שיר ok", "שיר ok"];

/// The edge each letter of the line `line` of [`BOTH_WAYS`] starts at and
/// the one it ends at, from the text's left end: its left one, for one read
/// from the right.
fn both_ways_letters(line: usize) -> Vec<(f32, f32)> {
    // `word`'s letters from `start` on, to its right or to its left.
    let word = |start: f32, word: &str, way: f32| -> Vec<(f32, f32)> {
        let end = |n: usize| start + way * width(&word.chars().take(n).collect::<String>());
        let count = word.chars().count();
        (0..count).map(|n| (end(n), end(n + 1))).collect()
    };
    let (right, left) = (1.0, -1.0);
    let from = BOX - caret::MARGIN;
    let (space, ok) = (width(" "), width("ok"));
    let (song, twelve) = (width("שיר"), width("12"));
    let name = width("Home ");
    match line {
        0 => word(0.0, "Home one", right),
        1 => word(from, "שיר יפה", left),
        2 => [
            word(0.0, "Home ", right),
            word(name + song, "שיר", left),
            word(name + song, " ok", right),
        ]
        .concat(),
        3 => [
            word(from - twelve, "12", right),
            word(from - twelve, " שיר ", left),
            word(from - twelve - 2.0 * space - song - ok, "ok", right),
        ]
        .concat(),
        _ => [
            word(from, "שיר ", left),
            word(from - song - space - ok, "ok", right),
        ]
        .concat(),
    }
}

/// The columns, in letters, of the line `line` of [`BOTH_WAYS`] as a
/// position in the text.
fn both_ways_position(line: usize, letters: usize) -> Position {
    let before = BOTH_WAYS[line].chars().take(letters);
    Position {
        line,
        column: before.map(char::len_utf8).sum(),
    }
}

/// Checks that the caret in a field of several lines holding [`BOTH_WAYS`]
/// is drawn once, `letters` letters into the line `line`, where Chrome draws
/// it: beside the letter that reads as the line does, the one before it if
/// both do, and at the line's start and end there.
fn assert_caret_after(window: &Window, line: usize, letters: usize, why: &str) {
    let placed = both_ways_letters(line);
    let from_the_right = ![0, 2].contains(&line);
    let as_the_line = |letter: &&(f32, f32)| (letter.1 < letter.0) == from_the_right;
    let ends = |letter: &(f32, f32)| [letter.0, letter.1];
    let right_end = placed.iter().flat_map(ends).fold(0.0, f32::max);
    let left_end = placed.iter().flat_map(ends).fold(BOX, f32::min);
    let edge = if letters == 0 || letters == placed.len() {
        if from_the_right == (letters == 0) {
            right_end
        } else {
            left_end
        }
    } else {
        let (before, after) = (&placed[letters - 1], &placed[letters]);
        let after = Some(after).filter(|after| as_the_line(after) && !as_the_line(&before));
        after.map_or(before.1, |after| after.0)
    };
    let y = (LINE_TOP + LINE * line as f32 + LINE / 2.0) as u32;
    let drawn = drawn_along(window, y, |pixel| near(pixel, Studio::ACCENT));
    let text = BOTH_WAYS[line];
    let [(from, to)] = drawn[..] else {
        panic!("{text}, after {letters}, {why}: {drawn:?}");
    };
    // On the edge, to its nearest pixel; from it on after the letter at the
    // line's right end.
    let middle = if edge > right_end - 0.1 {
        edge + caret::WIDTH / 2.0
    } else {
        edge
    };
    assert!(
        ((from + to) / 2.0 - middle).abs() <= 0.6,
        "{text}, after {letters}, {why}: {drawn:?} for {edge}"
    );
}

/// The stretches of the row of pixels `y` that `is` holds for, from the left
/// end of the text of a field of several lines, a little past its ends.
fn drawn_along(window: &Window, y: u32, is: impl Fn(Color) -> bool) -> Vec<(f32, f32)> {
    let mut found: Vec<(f32, f32)> = Vec::new();
    for x in TEXT_X as u32 - 5..(TEXT_X + BOX) as u32 + 5 {
        if !is(window.pixel(x, y)) {
            continue;
        }
        let x = x as f32 - TEXT_X;
        match found.last_mut().filter(|last| last.1 == x) {
            Some(last) => last.1 = x + 1.0,
            None => found.push((x, x + 1.0)),
        }
    }
    found
}

/// Checks that the letters `from` up to `to` of the line `line` of
/// [`BOTH_WAYS`] are drawn as selected, and no other of that line.
fn assert_selected(window: &Window, line: usize, from: usize, to: usize, why: &str) {
    let mut right: Vec<(f32, f32)> = both_ways_letters(line)[from..to]
        .iter()
        .map(|(start, end)| (start.min(*end), start.max(*end)))
        .collect();
    right.sort_by(|a, b| a.0.total_cmp(&b.0));
    right.dedup_by(|next, last| {
        let touches = next.0 <= last.1 + 0.1;
        if touches {
            last.1 = last.1.max(next.1);
        }
        touches
    });
    // Along the line's last row, under the letters.
    let y = (LINE_TOP + LINE * (line + 1) as f32) as u32 - 1;
    let empty = window.pixel(TEXT_X as u32 + 120, y);
    let drawn = drawn_along(window, y, |pixel| pixel != empty);
    let alike = drawn.len() == right.len()
        && drawn.iter().zip(&right).all(|(drawn, right)| {
            (drawn.0 - right.0).abs() <= 1.0 && (drawn.1 - right.1).abs() <= 1.0
        });
    let text = BOTH_WAYS[line];
    assert!(
        alike,
        "{text}, {from} to {to}, {why}: {drawn:?} for {right:?}"
    );
}

/// A field of several lines holding [`BOTH_WAYS`], its focus taken.
fn both_ways() -> (Window, Content) {
    caret::set_scale_factor(1.0);
    let mut content = Content::with_text(&BOTH_WAYS.join("\n"));
    let mut window = window();
    let at = Point::new(TEXT_X + 5.0, MIDDLE);
    edit_prose(&mut window, &mut content, at, &click());
    (window, content)
}

/// The row a field of several lines draws its caret on, once, and the
/// caret's left edge from the left end of the text.
fn caret_of(window: &Window, why: &dyn std::fmt::Debug) -> (usize, f32) {
    let rows: Vec<f32> = (0..11).map(|row| LINE * (row as f32 + 0.5)).collect();
    caret_in(window, &rows, why)
}

/// [`caret_of`], with the middle of each of its rows from the top of the
/// text ([`middles`]).
fn caret_in(window: &Window, rows: &[f32], why: &dyn std::fmt::Debug) -> (usize, f32) {
    let drawn: Vec<(usize, f32)> = rows
        .iter()
        .enumerate()
        .flat_map(|(row, middle)| {
            let y = (LINE_TOP + middle) as u32;
            let drawn = drawn_along(window, y, |pixel| near(pixel, Studio::ACCENT));
            drawn.into_iter().map(move |(left, _)| (row, left))
        })
        .collect();
    let [caret] = drawn[..] else {
        panic!("{why:?}: {drawn:?}");
    };
    caret
}

/// Hands `events` to a field of several lines, performs what it asks for,
/// and draws it: each time a second on from the last, two halves of the
/// caret's blink, so that it is shown.
fn edit_prose(window: &mut Window, content: &mut Content, at: Point, events: &[Event]) {
    for _ in 0..9 {
        tick();
    }
    let now = tick();
    let (messages, _) = window.run(prose(content, false), at, events, now);
    for message in messages {
        if let Msg::Edit(action) = message {
            content.perform(action);
        }
    }
    window.run(prose(content, false), at, &[], now);
}

// In the lyrics as text, the caret of an Arabic or a Hebrew line stood at
// the left end of the field, whose right end the line is at. Before "12" at
// the start of such a line there was no place for it, and iced panicked.
#[test]
fn the_caret_of_a_field_of_several_lines_stands_at_the_letters_read_from_the_right() {
    let (mut window, mut content) = both_ways();
    for (line, text) in BOTH_WAYS.iter().enumerate() {
        for letters in 0..=text.chars().count() {
            content.move_to(Cursor {
                position: both_ways_position(line, letters),
                selection: None,
            });
            edit_prose(&mut window, &mut content, Point::ORIGIN, &[]);
            assert_caret_after(&window, line, letters, "put there");
        }
        // Come to its end by ← from the start of the next line.
        let mut before = Content::with_text(&format!("{}\nx", BOTH_WAYS[..=line].join("\n")));
        before.perform(Action::Move(editor::Motion::DocumentEnd));
        before.perform(Action::Move(editor::Motion::Left));
        before.perform(Action::Move(editor::Motion::Left));
        edit_prose(&mut window, &mut before, Point::ORIGIN, &[]);
        assert_caret_after(&window, line, text.chars().count(), "from the next line");
    }
}

/// The key `named` pressed, with ⇧ held or not.
fn with_shift(named: Named, shift: bool) -> Vec<Event> {
    let mut pressed = key(named);
    if let Event::Keyboard(keyboard::Event::KeyPressed { modifiers, .. }) = &mut pressed {
        modifiers.set(keyboard::Modifiers::SHIFT, shift);
    }
    vec![pressed]
}

// ↘ (End) in "Hello שיר" went into the last word, and what was typed there
// stood inside it; ↖ (Home) in "12 שיר" went after the "1". A click past
// either end of the line did the same.
#[test]
fn the_ends_of_a_line_with_words_of_both_directions_are_its_first_and_its_last_letter() {
    let (mut window, mut content) = both_ways();
    let whole = |line: usize| BOTH_WAYS[line];
    for line in 0..BOTH_WAYS.len() {
        let y = LINE_TOP + LINE * line as f32 + LINE / 2.0;
        let count = whole(line).chars().count();
        let (start, end) = (both_ways_position(line, 0), both_ways_position(line, count));
        let letters = both_ways_letters(line);
        let right = letters.iter().fold(0.0, |x: f32, l| x.max(l.0).max(l.1));
        let left = letters.iter().fold(BOX, |x: f32, l| x.min(l.0).min(l.1));
        let from_the_right = right > BOX / 2.0;
        // Past the line's left end and past its right one, in the field.
        let past = [left - 3.0, right + 2.0].map(|x| Point::new(TEXT_X + x, y));
        let [past_the_start, past_the_end] = if from_the_right {
            [past[1], past[0]]
        } else {
            past
        };
        let middle = Point::new(TEXT_X + (left + right) / 2.0, y);
        let clicked = |window: &mut Window, content: &mut Content, at| {
            edit_prose(window, content, at, &click());
            content.cursor()
        };
        let at = |position| Cursor {
            position,
            selection: None,
        };
        let name = whole(line);
        assert_eq!(
            clicked(&mut window, &mut content, past_the_end),
            at(end),
            "{name}"
        );
        assert_eq!(
            clicked(&mut window, &mut content, past_the_start),
            at(start),
            "{name}"
        );
        // Drawn at that end of the line, not by its last letter, which in
        // "Home שיר" is at its middle.
        let (starts, ends) = if from_the_right {
            (right, left)
        } else {
            (left, right)
        };
        for (key, to, edge) in [(Named::End, end, ends), (Named::Home, start, starts)] {
            clicked(&mut window, &mut content, middle);
            let from = content.cursor().position;
            let nowhere = Point::ORIGIN;
            edit_prose(&mut window, &mut content, nowhere, &with_shift(key, true));
            let selected = Cursor {
                position: to,
                selection: Some(from),
            };
            assert_eq!(content.cursor(), selected, "{name}: ⇧ {key:?}");
            clicked(&mut window, &mut content, middle);
            edit_prose(&mut window, &mut content, nowhere, &with_shift(key, false));
            assert_eq!(content.cursor(), at(to), "{name}: {key:?}");
            assert_caret_at(caret_of(&window, &name), (line, edge), name);
        }
        // Below the last line, at its end.
        let mut last = Content::with_text(name);
        edit_prose(&mut window, &mut last, Point::ORIGIN, &[]);
        last.perform(Action::Click(Point::new(middle.x - TEXT_X, LINE * 3.0)));
        let column = last.cursor().position.column;
        assert_eq!(column, name.len(), "{name}: below it");
    }
}

// The same in a field of one line, clicked past the ends of its text, and
// ↑ and ↓, which were right there. (↖ and ↘ only scroll it on a Mac.)
#[test]
fn the_ends_of_a_name_with_words_of_both_directions_are_its_first_and_its_last_letter() {
    for (name, from_the_right) in [
        ("Hello שיר", false),
        ("Take שיר ok", false),
        ("12 שיר ok", true),
        ("שיר 12", true),
    ] {
        let line = width(name);
        let (left, right) = (TEXT_X - 4.0, TEXT_X + line + 20.0);
        let (before, after) = if from_the_right {
            (right, left)
        } else {
            (left, right)
        };
        let typed_after = |events: &[Event], at: f32| {
            let mut window = window();
            let at = Point::new(at, MIDDLE);
            window.run(field(name), at, &click(), tick());
            window.run(field(name), at, events, tick());
            let (messages, _) = window.run(field(name), at, &[typed("x")], tick());
            input_of(messages).expect("typed")
        };
        let (first, last) = (format!("x{name}"), format!("{name}x"));
        assert_eq!(typed_after(&[], before), first, "clicked before {name}");
        assert_eq!(typed_after(&[], after), last, "clicked after {name}");
        let middle = TEXT_X + line / 2.0;
        assert_eq!(
            typed_after(&[key(Named::ArrowUp)], middle),
            first,
            "↑ in {name}"
        );
        assert_eq!(
            typed_after(&[key(Named::ArrowDown)], middle),
            last,
            "↓ in {name}"
        );
    }
}

// ← lets go of letters marked in a line read from the right at their left
// end, which is their last; it was their first.
#[test]
fn an_arrow_leaves_letters_marked_at_the_end_it_points_to() {
    let (mut window, mut content) = both_ways();
    for (line, from_the_right) in [(0, false), (1, true), (2, false), (3, true), (4, true)] {
        let [start, end] = [1, 3].map(|letters| both_ways_position(line, letters));
        for (arrow, forward) in [
            (Named::ArrowLeft, from_the_right),
            (Named::ArrowRight, !from_the_right),
        ] {
            content.move_to(Cursor {
                position: end,
                selection: Some(start),
            });
            edit_prose(&mut window, &mut content, Point::ORIGIN, &[key(arrow)]);
            let to = if forward { end } else { start };
            let left = Cursor {
                position: to,
                selection: None,
            };
            assert_eq!(content.cursor(), left, "{}: {arrow:?}", BOTH_WAYS[line]);
        }
    }
}

// A paragraph over several rows goes on at the right end of the next one.
#[test]
fn the_caret_goes_down_the_rows_of_a_paragraph_read_from_the_right() {
    let (mut window, _) = both_ways();
    let text = "שיר יפה על אהבה ישנה וגשם של ערב בעיר גדולה מאוד ורחוקה 12 ok";
    let mut content = Content::with_text(text);
    let end = BOX - caret::MARGIN;
    // Where the last caret was: its row and its left edge.
    let (mut row, mut x) = (0, f32::MAX);
    let mut rows = 0;
    for (n, (column, letter)) in text.char_indices().enumerate() {
        if letter.is_ascii_alphanumeric() {
            break;
        }
        content.move_to(Cursor {
            position: Position { line: 0, column },
            selection: None,
        });
        edit_prose(&mut window, &mut content, Point::ORIGIN, &[]);
        let (at, left) = caret_of(&window, &n);
        if at == row {
            assert!(left < x, "after {n}: {left}, before it {x}");
        } else {
            assert_eq!(at, row + 1, "after {n}");
            // The first letter of the row is behind it, its end is past that.
            assert!(left > end - 20.0, "after {n}: {left} for {end}");
            rows += 1;
        }
        (row, x) = (at, left);
    }
    assert!(rows > 0, "the paragraph takes several rows");
}

// A row of a Hebrew paragraph with Latin letters or digits alone stands at
// the right end of the field as the others do: its caret and its marked
// letters were drawn at the left end.
#[test]
fn a_row_of_latin_letters_in_a_hebrew_paragraph_has_its_caret_at_them() {
    let (mut window, _) = both_ways();
    let text = |row: &str| format!("שיר יפה {row} {row}");
    for row in [
        "communicationsinternational12",
        "123456789012345678901234567",
    ] {
        let text = text(row);
        let mut content = Content::with_text(&text);
        let right = BOX - caret::MARGIN;
        let left = right - width(row);
        let beside = width("שיר יפה ");
        assert!((5.0..beside).contains(&left), "{row}: {left} for {beside}");
        let x = |letters: usize| left + width(&row[..letters]);
        // Its second and its third row.
        for (drawn_on, start) in [(1, text.find(row)), (2, text.rfind(row))] {
            let start = start.expect("the row");
            for letters in 1..=row.len() {
                put_caret(&mut window, &mut content, 0, start + letters);
                let why = (row, letters);
                let (on, at) = caret_of(&window, &why);
                assert_eq!(on, drawn_on, "{why:?}");
                // At the ends of the row as its paragraph reads, as in Chrome.
                let edge = if letters < row.len() {
                    x(letters)
                } else {
                    left
                };
                let edge = edge - caret::WIDTH / 2.0;
                assert!((at - edge).abs() <= 1.6, "{why:?}: {at} for {edge}");
            }
            for (named, x) in [(Named::Home, right), (Named::End, left)] {
                press_each(&mut window, &mut content, &[named], false);
                let why = format!("{row}, {named:?}");
                assert_caret_at(caret_of(&window, &why), (drawn_on, x), &why);
            }
            for (from, to) in [(0, row.len()), (3, 9), (0, 5), (20, row.len())] {
                content.move_to(Cursor {
                    position: Position {
                        line: 0,
                        column: start + from,
                    },
                    selection: Some(Position {
                        line: 0,
                        column: start + to,
                    }),
                });
                edit_prose(&mut window, &mut content, Point::ORIGIN, &[]);
                let y = (LINE_TOP + LINE * (drawn_on + 1) as f32) as u32 - 1;
                let empty = window.pixel(TEXT_X as u32 + 2, y);
                let drawn = drawn_along(&window, y, |pixel| pixel != empty);
                let [(first, last)] = drawn[..] else {
                    panic!("{row} {from} to {to}: {drawn:?}");
                };
                let (left, right) = (x(from), x(to));
                assert!(
                    (first - left).abs() <= 1.0 && (last - right).abs() <= 1.0,
                    "{row} {from} to {to}: {drawn:?} for {left} to {right}"
                );
            }
        }
    }
}

/// Presses each of `keys` in a field of several lines, ⇧ held or not.
fn press_each(window: &mut Window, content: &mut Content, keys: &[Named], shift: bool) {
    for named in keys {
        let pressed = with_shift(*named, shift);
        edit_prose(window, content, Point::ORIGIN, &pressed);
    }
}

/// Puts the caret of a field of several lines at the byte `column` of its
/// line `line`, nothing marked: what is stays so by `move_to` alone.
fn put_caret(window: &mut Window, content: &mut Content, line: usize, column: usize) {
    content.perform(Action::Move(editor::Motion::DocumentStart));
    content.move_to(Cursor {
        position: Position { line, column },
        selection: None,
    });
    edit_prose(window, content, Point::ORIGIN, &[]);
}

// ↑ and ↓ went by the count of letters: under the end of "iiii" the caret
// came after four letters of "WWWW", three times as far to the right, and in
// a line read from the right it came to its other end.
#[test]
fn up_and_down_go_to_the_place_nearest_to_the_carets() {
    let (mut window, _) = both_ways();
    let lines = [
        "iiiiiiiiiiiiiiiiiiiiiiii",
        "WWWWWWWWWW",
        "Home שיר ok 12",
        "ill will",
        "שיר יפה וגשם",
        "12 שיר ok",
        "The quick brown",
    ];
    let mut content = Content::with_text(&lines.join("\n"));
    // Each place of each line, and where the caret is drawn at it.
    let places: Vec<Vec<(usize, f32)>> = lines
        .iter()
        .enumerate()
        .map(|(line, text)| {
            let ends = text.char_indices().map(|(at, _)| at).chain([text.len()]);
            ends.map(|column| {
                put_caret(&mut window, &mut content, line, column);
                (column, caret_of(&window, &(line, column)).1)
            })
            .collect()
        })
        .collect();
    for (line, from) in places.iter().enumerate() {
        for &(column, x) in from {
            for (arrow, to) in [
                (Named::ArrowUp, line.checked_sub(1)),
                (Named::ArrowDown, Some(line + 1)),
            ] {
                let Some(there) = to.and_then(|to| places.get(to)) else {
                    continue;
                };
                let to = to.expect("a line");
                put_caret(&mut window, &mut content, line, column);
                press_each(&mut window, &mut content, &[arrow], false);
                let why = format!("{arrow:?} from {column} in {:?}", lines[line]);
                let Cursor {
                    position,
                    selection: None,
                } = content.cursor()
                else {
                    panic!("{why}: marked");
                };
                assert_eq!(position.line, to, "{why}");
                // Past the line's letters, the end of it on that side.
                let whole = lines[to].len();
                let (left, right) = if lines[to].contains("שיר") && to > 3 {
                    let right = BOX - caret::MARGIN;
                    (right - width(lines[to]), right)
                } else {
                    (0.0, width(lines[to]))
                };
                let ends = if left > 0.0 { [whole, 0] } else { [0, whole] };
                if x < left - 1.0 {
                    assert_eq!(position.column, ends[0], "{why}, left of the line");
                } else if x > right + 1.0 {
                    assert_eq!(position.column, ends[1], "{why}, right of the line");
                } else if x > left + 1.0 && x < right - 1.0 {
                    let away = |x_there: f32| (x_there - x).abs();
                    let nearest = there.iter().map(|(_, x)| away(*x)).fold(BOX, f32::min);
                    let inside = there.iter().all(|(column, _)| *column != position.column);
                    assert!(!inside, "{why}: inside a letter");
                    let (_, came) = caret_of(&window, &why);
                    // The caret is drawn on whole pixels, and a pixel to
                    // the right at the line's right end.
                    assert!(
                        away(came) <= nearest + 2.0,
                        "{why}: from {x} to {came}, {nearest} away"
                    );
                }
            }
        }
    }
}

// The way down a column of lines, some of them short or empty, comes out
// where it began, and turns back there: from where the last short line had
// put the caret, it went on at that line's length.
#[test]
fn up_and_down_keep_to_the_place_they_began_at() {
    use Named::{ArrowDown as Down, ArrowUp as Up};
    let text = "WWWWWWWW\nii\n\nWWWWWWWW\nשיר";
    for shift in [false, true] {
        let (mut window, _) = both_ways();
        let mut content = Content::with_text(text);
        put_caret(&mut window, &mut content, 0, 6);
        for (n, (arrow, line, column)) in [
            (Down, 1, 2),
            (Down, 2, 0),
            (Down, 3, 6),
            // Its left end is right of the caret's place.
            (Down, 4, "שיר".len()),
            // The last line, the text's end.
            (Down, 4, "שיר".len()),
            (Up, 3, 6),
            (Up, 2, 0),
            (Up, 1, 2),
            (Up, 0, 6),
            // The first line, the text's start.
            (Up, 0, 0),
            (Down, 1, 2),
            (Down, 2, 0),
            (Down, 3, 6),
        ]
        .into_iter()
        .enumerate()
        {
            press_each(&mut window, &mut content, &[arrow], shift);
            let at = content.cursor();
            let position = Position { line, column };
            assert_eq!(at.position, position, "press {n}, {arrow:?}, ⇧ {shift}");
            // The letters between are marked, from where it began.
            let from = Position { line: 0, column: 6 };
            let marked = Some(from).filter(|from| shift && *from != position);
            assert_eq!(at.selection, marked, "press {n}, {arrow:?}, ⇧ {shift}");
        }
        // Down over the short lines, and on with ⇧ let go.
        put_caret(&mut window, &mut content, 0, 6);
        press_each(&mut window, &mut content, &[Down, Down], shift);
        press_each(&mut window, &mut content, &[Down], false);
        let there = Cursor {
            position: Position { line: 3, column: 6 },
            selection: None,
        };
        assert_eq!(content.cursor(), there, "on from ⇧ {shift}");
    }
}

// Any other move, a click and an edit end that: the way goes on from where
// the caret is then.
#[test]
fn a_move_a_click_and_an_edit_forget_where_up_and_down_began() {
    use Named::{ArrowDown as Down, ArrowLeft, ArrowRight, Backspace, End, Home};
    let text = "WWWWWWWW\niii\n\nWWWWWWWW";
    let at_its_end = Point::new(TEXT_X + width("iii") + 1.0, LINE_TOP + LINE * 1.5);
    let paste = || Action::Edit(editor::Edit::Paste(std::sync::Arc::new("i".into())));
    type Act<'a> = Box<dyn Fn(&mut Window, &mut Content) + 'a>;
    let keys = |keys: Vec<Named>| -> Act<'_> {
        Box::new(move |window, content| press_each(window, content, &keys, false))
    };
    let events = |at: Point, events: Vec<Event>| -> Act<'_> {
        Box::new(move |window, content| edit_prose(window, content, at, &events))
    };
    for (what, act) in [
        ("End, where it is", keys(vec![End])),
        ("Home", keys(vec![Home])),
        ("left", keys(vec![ArrowLeft])),
        ("left and right", keys(vec![ArrowLeft, ArrowRight])),
        ("a click where it is", events(at_its_end, click().to_vec())),
        ("a letter typed", events(Point::ORIGIN, vec![typed("i")])),
        ("a letter deleted", keys(vec![Backspace])),
        (
            "a letter pasted",
            Box::new(|_: &mut Window, content: &mut Content| content.perform(paste())),
        ),
        ("a letter put in and out", {
            let there = vec![typed("i"), key(Backspace)];
            events(Point::ORIGIN, there)
        }),
    ] {
        let (mut window, _) = both_ways();
        let mut content = Content::with_text(text);
        put_caret(&mut window, &mut content, 0, 6);
        press_each(&mut window, &mut content, &[Down], false);
        let short = Position { line: 1, column: 3 };
        assert_eq!(content.cursor().position, short, "{what}");
        act(&mut window, &mut content);
        // The same caret, in a field that has seen no move.
        let mut fresh = Content::with_text(&content.text());
        let Position { line, column } = content.cursor().position;
        assert_eq!(line, 1, "{what}");
        put_caret(&mut window, &mut fresh, line, column);
        press_each(&mut window, &mut fresh, &[Down, Down], false);
        edit_prose(&mut window, &mut content, Point::ORIGIN, &[]);
        press_each(&mut window, &mut content, &[Down, Down], false);
        let to = content.cursor().position;
        assert_eq!(to, fresh.cursor().position, "{what}");
        assert!(to.column < 3, "{what}: {to:?}");
    }
}

// With letters marked, they let go and stayed at the end of them.
#[test]
fn up_and_down_leave_marked_letters_from_their_start_and_their_end() {
    let (mut window, _) = both_ways();
    let mut content = Content::with_text("one two six\none two six\none two six");
    let [start, end] = [4, 7].map(|column| Position { line: 1, column });
    for (position, selection) in [(start, end), (end, start)] {
        for (arrow, line, column) in [(Named::ArrowUp, 0, 4), (Named::ArrowDown, 2, 7)] {
            content.move_to(Cursor {
                position,
                selection: Some(selection),
            });
            edit_prose(&mut window, &mut content, Point::ORIGIN, &[]);
            press_each(&mut window, &mut content, &[arrow], false);
            let there = Cursor {
                position: Position { line, column },
                selection: None,
            };
            assert_eq!(content.cursor(), there, "{arrow:?} from {position:?}");
        }
    }
}

// The end of a row and the start of the next can be the same place in the
// text (a word longer than its row, which breaks inside): the caret at the
// row's end went on from the next row. And inside "لا", two letters drawn as
// one, it went on from the paragraph's first row.
#[test]
fn up_and_down_leave_a_wrapped_row_from_the_one_the_caret_is_drawn_on() {
    let words = "The quick brown fox jumps over the lazy dog and sings of it all night long";
    // Begun again until it takes three rows: how many words of the system's
    // letters a row holds is up to them.
    let over_three_rows = |text: &str| {
        let mut long = text.to_string();
        for word in text.split(' ').cycle() {
            if width(&long) > 2.0 * BOX {
                break;
            }
            long = format!("{long} {word}");
        }
        long
    };
    for (text, onward) in [
        ("W".repeat(60).as_str(), Named::ArrowRight),
        // A thin letter over the wide ones for each pixel or so along them.
        (
            ["i".repeat(70), "W".repeat(40)].concat().as_str(),
            Named::ArrowRight,
        ),
        (words, Named::ArrowRight),
        (
            over_three_rows(
                "שיר יפה על אהבה ישנה וגשם של ערב בעיר גדולה מאוד ורחוקה מכאן, ומישהו שר אותה עד הבוקר",
            )
            .as_str(),
            Named::ArrowLeft,
        ),
        (
            over_three_rows(
                "لا أغنية جميلة عن الحب والمطر ولا ليل ولا نهار لا سلام ولا كلام بل لا أحد هنا ولا هناك",
            )
            .as_str(),
            Named::ArrowLeft,
        ),
    ] {
        let (mut window, _) = both_ways();
        let mut content = Content::with_text(text);
        let rows = middles(text);
        let caret_of =
            |window: &Window, why: &dyn std::fmt::Debug| caret_in(window, &rows, why);
        put_caret(&mut window, &mut content, 0, text.len());
        let (last, _) = caret_of(&window, &"at the end");
        assert!(last >= 2, "{text}: on {last} rows");
        put_caret(&mut window, &mut content, 0, 0);
        let mut row_before = 0;
        while content.cursor().position.column < text.len() {
            press_each(&mut window, &mut content, &[onward], false);
            let why = (text, content.cursor().position.column);
            let (row, x) = caret_of(&window, &why);
            assert!((row_before..=row_before + 1).contains(&row), "{why:?}");
            row_before = row;
            if row < last {
                press_each(&mut window, &mut content, &[Named::ArrowDown], false);
                assert_eq!(caret_of(&window, &why).0, row + 1, "down from {why:?}");
                press_each(&mut window, &mut content, &[Named::ArrowUp], false);
                assert_eq!(caret_of(&window, &why), (row, x), "and back to {why:?}");
                // Two places may be seen as one (a font may draw "لا" with a
                // second glyph of no width): on from the one it was at.
                let (_, column) = why;
                if content.cursor().position.column != column {
                    put_caret(&mut window, &mut content, 0, column);
                }
            }
        }
        // From each row's ends too.
        put_caret(&mut window, &mut content, 0, 0);
        for row in 0..last {
            for end in [Named::Home, Named::End] {
                press_each(&mut window, &mut content, &[end], false);
                assert_eq!(caret_of(&window, &text).0, row, "{end:?} in {text}");
                press_each(&mut window, &mut content, &[Named::ArrowDown], false);
                let (below, _) = caret_of(&window, &text);
                assert_eq!(below, row + 1, "down from {end:?} of {row} in {text}");
                press_each(&mut window, &mut content, &[Named::ArrowUp], false);
                assert_eq!(caret_of(&window, &text).0, row, "and back in {text}");
            }
            press_each(&mut window, &mut content, &[Named::ArrowDown], false);
        }
        // And Home and End keep to the row, inside such a letter as well.
        for (column, _) in text.char_indices() {
            for end in [Named::Home, Named::End] {
                put_caret(&mut window, &mut content, 0, column);
                let (row, _) = caret_of(&window, &(text, column));
                press_each(&mut window, &mut content, &[end], false);
                let (to, _) = caret_of(&window, &(text, column));
                assert_eq!(to, row, "{end:?} from {column} in {text}");
            }
        }
    }
}

// ⇧↘ to the end of a row inside such a word: the view around was asked to
// show the row below.
#[test]
fn letters_marked_to_a_rows_end_are_shown_by_that_row() {
    let (mut window, _) = both_ways();
    let mut content = Content::with_text(&"W".repeat(60));
    let mut rows = Vec::new();
    for row in 0..3 {
        put_caret(&mut window, &mut content, 0, 0);
        press_each(
            &mut window,
            &mut content,
            &vec![Named::ArrowDown; row],
            false,
        );
        press_each(&mut window, &mut content, &[Named::End], true);
        let marked = content.selection().expect("marked");
        assert!((10..30).contains(&marked.len()), "{marked}");
        let requests = window.requests(prose(&content, false));
        let jump = requests.iter().find(|r| !r.animate).expect("a jump");
        rows.push(jump.rect.y);
    }
    assert_eq!(rows, [0.0, 1.0, 2.0].map(|row| LINE_TOP + LINE * row));
}

// A page is as many rows, by the same way.
#[test]
fn a_page_up_and_down_keep_to_the_place_they_began_at() {
    caret::set_scale_factor(1.0);
    let (long, short) = ("WWWWWWWW", "ii");
    let lines = [long, short, long, short, long, short, short, short, long];
    let mut content = Content::with_text(&lines.join("\n"));
    let mut window = window();
    let mut run = |content: &mut Content, events: &[Event]| {
        let now = tick();
        // Four rows tall.
        let at = Point::new(TEXT_X, MIDDLE);
        let (messages, _) = window.run(prose_lines(content, 4.0), at, events, now);
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        window.run(prose_lines(content, 4.0), at, &[], now);
    };
    run(&mut content, &click());
    content.move_to(Cursor {
        position: Position { line: 0, column: 6 },
        selection: None,
    });
    run(&mut content, &[]);
    for (page, line, column) in [
        (Named::PageDown, 4, 6),
        (Named::PageDown, 8, 6),
        (Named::PageUp, 4, 6),
        (Named::PageUp, 0, 6),
        (Named::ArrowDown, 1, 2),
        (Named::PageDown, 5, 2),
        (Named::ArrowUp, 4, 6),
    ] {
        run(&mut content, &[key(page)]);
        let position = Position { line, column };
        assert_eq!(content.cursor().position, position, "{page:?}");
    }
}

// The letters marked in such a line were shown marked at the field's left
// end.
#[test]
fn letters_selected_in_a_field_of_several_lines_are_marked_where_they_stand() {
    let (mut window, mut content) = both_ways();
    for (line, text) in BOTH_WAYS.iter().enumerate() {
        let count = text.chars().count();
        for (from, to) in (0..count).flat_map(|from| (from + 1..=count).map(move |to| (from, to))) {
            content.move_to(Cursor {
                position: both_ways_position(line, to),
                selection: Some(both_ways_position(line, from)),
            });
            edit_prose(&mut window, &mut content, Point::ORIGIN, &[]);
            assert_selected(&window, line, from, to, "put there");
        }
    }
}

// By a click as well: the caret is on the side of the letter that was
// clicked. At the outer half of a word's first letter it was drawn at the
// other end of the word, where the letter before it ends.
#[test]
fn a_click_over_letters_read_from_the_right_shows_where_it_went() {
    let (mut window, mut content) = both_ways();
    for (line, text) in BOTH_WAYS.iter().enumerate() {
        let letters = both_ways_letters(line);
        for (n, (start, end)) in letters.iter().enumerate() {
            // iced takes a click at the whole pixel left of it: a space is
            // too thin to tell its halves.
            if (end - start).abs() < 5.0 {
                continue;
            }
            for (part, after, edge) in [(0.2, n, start), (0.8, n + 1, end)] {
                let x = TEXT_X + start + (end - start) * part;
                let at = Point::new(x, LINE_TOP + LINE * line as f32 + LINE / 2.0);
                edit_prose(&mut window, &mut content, at, &click());
                let there = Cursor {
                    position: both_ways_position(line, after),
                    selection: None,
                };
                let why = format!("{text}, letter {n} at {part}");
                assert_eq!(content.cursor(), there, "{why}");
                assert_caret_at(caret_of(&window, &why), (line, *edge), &why);
            }
        }
    }
}

/// Checks that the caret `drawn` ([`caret_of`]) stands on the row `row` at
/// `x`: centred on it, or from it on after a row's last letter.
fn assert_caret_at(drawn: (usize, f32), (row, x): (usize, f32), why: &str) {
    let (on, left) = drawn;
    assert_eq!(on, row, "{why}: the row");
    assert!(
        (left + caret::WIDTH / 2.0 - x).abs() <= 1.6,
        "{why}: {left} for {x}"
    );
}

/// A text in a field of one line or of several, its events handled and its
/// messages performed as the app does.
struct Held {
    window: Window,
    content: Content,
    /// The text of a field of one line.
    name: Option<String>,
}

impl Held {
    fn new(text: &str, one_line: bool) -> Self {
        caret::set_scale_factor(1.0);
        Self {
            window: window(),
            content: Content::with_text(text),
            name: one_line.then(|| text.to_string()),
        }
    }

    /// Hands `events` in with the pointer `at` a point of the text's box,
    /// long after the last.
    fn send(&mut self, at: (f32, f32), events: &[Event]) {
        let at = Point::new(TEXT_X + at.0, LINE_TOP + at.1);
        let Some(name) = &mut self.name else {
            return edit_prose(&mut self.window, &mut self.content, at, events);
        };
        for _ in 0..9 {
            tick();
        }
        let now = tick();
        let (messages, _) = self.window.run(field(name), at, events, now);
        if let Some(text) = input_of(messages) {
            *name = text;
        }
        self.window.run(field(name), at, &[], now);
    }

    fn press_key(&mut self, named: Named) {
        self.send((-40.0, 0.0), &[key(named)]);
    }

    /// Presses at the first of `way` and goes on over the others.
    fn drag(&mut self, way: &[(f32, f32)]) {
        self.send(way[0], &click()[..1]);
        for &at in &way[1..] {
            self.send(at, &[]);
        }
        let end = way[way.len() - 1];
        self.send(end, &click()[1..]);
    }

    /// Clicks at `at` with ⇧ held.
    fn shift_click(&mut self, at: (f32, f32)) {
        let held = |held| Event::Keyboard(keyboard::Event::ModifiersChanged(held));
        let [press, release] = click();
        let shift = held(keyboard::Modifiers::SHIFT);
        let none = held(keyboard::Modifiers::default());
        self.send(at, &[shift, press, release, none]);
    }

    /// What is marked, as ⌘C copies it.
    fn marked(&mut self) -> String {
        self.window.board = Board::default();
        self.send((-40.0, 0.0), &command_letter("c"));
        let none = Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::default(),
        ));
        self.send((-40.0, 0.0), &[none]);
        self.window.board.0.take().unwrap_or_default()
    }

    fn text(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.content.text())
    }

    /// Whether its text does, by its first letter.
    fn reads_from_the_right(&self) -> bool {
        let text = self.text();
        let first = text.chars().find(|c| c.is_alphabetic());
        first.is_some_and(|letter| !letter.is_ascii())
    }
}

/// Hebrew words that fill a row of a field of several lines set in `size`,
/// and `last` alone in the next, as it is with its first letter taken out too,
/// however narrow or wide the system's letters are.
fn hebrew_over(last: &str, size: f32) -> String {
    let words = ["שיר", "יפה", "על", "אהבה", "ישנה", "וגשם", "של", "ערב"];
    let fits = |text: &str| {
        let laid = laid(&spec(text, size, font::REGULAR), f32::INFINITY);
        laid.min_bounds.width <= BOX - caret::MARGIN
    };
    let mut less = last.chars();
    less.next();
    let less = less.as_str();
    let mut text = String::from("שיר");
    for word in words.iter().cycle() {
        if !fits(&format!("{text} {less}")) {
            break;
        }
        let longer = format!("{text} {word}");
        text = if fits(&longer) {
            longer
        } else {
            // The shortest of them, for what is left of the row.
            format!("{text} על")
        };
    }
    assert!(fits(&text), "{text}");
    format!("{text} {last}")
}

/// Rows with a word at an end that reads the other way than they do: the
/// text, whether its field has one line, the row, and where the row starts
/// at the left.
fn rows_with_a_turned_end() -> Vec<(String, bool, usize, f32)> {
    let right = BOX - caret::MARGIN;
    vec![
        (hebrew_over("baby", 14.0), false, 1, right - width("baby")),
        (
            "12 שיר ok".to_string(),
            false,
            0,
            right - width("12 שיר ok"),
        ),
        ("12 שיר ok".to_string(), true, 0, 0.0),
        ("Hello שיר".to_string(), false, 0, 0.0),
        ("Hello שיר".to_string(), true, 0, 0.0),
    ]
}

// In a row of a Hebrew paragraph, a drag from the middle of "baby" past its
// right edge marked "ba", not "by", and one over the whole word nothing: past
// the row's edge it went to the start of the row, which is there, but left of
// "baby" in it. What each marks is what it does in Chrome.
#[test]
fn a_drag_past_a_word_that_reads_the_other_way_marks_what_it_went_over() {
    for (text, one_line, row, left) in rows_with_a_turned_end() {
        let shown = if text.ends_with("baby") {
            "baby"
        } else {
            &text
        };
        let end = left + width(shown);
        let (before, after) = (left - 4.0, end + 4.0);
        let song = width("שיר");
        // The place between two letters, a whole pixel from it on.
        let ways: Vec<(Vec<f32>, &str)> = match shown {
            "baby" => {
                let middle = (left + width("ba")).ceil();
                vec![
                    (vec![middle, after], "by"),
                    (vec![middle, before], "ba"),
                    (vec![middle, after, before], "ba"),
                    (vec![before, after], "baby"),
                    (vec![after, before], "baby"),
                    (vec![before, after, before], ""),
                    (vec![before, after, middle], "ba"),
                    (vec![after, middle], "by"),
                    (vec![after, before, middle], "by"),
                ]
            }
            "12 שיר ok" => {
                let in_ok = (left + width("o")).ceil();
                let in_twelve = (end - width("2")).ceil();
                // "שי|ר", and the edges of the word.
                let in_song = (left + width("ok ר")).ceil();
                vec![
                    (vec![in_ok, before], "o"),
                    (vec![in_ok, after], "12 שיר o"),
                    (vec![in_twelve, after], "2"),
                    (vec![in_twelve, before], "2 שיר ok"),
                    (vec![in_song, before], "ר ok"),
                    (vec![in_song, after], "12 שי"),
                    (vec![before, after], "12 שיר ok"),
                    (vec![after, before], "12 שיר ok"),
                ]
            }
            _ => {
                let in_song = (end - width("שי")).ceil();
                let in_hello = width("He").ceil();
                vec![
                    (vec![in_song, after], "שי"),
                    (vec![in_song, after, before], "Hello שי"),
                    (vec![(end - song).ceil(), after], "שיר"),
                    (vec![in_hello, after], "llo שיר"),
                    (vec![before, after], "Hello שיר"),
                    (vec![after, before], "Hello שיר"),
                    (vec![after, in_song], "שי"),
                ]
            }
        };
        for (way, marked) in ways {
            let y = LINE * (row as f32 + 0.5);
            let way: Vec<(f32, f32)> = way.iter().map(|x| (*x, y)).collect();
            let why = format!("{text}, one line {one_line}: {way:?}");
            let mut held = Held::new(&text, one_line);
            held.drag(&way);
            assert_eq!(held.marked(), marked, "{why}");
            // ⇧ with a click, from where the caret was put.
            let mut held = Held::new(&text, one_line);
            held.send(way[0], &click());
            held.shift_click(way[way.len() - 1]);
            assert_eq!(held.marked(), marked, "{why}, ⇧");
            // And on from there with a drag.
            if let [from, .., to] = way[..] {
                let mut held = Held::new(&text, one_line);
                held.send(from, &click());
                let held_down = [
                    Event::Keyboard(keyboard::Event::ModifiersChanged(
                        keyboard::Modifiers::SHIFT,
                    )),
                    press(mouse::Button::Left),
                ];
                held.send(((left + end) / 2.0, y), &held_down);
                for at in [to, way[1], to] {
                    held.send(at, &[]);
                }
                held.send(to, &[release(mouse::Button::Left)]);
                assert_eq!(held.marked(), marked, "{why}, ⇧ and a drag");
            }
        }
    }
}

// A click past such a word is at the row's start or end, and its caret on the
// side that was clicked, from where the keys go on: it was drawn at the other
// side of the word.
#[test]
fn a_click_past_a_word_that_reads_the_other_way_puts_the_caret_there() {
    for (text, one_line, row, left) in rows_with_a_turned_end() {
        let (first, shown) = match text.rfind("baby") {
            Some(first) => (first, "baby"),
            None => (0, text.as_str()),
        };
        let from_the_right = !text.starts_with("Hello");
        let end = left + width(shown);
        let y = LINE * (row as f32 + 0.5);
        for (x, edge) in [(left - 4.0, left), (end + 4.0, end)] {
            let why = format!("{text}, one line {one_line}, clicked at {x}");
            let at_the_end = (x < left) == from_the_right;
            let (before, after) = text.split_at(if at_the_end { text.len() } else { first });
            let clicked = || {
                let mut held = Held::new(&text, one_line);
                held.send((x, y), &click());
                held
            };
            let mut held = clicked();
            assert_caret_at(caret_of(&held.window, &why), (row, edge), &why);
            held.send((x, y), &[typed("x")]);
            assert_eq!(held.text(), format!("{before}x{after}"), "{why}");
            if at_the_end {
                let mut held = clicked();
                held.press_key(Named::Backspace);
                let less = &text[..text.char_indices().next_back().expect("a letter").0];
                assert_eq!(held.text(), less, "{why}, a letter taken out");
            } else {
                let mut held = clicked();
                held.press_key(Named::Delete);
                assert_eq!(
                    held.text(),
                    format!("{before}{}", &after[1..]),
                    "{why}, a letter taken out"
                );
                // Still at the row's start.
                let start = if one_line && from_the_right {
                    width(&held.text())
                } else {
                    edge
                };
                assert_caret_at(caret_of(&held.window, &why), (row, start), &why);
            }
            // The arrow into the word goes over its letter there; the one
            // away from it, at an end of the text, leaves the caret.
            let (into, away) = if x < left {
                (Named::ArrowRight, Named::ArrowLeft)
            } else {
                (Named::ArrowLeft, Named::ArrowRight)
            };
            let mut held = clicked();
            held.press_key(into);
            held.send((x, y), &[typed("x")]);
            let past_one = if at_the_end {
                text.char_indices().next_back().expect("a letter").0
            } else {
                first + 1
            };
            let (before, after) = text.split_at(past_one);
            assert_eq!(held.text(), format!("{before}x{after}"), "{why}, {into:?}");
            if at_the_end || first == 0 {
                let mut held = clicked();
                held.press_key(away);
                assert_caret_at(caret_of(&held.window, &why), (row, edge), &why);
            }
        }
    }
    // Up and down, to what stands nearest above and below that side.
    let under = "Hello שיר\nHello Home baby";
    let song = width("Hello שיר");
    let over = hebrew_over("baby", 14.0);
    let end = BOX - caret::MARGIN;
    for (text, row, x, named) in [
        (under, 0, song, Named::ArrowDown),
        (&over, 1, end, Named::ArrowUp),
        (&over, 1, end - width("baby"), Named::ArrowUp),
    ] {
        let mut held = Held::new(text, false);
        let past = if x == end - width("baby") { -4.0 } else { 4.0 };
        held.send((x + past, LINE * (row as f32 + 0.5)), &click());
        held.press_key(named);
        let (on, there) = caret_of(&held.window, &text);
        let why = format!("{text}, {named:?} from {x}: {there}");
        assert_eq!(on, 1 - row, "{why}");
        // No letter there is wider than 10.
        assert!((there + caret::WIDTH / 2.0 - x).abs() <= 6.0, "{why}");
    }
}

// A key that goes to an end of a row, or of the text, draws the caret at that
// end, as a click past it does: ↘ in the row of "baby" alone left it at the
// right of the word.
#[test]
fn the_keys_that_go_to_an_end_of_a_row_draw_the_caret_there() {
    let command = keyboard::Modifiers::COMMAND;
    for (text, one_line, row, left) in rows_with_a_turned_end() {
        let shown = if text.ends_with("baby") {
            "baby"
        } else {
            &text
        };
        let right = left + width(shown);
        let (start, end) = if text.starts_with("Hello") {
            (left, right)
        } else {
            (right, left)
        };
        let mut keys = vec![(vec![key(Named::ArrowDown)], end)];
        if cfg!(target_os = "macos") {
            keys.push((held(command, Named::ArrowLeft).to_vec(), left));
            keys.push((held(command, Named::ArrowRight).to_vec(), right));
        }
        if row == 0 {
            keys.push((vec![key(Named::ArrowUp)], start));
        }
        // In a Mac's field of one line these only scroll.
        if !one_line || cfg!(not(target_os = "macos")) {
            keys.push((vec![key(Named::Home)], start));
            keys.push((vec![key(Named::End)], end));
        }
        if !one_line {
            keys.push((document_key(false, false).to_vec(), end));
        }
        for (events, edge) in keys {
            let why = format!("{text}, one line {one_line}, {events:?}");
            let mut field = Held::new(&text, one_line);
            let y = LINE * (row as f32 + 0.5);
            field.send((left + width(shown) / 2.0, y), &click());
            field.send((-40.0, 0.0), &events);
            assert_caret_at(caret_of(&field.window, &why), (row, edge), &why);
        }
    }
}

/// `text` laid out as a field of one line or of several lays it out.
fn in_rows(text: &str, one_line: bool) -> iced::advanced::graphics::text::Editor {
    use iced::advanced::text::editor::Editor as _;
    use iced::advanced::text::{highlighter::PlainText, Wrapping};
    let (room, wrapping) = if one_line {
        (4000.0, Wrapping::None)
    } else {
        (BOX - caret::MARGIN, Wrapping::WordOrGlyph)
    };
    load_fonts();
    let mut laid = iced::advanced::graphics::text::Editor::with_text(text);
    laid.update(
        Size::new(room, 900.0),
        font::REGULAR,
        14.0.into(),
        1.0.into(),
        wrapping,
        &mut PlainText,
    );
    laid
}

/// The middle of each row of `text` in a field of several lines, from its
/// top: letters of the system's may make one taller than [`LINE`].
fn middles(text: &str) -> Vec<f32> {
    let laid = in_rows(text, false);
    let rows = laid.buffer().layout_runs();
    rows.map(|run| run.line_top + run.line_height / 2.0)
        .collect()
}

/// The row and the edges the letter from `from` up to `to`, two bytes of the
/// line `line` of `text`, starts and ends at in a field of one line or of
/// several: its right and its left one, if it is read from the right. By the
/// glyphs that show it; `None` if none does.
fn letter_drawn(
    text: &str,
    one_line: bool,
    line: usize,
    (from, to): (usize, usize),
) -> Option<(usize, f32, f32)> {
    use iced::advanced::graphics::text::cosmic_text::LayoutGlyph;
    let laid = in_rows(text, one_line);
    let mut rows = laid.buffer().layout_runs().enumerate();
    rows.find_map(|(row, run)| {
        let of_it = |glyph: &&LayoutGlyph| glyph.start == from && glyph.end == to;
        let glyphs = run.glyphs.iter().filter(of_it);
        let level = glyphs.clone().next().filter(|_| run.line_i == line)?.level;
        // One line stands at the left of its field, whichever way it reads.
        let start = run.glyphs.iter().map(|glyph| glyph.x);
        let start = if one_line {
            start.fold(f32::MAX, f32::min)
        } else {
            0.0
        };
        let left = glyphs.clone().map(|glyph| glyph.x).fold(f32::MAX, f32::min);
        let right = glyphs.map(|glyph| glyph.x + glyph.w).fold(0.0, f32::max);
        let (left, right) = (left - start, right - start);
        Some(if level.is_rtl() {
            (row, right, left)
        } else {
            (row, left, right)
        })
    })
}

/// Where the caret stands beside the letter before the byte `column` of the
/// line `line` of `text`, on the side that letter ends at.
fn after_letter(text: &str, one_line: bool, line: usize, column: usize) -> Option<(usize, f32)> {
    let before = &text.split('\n').nth(line)?[..column];
    let from = before.char_indices().next_back()?.0;
    letter_drawn(text, one_line, line, (from, column)).map(|(row, _, end)| (row, end))
}

/// ⌘ and `letter` pressed, and let go of.
fn command_once(letter: &str, shift: bool) -> Vec<Event> {
    let mut events = command_letter(letter).to_vec();
    if shift {
        let both = keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT;
        events[0] = Event::Keyboard(keyboard::Event::ModifiersChanged(both));
        if let Event::Keyboard(keyboard::Event::KeyPressed { modifiers, .. }) = &mut events[1] {
            *modifiers = both;
        }
    }
    events.push(iced_test::simulator::release_key(keyboard::Key::Character(
        letter.into(),
    )));
    let none = keyboard::Modifiers::default();
    events.push(Event::Keyboard(keyboard::Event::ModifiersChanged(none)));
    events
}

/// `text` committed by an input method.
fn committed(text: &str) -> Event {
    use iced::advanced::input_method::Event as Ime;
    Event::InputMethod(Ime::Commit(text.into()))
}

/// `text` shown by an input method as what it is composing.
fn composed(text: &str) -> Event {
    use iced::advanced::input_method::Event as Ime;
    Event::InputMethod(Ime::Preedit(text.into(), Some(text.len()..text.len())))
}

// "baby" typed at the end of a Hebrew line came in at the right of the caret,
// which stayed at the line's end, letters away from the one just typed; a
// Hebrew word at the end of an English one at its left. An edit leaves the
// caret beside the letter it follows.
#[test]
fn an_edit_leaves_the_caret_beside_the_letter_before_it() {
    let mut words: Vec<(String, bool, usize, f32)> = rows_with_a_turned_end();
    for one_line in [false, true] {
        for text in ["אני אוהב ", "Hello ", "12 שיר, "] {
            words.push((text.to_string(), one_line, 0, 0.0));
        }
    }
    for (text, one_line, ..) in words {
        // At the end of the text, by the key that goes there.
        let at_the_end = |text: &str| {
            let mut field = Held::new(text, one_line);
            field.send((BOX / 2.0, LINE / 2.0), &click());
            field.press_key(Named::ArrowDown);
            field
        };
        let check = |field: &Held, now: &str, why: &str| {
            let why = format!("{text:?}, one line {one_line}, {why}");
            assert_eq!(field.text(), now, "{why}");
            let there = after_letter(now, one_line, 0, now.len()).expect(&why);
            assert_caret_at(caret_of(&field.window, &why), there, &why);
        };
        for word in ["baby", "שלום", "2!", " על x"] {
            let whole = format!("{text}{word}");
            let mut field = at_the_end(&text);
            for (at, letter) in word.char_indices() {
                field.send((-40.0, 0.0), &[typed(&letter.to_string())]);
                let now = format!("{text}{}", &word[..at + letter.len_utf8()]);
                check(&field, &now, &format!("{letter:?} of {word:?} typed"));
            }
            // Elsewhere, and back by undos and redos, one for each letter.
            let ends = word.char_indices().map(|(at, _)| text.len() + at);
            let ends: Vec<usize> = ends.chain([whole.len()]).collect();
            let undone = ends[..ends.len() - 1].iter().rev();
            let steps = undone.map(|end| (false, end));
            for (shift, &end) in steps.chain(ends[1..].iter().map(|end| (true, end))) {
                field.press_key(Named::ArrowUp);
                field.send((-40.0, 0.0), &command_once("z", shift));
                let why = format!("{word:?} typed, ⌘Z, ⇧ {shift}");
                check(&field, &whole[..end], &why);
            }
            for (at, letter) in word.char_indices().rev() {
                field.press_key(Named::Backspace);
                let now = format!("{text}{}", &word[..at]);
                check(&field, &now, &format!("{letter:?} of {word:?}, ⌫"));
            }

            let mut field = at_the_end(&text);
            field.window.board = Board(Some(word.to_string()));
            field.send((-40.0, 0.0), &command_once("v", false));
            check(&field, &whole, &format!("{word:?} pasted"));

            let mut field = at_the_end(&text);
            field.send((-40.0, 0.0), &[composed(word)]);
            check(&field, &text, &format!("{word:?} composed"));
            // Where what is composed is shown.
            let there = field.window.composes.expect("an input method's place");
            let (_, x) = after_letter(&text, one_line, 0, text.len()).expect("a letter");
            let away = there.x - TEXT_X - x;
            assert!(away.abs() <= 1.0, "{text:?}, {one_line}: {away}");
            field.send((-40.0, 0.0), &[composed(""), committed(word)]);
            check(&field, &whole, &format!("{word:?} committed"));

            // Marked from the start of the word on, and cut.
            let mut field = at_the_end(&whole);
            let shift = keyboard::Modifiers::SHIFT;
            let back = if field.reads_from_the_right() {
                Named::ArrowRight
            } else {
                Named::ArrowLeft
            };
            for _ in word.chars() {
                let mut events = with_shift(back, true);
                events.insert(0, Event::Keyboard(keyboard::Event::ModifiersChanged(shift)));
                let none = keyboard::Modifiers::default();
                events.push(Event::Keyboard(keyboard::Event::ModifiersChanged(none)));
                field.send((-40.0, 0.0), &events);
            }
            field.send((-40.0, 0.0), &command_once("x", false));
            check(&field, &text, &format!("{word:?} cut"));
        }
    }
}

// A letter deleted in front of the caret leaves it where it was drawn: beside
// the letter before it, or, where a click or an arrow had it, at the other
// side of the word.
#[test]
fn a_letter_deleted_in_front_of_the_caret_leaves_it_where_it_was() {
    let (hello, song) = (width("Hello "), width("שיר"));
    for one_line in [false, true] {
        for (text, clicked, less, x) in [
            // Beside the "ר", which the arrow comes to in the word.
            ("Hello שירא", None, "Hello שיר", hello),
            // At the right of the word: the arrow over the letter after it,
            // and clicks there.
            ("Hello שירx", None, "Hello שיר", hello + song),
            ("Hello שיר ", None, "Hello שיר", hello + song),
            (
                "Hello שיר ok",
                Some(hello + song + 1.0),
                "Hello שירok",
                hello + song,
            ),
            // Before its first letter, whose place the next one takes.
            (
                "Hello שירא",
                Some(width("Hello שירא") - 2.0),
                "Hello ירא",
                width("Hello ירא"),
            ),
            // After the space, on the way back to the word's start.
            ("Hello שיר", Some(hello - 1.0), "Hello יר", hello),
        ] {
            let mut field = Held::new(text, one_line);
            match clicked {
                Some(x) => field.send((x, LINE / 2.0), &click()),
                None => {
                    field.send((BOX / 2.0, LINE / 2.0), &click());
                    field.press_key(Named::ArrowDown);
                    field.press_key(Named::ArrowLeft);
                }
            }
            let why = format!("{text:?} to {less:?}, one line {one_line}, {clicked:?}");
            field.press_key(Named::Delete);
            assert_eq!(field.text(), less, "{why}");
            assert_caret_at(caret_of(&field.window, &why), (0, x), &why);
        }
    }
}

// In a text of one direction the caret has one place, and a key that leaves
// it there is no move: the blink goes on, as it does without an edit before.
#[test]
fn a_key_that_moves_nothing_after_a_letter_typed_leaves_the_blink() {
    for (text, letter) in [("Hello", "x"), ("שיר", "א"), ("歌詞", "愛"), ("", "é")] {
        let mut window = window();
        let mut name = text.to_string();
        let at = Point::new(TEXT_X + 120.0, MIDDLE);
        let mut send = |name: &mut String, events: &[Event], now| {
            let (messages, _) = window.run(field(name), at, events, now);
            if let Some(text) = input_of(messages) {
                *name = text;
            }
            drawn_along(&window, MIDDLE as u32, |pixel| near(pixel, Studio::ACCENT)).len()
        };
        for _ in 0..9 {
            tick();
        }
        let now = tick();
        send(&mut name, &click(), now);
        send(&mut name, &[key(Named::ArrowDown)], now);
        send(&mut name, &[typed(letter)], now);
        assert_eq!(name, format!("{text}{letter}"));
        assert_eq!(send(&mut name, &[], now + 100 * MS), 1, "{text}");
        // Its other half, in which it is not shown.
        let hidden = now + 700 * MS;
        assert_eq!(
            send(&mut name, &[key(Named::ArrowDown)], hidden),
            0,
            "{text}"
        );
    }
}

// Where a word is broken over two rows, the letter the caret follows is at
// the end of the first: it was drawn at the start of the next. Home goes to
// the start of the row it is on.
#[test]
fn a_letter_deleted_where_a_word_is_broken_leaves_the_caret_on_its_row() {
    let text = format!("שיר {}", "i".repeat(150));
    let row_of = |n: usize| {
        letter_drawn(&text, false, 0, (n, n + 1))
            .expect("a letter")
            .0
    };
    let first = "שיר ".len();
    let broken = (first + 1..text.len()).find(|&n| row_of(n) > row_of(n - 1) && row_of(n - 1) > 0);
    let broken = broken.expect("a word over two rows");
    let row = row_of(broken - 1);

    let mut field = Held::new(&text, false);
    field.send((BOX / 2.0, LINE / 2.0), &click());
    for _ in 0..3 {
        field.press_key(Named::ArrowDown);
    }
    // Back in a text read from the right.
    for _ in broken + 1..text.len() {
        field.press_key(Named::ArrowRight);
    }
    field.press_key(Named::Backspace);
    let left = &text[..text.len() - 1];
    assert_eq!(field.text(), left);
    assert_eq!(field.content.cursor().position.column, broken);
    let there = after_letter(left, false, 0, broken).expect("a letter");
    assert_eq!(there.0, row);
    assert_caret_at(caret_of(&field.window, &"⌫"), there, "⌫");

    field.press_key(Named::Home);
    let start = (row, BOX - caret::MARGIN);
    assert_caret_at(caret_of(&field.window, &"Home"), start, "Home");
}

// The same for whatever is typed, pasted, committed and deleted wherever the
// caret came to by a key or a click, in lines of both directions over several
// rows and words broken over two.
#[test]
fn whatever_is_edited_in_lines_of_both_directions_has_the_caret_at_it() {
    use crate::ui::random_pages::Random;
    const WORDS: [&str; 12] = [
        "baby",
        "ok",
        "12",
        "3.5",
        "שיר",
        "אהבה",
        "שכר",
        "!",
        " ",
        ", ",
        "ישראליםישראליםישראלים",
        "communicationscommunications",
    ];
    let long = ["Home שיר ", "שיר baby ", "12 שלום ", "ok אהבה yes"];
    let mut checked = 0;
    for seed in 0..24 {
        let mut random = Random::new(seed);
        let one_line = seed % 2 == 0;
        // The last two do not fit a field of one line, which would scroll.
        let words = &WORDS[..WORDS.len() - 2 * usize::from(one_line)];
        let mut field = Held::new(random.of(&long), one_line);
        field.send((BOX / 2.0, LINE / 2.0), &click());
        field.press_key(Named::ArrowDown);
        let mut word = String::new();
        for step in 0..40 {
            let was = field.text();
            let full = if one_line {
                width(&was) > BOX - 60.0
            } else {
                was.len() > 200
            };
            // Elsewhere, now and then.
            if random.below(6) == 0 {
                let keys = [Named::ArrowLeft, Named::ArrowRight, Named::ArrowUp];
                if random.below(2) == 0 {
                    let key = random.of(&keys);
                    for _ in 0..random.below(5) {
                        field.press_key(key);
                    }
                } else {
                    let (x, y) = (random.below(BOX as usize), random.below(60));
                    field.send((x as f32, y as f32), &click());
                }
                word.clear();
            }
            let act = random.below(if full { 2 } else { 12 });
            let (what, put_in) = match act {
                0 | 1 => {
                    field.press_key(Named::Backspace);
                    ("⌫", String::new())
                }
                2 if !full => {
                    let whole = random.of(words);
                    field.window.board = Board(Some(whole.to_string()));
                    field.send((-40.0, 0.0), &command_once("v", false));
                    ("⌘V", whole.to_string())
                }
                3 => {
                    let whole = random.of(words);
                    field.send((-40.0, 0.0), &[composed(whole)]);
                    field.send((-40.0, 0.0), &[composed(""), committed(whole)]);
                    ("a commit", whole.to_string())
                }
                _ => {
                    if word.is_empty() {
                        word = random.of(words).chars().rev().collect();
                    }
                    let letter = word.pop().expect("a letter").to_string();
                    field.send((-40.0, 0.0), &[typed(&letter)]);
                    ("typed", letter)
                }
            };
            let now = field.text();
            if now == was {
                continue;
            }
            // Where the caret is in the text: where what is between the two
            // was put in, which may be several places in "aa".
            let taken = was.len() + put_in.len() - now.len();
            let ends = now.char_indices().map(|(at, _)| at).chain([now.len()]);
            let places = ends.filter(|&end| {
                let Some(from) = end.checked_sub(put_in.len()) else {
                    return false;
                };
                let rest = was.as_bytes();
                now.as_bytes()[from..end] == *put_in.as_bytes()
                    && rest[..from] == now.as_bytes()[..from]
                    && rest[from + taken..] == now.as_bytes()[end..]
            });
            let there: Option<Vec<(usize, f32)>> = places
                .map(|end| after_letter(&now, one_line, 0, end))
                .collect();
            let both_ways = |text: &str| {
                let hebrew = |c: char| ('א'..='ת').contains(&c);
                text.chars().any(hebrew) && text.chars().any(|c| c.is_ascii_alphanumeric())
            };
            // None after a space that a full row does not show, nor at the
            // text's start.
            let Some(there) = there.filter(|_| both_ways(&now)) else {
                continue;
            };
            let why = format!(
                "seed {seed}, step {step}, one line {one_line}, {what} {put_in:?}: {was:?} to {now:?}"
            );
            let (row, left) = caret_of(&field.window, &why);
            let x = left + caret::WIDTH / 2.0;
            // The field's end keeps the room for it, after a space past that.
            let last = BOX - caret::MARGIN + caret::WIDTH / 2.0;
            let at_it = |&(on, end): &(usize, f32)| on == row && (x - end.min(last)).abs() <= 1.6;
            assert!(
                there.iter().any(at_it),
                "{why}: on {row} at {x}, not {there:?}"
            );
            checked += 1;
        }
    }
    assert!(checked > 400, "{checked}");
}

// Spaces typed after a word that fills its row stay on that row, whether it
// has room to show them or not, and the caret with them, as in Chrome: the
// third without room began the next row, and the word typed after them stood
// in from its margin.
#[test]
fn spaces_typed_at_the_end_of_a_full_row_begin_no_row() {
    for (letter, from_the_right) in [("W", false), ("ש", true)] {
        let room = BOX - caret::MARGIN;
        let word = letter.repeat((room / width(letter)) as usize);
        let whole = width(&word);
        assert!(whole + 3.0 * width(" ") > room, "{whole} of {room}");
        let mut field = Held::new(&word, false);
        field.send((BOX / 2.0, LINE / 2.0), &click());
        field.press_key(Named::ArrowDown);
        for spaces in 1..=6 {
            field.send((-40.0, 0.0), &[typed(" ")]);
            let why = format!("{letter}, {spaces} spaces");
            let (row, at) = caret_of(&field.window, &why);
            assert_eq!(row, 0, "{why}");
            let past = if from_the_right {
                room - whole - at
            } else {
                at - whole
            };
            // After the spaces shown, of which one may stick out.
            let most = room - whole + width(" ") + 2.0;
            assert!(-2.0 <= past && past <= most, "{why}: {past}");
        }
        field.send((-40.0, 0.0), &[typed(letter)]);
        let x = if from_the_right {
            room - width(letter)
        } else {
            width(letter)
        };
        assert_caret_at(caret_of(&field.window, &letter), (1, x), letter);
    }
}

// Home and End of a row that a word too long for one goes on in, clicked at
// either of its ends: it starts where the one above ends.
#[test]
fn home_and_end_stay_in_the_row_of_a_long_word_that_was_clicked() {
    let end = BOX - caret::MARGIN;
    for text in [
        format!("שיר baby {}", "communications".repeat(4)),
        format!("Home שיר {}", "אהבה".repeat(16)),
    ] {
        // The first of the word's rows is full.
        for x in [-2.0, 2.0, 60.0, end - 12.0, end + 4.0] {
            for named in [Named::Home, Named::End] {
                let why = format!("{text}, {named:?}, clicked at {x}");
                let mut held = Held::new(&text, false);
                held.send((x, LINE * 1.5), &click());
                held.press_key(named);
                assert_eq!(caret_of(&held.window, &why).0, 1, "{why}");
            }
        }
    }
}

// By words, by lines, over several rows and as the field scrolls, too: a
// drag from the middle word of "Hello" and two Hebrew ones past the right end
// took the other of the two, which is left of it.
#[test]
fn drags_by_words_lines_and_rows_go_past_a_word_that_reads_the_other_way() {
    let last = hebrew_over("baby", 14.0);
    let over = last.strip_suffix("baby").expect("its last word");
    let end = BOX - caret::MARGIN;
    let baby = end - width("baby");
    let twice = "Hello שיר יפה";
    let whole = width(twice);
    let ok = "12 שיר ok";
    // The middle of a word that begins after `before` letters' width.
    let middle = |before: &str, word: &str| width(before) + width(word) / 2.0;
    let (song, pretty) = (middle("Hello יפה ", "שיר"), middle("Hello ", "יפה"));
    type Way<'a> = (&'a str, bool, usize, f32, f32, &'a str);
    let ways: Vec<Way<'_>> = [false, true]
        .into_iter()
        .flat_map(|one_line| {
            let left = if one_line { 0.0 } else { end - width(ok) };
            let right = left + width(ok);
            let in_ok = left + width("o");
            [
                (twice, one_line, 0, song, whole + 4.0, "שיר"),
                (twice, one_line, 0, pretty, whole + 4.0, "שיר יפה"),
                (twice, one_line, 0, song, -4.0, "Hello שיר"),
                (twice, one_line, 0, width("He"), whole + 4.0, twice),
                (ok, one_line, 0, in_ok, left - 4.0, "ok"),
                (ok, one_line, 0, in_ok, right + 4.0, ok),
                (ok, one_line, 0, right - 4.0, right + 4.0, "12"),
                // On the half of a word's first or last letter that is at a
                // word which reads the other way.
                (
                    twice,
                    one_line,
                    0,
                    pretty,
                    width("Hello") - 1.0,
                    "Hello שיר יפה",
                ),
                (twice, one_line, 0, song, width("Hello ") + 1.0, "שיר יפה"),
                (
                    ok,
                    one_line,
                    0,
                    right - 4.0,
                    right - width("12 ") - 1.0,
                    "12 שיר",
                ),
                (
                    ok,
                    one_line,
                    0,
                    right - 4.0,
                    right - width("12 שיר") + 1.0,
                    "12 שיר",
                ),
                (ok, one_line, 0, right - 4.0, left + width("ok") - 1.0, ok),
            ]
        })
        .chain([
            (last.as_str(), false, 1, baby + 14.0, end + 4.0, "baby"),
            (last.as_str(), false, 1, baby + 14.0, baby - 4.0, "baby"),
            (last.as_str(), false, 1, baby - 4.0, end + 4.0, "baby"),
        ])
        .collect();
    let [press, release] = click();
    for (text, one_line, row, from, to, marked) in ways {
        let y = LINE * (row as f32 + 0.5);
        let why = format!("{text}, one line {one_line}, {from} to {to}");
        let mut held = Held::new(text, one_line);
        let twice = [press.clone(), release.clone(), press.clone()];
        held.send((from, y), &twice);
        held.send((to, y), &[]);
        held.send((to, y), std::slice::from_ref(&release));
        assert_eq!(held.marked(), marked, "{why}, by words");
        let mut held = Held::new(text, one_line);
        let thrice = [&twice[..2], &twice[..]].concat();
        held.send((from, y), &thrice);
        held.send((to, y), &[]);
        held.send((to, y), std::slice::from_ref(&release));
        assert_eq!(held.marked(), text, "{why}, by lines");
    }

    // Over the row above "baby": from its middle, and from past its sides.
    let y = |row: f32| LINE * (row + 0.5);
    let above = |marked: &str| format!("{over}{marked}");
    for (from, marked) in [
        (baby + width("ba").ceil(), "ba"),
        (baby - 4.0, "baby"),
        (end + 4.0, ""),
    ] {
        for way in [
            [(from, y(1.0)), (end + 4.0, y(0.0))],
            [(end + 4.0, y(0.0)), (from, y(1.0))],
        ] {
            let mut held = Held::new(&last, false);
            held.drag(&way);
            assert_eq!(held.marked(), above(marked), "{way:?}");
        }
    }

    // Held above a field of three rows until it is scrolled to its start,
    // and below it until it is at its end again.
    let rows = format!("{}{}", "Home\n".repeat(9), hebrew_over("baby", 12.0));
    let mut content = Content::with_text(&rows);
    let mut window = window();
    let mut send = |content: &mut Content, at: Point, events: &[Event]| {
        let (messages, _) = window.run(prose_lines(content, 3.0), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
    };
    let past_the_end = Point::new(TEXT_X + end + 4.0, LINE_TOP + 2.5 * 16.0);
    let start = Point::new(TEXT_X, LINE_TOP + 1.0);
    send(&mut content, start, &click());
    for named in [Named::ArrowDown; 12] {
        send(&mut content, start, &[key(named)]);
    }
    send(&mut content, past_the_end, std::slice::from_ref(&press));
    for (y, before) in [(LINE_TOP - 40.0, true), (LINE_TOP + 90.0, false)] {
        for _ in 0..20 {
            send(&mut content, Point::new(TEXT_X, y), &[]);
        }
        let marked = content.selection().unwrap_or_default();
        let all = if before {
            rows.strip_suffix("baby")
        } else {
            Some("baby")
        };
        assert_eq!(Some(marked.as_str()), all, "held at {y}");
    }
}

// What is marked begins at the edge between two letters where the drag was
// pressed, and ends at the one it was let go at, wherever these are: in a row
// of words of both directions, each edge is one of the places Chrome takes it
// for.
#[test]
fn a_drag_marks_from_the_edge_it_was_pressed_at_to_the_one_it_ends_at() {
    for (line, text) in BOTH_WAYS.iter().enumerate() {
        let letters = both_ways_letters(line);
        let count = letters.len();
        let from_the_right = !text.starts_with('H');
        // The letters from the left, and the first and last of the word of
        // the other direction that each is in.
        let mut seen: Vec<usize> = (0..count).collect();
        seen.sort_by(|a, b| {
            let left = |n: usize| letters[n].0.min(letters[n].1);
            left(*a).total_cmp(&left(*b))
        });
        let turned = |n: usize| (letters[n].0 > letters[n].1) != from_the_right;
        let word = |n: usize| {
            let first = (0..n).rev().take_while(|n| turned(*n)).count();
            let last = (n + 1..count).take_while(|n| turned(*n)).count();
            (n - first, n + last)
        };
        let word_of = |edge: usize| word(seen[edge]);
        // The place of the text at the edge `edge`, counted from the left,
        // with the drag's other end at the edge `other`.
        let place = |edge: usize, other: usize| -> usize {
            let left = edge.checked_sub(1).map(|n| seen[n]);
            let right = seen.get(edge).copied();
            let starts_left = |n: usize| letters[n].0 < letters[n].1;
            let side = |n: usize, at_the_left: bool| n + usize::from(starts_left(n) != at_the_left);
            let near = [left.map(|n| (n, false)), right.map(|n| (n, true))];
            let of_the_row = near.into_iter().flatten().find(|(n, _)| !turned(*n));
            let of_a_word = near.into_iter().flatten().find(|(n, _)| turned(*n));
            if let Some((n, at_the_left)) = of_a_word {
                let (first, last) = word(n);
                let is_in = |n: &usize| (first..=last).contains(&seen[*n]);
                let inside =
                    |edge: usize| edge > 0 && edge < count && is_in(&(edge - 1)) && is_in(&edge);
                if inside(edge) || inside(other) && word_of(other) == (first, last) {
                    return side(n, at_the_left);
                }
            }
            match of_the_row {
                Some((n, at_the_left)) => side(n, at_the_left),
                None if (edge == 0) == from_the_right => count,
                None => 0,
            }
        };
        // iced takes a click at the whole pixel left of it.
        let x = |edge: usize| match edge.checked_sub(1).map(|n| letters[seen[n]]) {
            None => letters[seen[0]].0.min(letters[seen[0]].1) - 4.0,
            Some((start, end)) if edge == count => start.max(end) + 4.0,
            Some((start, end)) => start.max(end).ceil(),
        };
        let y = LINE * (line as f32 + 0.5);
        for (from, to) in (0..=count).flat_map(|from| (0..=count).map(move |to| (from, to))) {
            let mut held = Held::new(&BOTH_WAYS.join("\n"), false);
            held.drag(&[(x(from), y), (x(to), y)]);
            let (base, end) = if from == to {
                (0, 0)
            } else {
                (place(from, to), place(to, from))
            };
            let marked: String = text
                .chars()
                .take(base.max(end))
                .skip(base.min(end))
                .collect();
            assert_eq!(held.marked(), marked, "{text}: {from} to {to}");
        }
    }
}

// A row that wraps before a word too long for one ends with its space, which
// is after the row's last word as the row reads: it stood on the other side of
// a word that reads the other way, and so did the caret after it.
#[test]
fn the_space_a_row_ends_with_is_after_its_last_word_as_the_row_reads() {
    let end = BOX - caret::MARGIN;
    let y = LINE / 2.0;
    for (row, long, start, way) in [
        ("שיר baby ", "communications".repeat(4), end, -1.0),
        ("Home שיר ", "אהבה".repeat(16), 0.0, 1.0),
    ] {
        let text = format!("{row}{long}");
        let x = |letters: &str| start + way * width(letters);
        let last_word = row.trim_end();
        let clicked = |at: f32| {
            let mut held = Held::new(&text, false);
            held.send((at, y), &click());
            held
        };
        let mut held = clicked(x(row) + way * 9.0);
        assert_caret_at(caret_of(&held.window, &row), (0, x(row)), "past the row");
        held.send((0.0, y), &[typed("1")]);
        assert_eq!(held.text(), format!("{row}1{long}"));

        let mut held = clicked(x(last_word) + way);
        assert_caret_at(
            caret_of(&held.window, &row),
            (0, x(last_word)),
            "by the word",
        );
        held.send((0.0, y), &[typed("x")]);
        assert_eq!(held.text(), format!("{last_word}x {long}"));

        let mut held = clicked(start + way * 2.0);
        held.press_key(Named::End);
        assert_caret_at(caret_of(&held.window, &row), (0, x(row)), "End");
        held.drag(&[(start - way * 2.0, y), (x(row) + way * 9.0, y)]);
        assert_eq!(held.marked(), row);
        // Under the letters.
        let below = (LINE_TOP + LINE) as u32 - 1;
        let empty = held.window.pixel(TEXT_X as u32 + 120, below);
        let drawn = drawn_along(&held.window, below, |pixel| pixel != empty);
        let (left, right) = (start.min(x(row)), start.max(x(row)));
        let [(from, to)] = drawn[..] else {
            panic!("{row}: {drawn:?}");
        };
        assert!(
            (from - left).abs() <= 1.0 && (to - right).abs() <= 1.0,
            "{row}: {drawn:?}"
        );
    }
}

// The history goes by what the owner will have made of a drag it has yet to
// perform: from where that one was pressed, not from its place of the text,
// which "baby" alone in a row of a Hebrew paragraph has at both its ends.
#[test]
fn an_undo_in_the_events_of_a_drag_past_a_word_finds_the_text_it_left() {
    let text = hebrew_over("baby", 14.0);
    let mut held = Held::new(&text, false);
    let (end, y) = (BOX - caret::MARGIN, LINE * 1.5);
    let [press, release] = click();
    held.send((end + 4.0, y), &[press]);
    let middle = (end - width("by")).ceil();
    let typed_and_taken_out = [release, typed("x"), key(Named::Backspace)];
    held.send((middle, y), &typed_and_taken_out);
    let left = text.strip_suffix("by").expect("its end");
    assert_eq!(held.text(), left);
    held.send((middle, y), &command_z(false));
    assert_eq!(held.text(), format!("{left}x"));
}

// A name its owner changes under a drag in hand, whose press was at a byte
// that starts no letter of the new one.
#[test]
fn a_drag_goes_on_in_a_name_changed_under_it() {
    let mut held = Held::new("abcd", true);
    let y = LINE / 2.0;
    held.send((width("a").ceil(), y), &click()[..1]);
    for name in ["שיר", "ok", "", "Hello שיר"] {
        held.name = Some(name.to_string());
        for x in [-4.0, 9.0, BOX - 10.0] {
            held.send((x, y), &[]);
            assert_eq!(held.text(), name);
        }
    }
}

/// A double click at a word's start selects that word alone, as on
/// macOS: iced's field took the word before the position too ("four five"
/// for a click on the "f" of "five"). A double click inside a word, and a
/// drag after it, select whole words still.
#[test]
fn a_double_click_at_a_words_start_selects_that_word_alone() {
    let value = "one two three four five six";
    let double = [
        press(mouse::Button::Left),
        release(mouse::Button::Left),
        press(mouse::Button::Left),
        release(mouse::Button::Left),
    ];
    let t0 = Instant::now();
    // Just inside the "f" of "five": the position at the word's start.
    let mut window = window();
    let start = Point::new(TEXT_X + width("one two three four ") + 1.0, MIDDLE);
    window.run(field(value), start, &double, t0);
    let (messages, _) = window.run(field(value), start, &[typed("X")], t0);
    assert_eq!(
        input_of(messages).as_deref(),
        Some("one two three four X six")
    );
    // In the middle of a word: that word.
    let mut window = self::window();
    let middle = Point::new(TEXT_X + width("one two thr"), MIDDLE);
    window.run(field(value), middle, &double, t0);
    let (messages, _) = window.run(field(value), middle, &[typed("X")], t0);
    assert_eq!(
        input_of(messages).as_deref(),
        Some("one two X four five six")
    );
    // Held after the double click and dragged on to "six": the words from
    // "five" to it, not "four".
    let mut window = self::window();
    window.run(
        field(value),
        start,
        &[
            press(mouse::Button::Left),
            release(mouse::Button::Left),
            press(mouse::Button::Left),
        ],
        t0,
    );
    let six = Point::new(TEXT_X + width("one two three four five si"), MIDDLE);
    window.run(field(value), six, &[release(mouse::Button::Left)], t0);
    let (messages, _) = window.run(field(value), six, &[typed("X")], t0);
    assert_eq!(input_of(messages).as_deref(), Some("one two three four X"));
}

// ------------------------------------------------------------------- menu

#[test]
fn the_menu_offers_what_macos_offered() {
    use Item::*;
    assert_eq!(toolbar::items(true, true, true), vec![Cut, Copy, Paste]);
    assert_eq!(toolbar::items(true, true, false), vec![Cut, Copy]);
    assert_eq!(toolbar::items(true, false, true), vec![Paste]);
    assert_eq!(toolbar::items(true, false, false), vec![]);
    // Read-only: Copy only, never Select All.
    assert_eq!(toolbar::items(false, true, true), vec![Copy]);
    assert_eq!(toolbar::items(false, false, true), vec![]);
    assert_eq!(
        [Cut, Copy, Paste].map(Item::label),
        ["Cut", "Copy", "Paste"]
    );
}

#[test]
fn the_menu_opens_at_the_click_inside_the_window_less_eight() {
    let window = Size::new(400.0, 200.0);
    let size = toolbar::size(3);
    assert_eq!(size.width, 222.0);
    // Each item a whole-pixel line (SkParagraph's) between its padding.
    let line = super::toolbar_face::label_face().line_height;
    assert_eq!(line, line.round());
    assert_eq!(size.height, 12.0 + 3.0 * (2.0 + line + 5.0));
    // Where there is room: its top left at the click.
    assert_eq!(
        toolbar::place(Point::new(50.0, 40.0), size, window),
        Point::new(50.0, 40.0)
    );
    // Near the right and bottom edges: moved in to 8 from them.
    let at = toolbar::place(Point::new(350.0, 180.0), size, window);
    assert_eq!(at.x, 400.0 - 8.0 - 222.0);
    assert!((at.y - (200.0 - 8.0 - size.height)).abs() < 1e-3);
}

#[test]
fn a_right_click_selects_the_word_under_it_as_icu_bounds_words() {
    let value = Value::new("go to https://example.com/x now");
    // In a word, on either side of a glyph's middle.
    assert_eq!(input::word_at(&value, 1, false), (0, 2));
    assert_eq!(input::word_at(&value, 2, true), (0, 2));
    // A dot between letters joins them (`MidNumLet`).
    assert_eq!(input::word_at(&value, 17, false), (14, 25));
    // "https" ends at the colon, which (before a slash) is a word of its
    // own, as is a space.
    assert_eq!(input::word_at(&value, 10, false), (6, 11));
    assert_eq!(input::word_at(&value, 11, false), (11, 12));
    assert_eq!(input::word_at(&value, 2, false), (2, 3));
    // Past the end of the text (even upstream of the last glyph): the
    // caret at the end.
    assert_eq!(input::word_at(&value, value.len(), true), (31, 31));

    let lines = ["first line".to_string(), String::new(), "last".to_string()];
    let at = |line, column| Position { line, column };
    assert_eq!(
        editor::word_at(&lines, 0, 2, false),
        Some((at(0, 0), at(0, 5)))
    );
    // Upstream at a line's end: its last word.
    assert_eq!(
        editor::word_at(&lines, 0, 10, true),
        Some((at(0, 6), at(0, 10)))
    );
    // An empty line: its line break.
    assert_eq!(
        editor::word_at(&lines, 1, 0, false),
        Some((at(1, 0), at(2, 0)))
    );
    // Past the end of the text.
    assert_eq!(editor::word_at(&lines, 2, 4, true), None);
}

#[test]
fn copy_puts_the_right_clicked_word_on_the_clipboard_and_closes_the_menu() {
    let mut window = window();
    let value = "alpha beta gamma";
    let anchor = Point::new(TEXT_X + width("alpha be"), MIDDLE);
    let (messages, _) = window.run(field(value), anchor, &right_click(), Instant::now());
    assert!(
        messages.is_empty(),
        "the word is selected in the field: {messages:?}"
    );
    // An empty clipboard: Cut and Copy.
    let menu = toolbar::place(anchor, toolbar::size(2), window.size);
    let below = Point::new(menu.x + 100.0, menu.y + toolbar::size(2).height - 3.0);
    window.run(field(value), Point::new(390.0, 190.0), &[], Instant::now());
    assert!(near(
        window.pixel(below.x as u32, below.y as u32),
        over(toolbar::BACKGROUND, BACKGROUND)
    ));
    let copy = item_point(anchor, 2, 1, window.size);
    let (messages, _) = window.run(field(value), copy, &click(), Instant::now());
    assert!(messages.is_empty());
    assert_eq!(window.board.0.as_deref(), Some("beta"));
    // Gone.
    window.run(field(value), Point::new(390.0, 190.0), &[], Instant::now());
    assert!(near(
        window.pixel(below.x as u32, below.y as u32),
        BACKGROUND
    ));
}

#[test]
fn cut_and_paste_change_the_text_as_flutters_did() {
    let value = "alpha beta gamma";
    let anchor = Point::new(TEXT_X + width("alpha be"), MIDDLE);

    let mut window = window();
    window.board = Board(Some("Z".into()));
    window.run(field(value), anchor, &right_click(), Instant::now());
    let cut = item_point(anchor, 3, 0, window.size);
    let (messages, _) = window.run(field(value), cut, &click(), Instant::now());
    assert_eq!(messages, vec![Msg::Input("alpha  gamma".into())]);
    assert_eq!(window.board.0.as_deref(), Some("beta"));

    let mut window = self::window();
    window.board = Board(Some("Z".into()));
    window.run(field(value), anchor, &right_click(), Instant::now());
    let paste = item_point(anchor, 3, 2, window.size);
    let (messages, _) = window.run(field(value), paste, &click(), Instant::now());
    assert_eq!(messages, vec![Msg::Input("alpha Z gamma".into())]);

    // Past the end of the text: the caret at the end, so Paste alone, which
    // appends.
    let mut window = self::window();
    window.board = Board(Some("!".into()));
    let past = Point::new(TEXT_X + width(value) + 20.0, MIDDLE);
    window.run(field(value), past, &right_click(), Instant::now());
    let paste = item_point(past, 1, 0, window.size);
    let (messages, _) = window.run(field(value), paste, &click(), Instant::now());
    assert_eq!(messages, vec![Msg::Input("alpha beta gamma!".into())]);
}

// A pasted U+2029 (no control character) stayed in a name's field and was
// drawn as nothing: "Long name\u{2029}copy" read "Long namecopy" there, and
// was saved "Long name copy". A pasted line feed was dropped, "Long
// namecopy" saved as shown. A paste takes each break as a space, as the
// save does, by ⌘V and by the menu's Paste.
#[test]
fn a_paste_puts_a_space_for_each_break_or_tab() {
    for (pasted, shown) in [
        ("name\u{2029}copy", "Long name copy"),
        ("name\ncopy", "Long name copy"),
        ("name\r\ncopy", "Long name copy"),
        // A form feed breaks a line as U+2028 does (`name::is_line_break`).
        ("name\u{C}copy", "Long name copy"),
        ("name\u{2028}copy\u{7}!", "Long name copy!"),
        // A tab, a space between words in a name, as a break is. Dropped
        // with the other control characters, "Lead\tvox" was saved as
        // "Leadvox".
        ("Lead\tvox", "Long Lead vox"),
        ("name\u{2028}copy\t!", "Long name copy !"),
    ] {
        // ⌘V with the caret at the end.
        let mut window = window();
        window.board = Board(Some(pasted.into()));
        let end = Point::new(TEXT_X + width("Long ") + 20.0, MIDDLE);
        window.run(field("Long "), end, &click(), Instant::now());
        let (messages, _) = window.run(field("Long "), end, &command_letter("v"), Instant::now());
        assert_eq!(input_of(messages).as_deref(), Some(shown), "⌘V {pasted:?}");

        // The menu's Paste, past the end of the text.
        let mut window = self::window();
        window.board = Board(Some(pasted.into()));
        window.run(field("Long "), end, &right_click(), Instant::now());
        let paste = item_point(end, 1, 0, window.size);
        let (messages, _) = window.run(field("Long "), paste, &click(), Instant::now());
        assert_eq!(
            input_of(messages).as_deref(),
            Some(shown),
            "Paste {pasted:?}"
        );
    }
}

// Text an input method committed (an accent held, the Character Viewer,
// a CJK one) went in as it came, a U+2029 or a line feed kept in the
// name and drawn as nothing; a U+2028 or a U+2029 a key typed was kept
// too. Each goes in as a paste does, its breaks spaces.
#[test]
fn a_break_an_input_method_commits_or_a_key_types_goes_in_as_a_space() {
    use iced::advanced::input_method;
    let end = Point::new(TEXT_X + width("Long ") + 20.0, MIDDLE);
    for (committed, shown) in [
        ("name\u{2029}copy", "Long name copy"),
        ("name\ncopy", "Long name copy"),
        ("é\u{2028}", "Long é "),
    ] {
        let mut window = window();
        window.run(field("Long "), end, &click(), Instant::now());
        let commit = Event::InputMethod(input_method::Event::Commit(committed.into()));
        let (messages, _) = window.run(field("Long "), end, &[commit], Instant::now());
        assert_eq!(input_of(messages).as_deref(), Some(shown), "{committed:?}");
    }
    for typed_break in ["\u{2028}", "\u{2029}"] {
        let mut window = window();
        window.run(field("Long"), end, &click(), Instant::now());
        let (messages, _) = window.run(field("Long"), end, &[typed(typed_break)], Instant::now());
        assert_eq!(
            input_of(messages).as_deref(),
            Some("Long "),
            "{typed_break:?}"
        );
    }
}

#[test]
fn a_right_click_on_the_selection_keeps_it() {
    let mut window = window();
    let value = "alpha beta gamma";
    let anchor = Point::new(TEXT_X + width("alpha be"), MIDDLE);
    window.run(field(value), anchor, &click(), Instant::now());
    window.run(
        field(value),
        anchor,
        &[
            Event::Keyboard(keyboard::Event::ModifiersChanged(
                keyboard::Modifiers::COMMAND,
            )),
            iced_test::simulator::press_key(keyboard::Key::Character("a".into()), None),
            Event::Keyboard(keyboard::Event::ModifiersChanged(
                keyboard::Modifiers::default(),
            )),
        ],
        Instant::now(),
    );
    window.run(field(value), anchor, &right_click(), Instant::now());
    let copy = item_point(anchor, 2, 1, window.size);
    window.run(field(value), copy, &click(), Instant::now());
    assert_eq!(window.board.0.as_deref(), Some(value));
}

#[test]
fn escape_closes_the_menu_and_goes_no_further() {
    use crate::ui::core::widgets::confirm_dialog::{self, DialogState, StudioPrompt};

    let state = DialogState::new(StudioPrompt::new("Rename").initial("Old song"));
    let mut window = Window::new(Size::new(1024.0, 768.0));
    // The prompt's field, in the 400-wide card centred in the window.
    let field_y = {
        let mut ui = iced_test::simulator(state.view());
        let field = ui.find("Old song").expect("the field").bounds();
        field.y + field.height / 2.0
    };
    let on_word = Point::new((1024.0 - 400.0) / 2.0 + 23.0 + 13.0 + 10.0 + 4.0, field_y);
    // On screen: a dialog takes no press before.
    for at in confirm_dialog::testing::first_frames(Instant::now()) {
        window.run(state.view(), on_word, &[], at);
    }
    let (messages, _) = window.run(state.view(), on_word, &right_click(), Instant::now());
    assert!(messages.is_empty());
    // The first Escape closes the menu only; the second cancels the dialog.
    let (messages, statuses) = window.run(state.view(), on_word, &[escape()], Instant::now());
    assert_eq!(messages, Vec::<confirm_dialog::Message>::new());
    assert_eq!(statuses, vec![event::Status::Captured]);
    let (messages, _) = window.run(state.view(), on_word, &[escape()], Instant::now());
    assert_eq!(messages, vec![confirm_dialog::Message::Cancel]);
}

#[test]
fn a_press_elsewhere_closes_the_menu_and_goes_on() {
    let view = |value| -> Element<'_, Msg> {
        column![
            field(value),
            Space::new().height(80),
            button("Elsewhere")
                .on_press(Msg::Tap)
                .width(Length::Fixed(120.0)),
        ]
        .into()
    };
    let mut window = window();
    let value = "alpha beta";
    let anchor = Point::new(TEXT_X + 3.0, MIDDLE);
    window.run(view(value), anchor, &right_click(), Instant::now());
    // The button sits under the menu's end, left of its items: pressing it
    // closes the menu and presses the button.
    let button = Point::new(10.0, 20.0 + 26.0 + 80.0 + 10.0);
    let (messages, _) = window.run(view(value), button, &click(), Instant::now());
    assert_eq!(messages, vec![Msg::Tap]);
    let copy = item_point(anchor, 2, 1, window.size);
    window.run(view(value), copy, &click(), Instant::now());
    assert_eq!(window.board.0, None, "no menu left to copy with");
}

#[test]
fn an_item_under_the_pointer_fills_with_the_primary_color() {
    let mut window = window();
    let value = "alpha beta";
    let anchor = Point::new(TEXT_X + 3.0, MIDDLE);
    window.run(field(value), anchor, &right_click(), Instant::now());
    let copy = item_point(anchor, 2, 1, window.size);
    window.run(field(value), copy, &[], Instant::now());
    let menu = toolbar::place(anchor, toolbar::size(2), window.size);
    let row_y = menu.y + toolbar::PADDING + 1.5 * toolbar::item_height();
    // At the row's right end, past its label: the fill.
    let fill = window.pixel((menu.x + toolbar::WIDTH - 10.0) as u32, row_y as u32);
    assert!(near(fill, toolbar::HOVER), "{fill:?}");
    // The other row is not filled.
    let other = window.pixel(
        (menu.x + toolbar::WIDTH - 10.0) as u32,
        (row_y - toolbar::item_height()) as u32,
    );
    assert!(!near(other, toolbar::HOVER), "{other:?}");
}

#[test]
fn a_held_item_fades_to_seven_tenths_and_back_never_cutting_a_run_short() {
    let mut fade = toolbar::Fade::default();
    let t0 = Instant::now();
    assert_eq!(fade.opacity(t0), 1.0);
    fade.hold(true);
    // The run starts at the next frame and takes 120 ms.
    fade.advance(t0);
    let mid = fade.opacity(t0 + 60 * MS);
    assert!(mid < 1.0 && mid > 0.7, "{mid}");
    // Let go halfway: the run finishes first...
    fade.hold(false);
    assert!((fade.opacity(t0 + 120 * MS) - 0.7).abs() < 1e-4);
    fade.advance(t0 + 120 * MS);
    // ...then the way back starts at the next frame, over 180 ms.
    fade.advance(t0 + 136 * MS);
    let back = fade.opacity(t0 + 136 * MS + 90 * MS);
    assert!(back > 0.7 && back < 1.0, "{back}");
    assert!((fade.opacity(t0 + 136 * MS + 180 * MS) - 1.0).abs() < 1e-4);
}

// ----------------------------------------------------------------- editor

/// A multi-line studio field over `content` at (20, 20), with the studio
/// inset and 14 px lines.
fn prose(content: &Content, read_only: bool) -> Element<'_, Msg> {
    container(
        text_editor(content)
            .on_action(Msg::Edit)
            .read_only(read_only)
            .size(14)
            .line_height(1.0)
            .padding(theme::FIELD_PADDING)
            .caret_color(Studio::ACCENT),
    )
    .width(280)
    .padding(Padding {
        top: 20.0,
        left: 20.0,
        ..Padding::ZERO
    })
    .into()
}

#[test]
fn a_right_click_in_a_multi_line_field_selects_the_word_on_its_line() {
    let content = Content::with_text("first line\nsecond word here");
    let mut window = window();
    let anchor = Point::new(TEXT_X + width("second wo"), LINE_TOP + LINE + 7.0);
    let (messages, _) = window.run(
        prose(&content, false),
        anchor,
        &right_click(),
        Instant::now(),
    );
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(content.selection().as_deref(), Some("word"));
    let cut = item_point(anchor, 2, 0, window.size);
    let (messages, _) = window.run(prose(&content, false), cut, &click(), Instant::now());
    assert_eq!(messages, vec![Msg::Edit(Action::Edit(Edit::Delete))]);
    assert_eq!(window.board.0.as_deref(), Some("word"));
}

// The breaks of a word processor (U+2029, U+0085) ended no line in a field
// of several lines and were drawn as nothing; before words read the other
// way they stopped the app, from the library too.
#[test]
fn a_break_of_another_app_ends_a_line_in_a_field_of_several_lines() {
    let breaks = [
        "\u{2029}", "\u{85}", "\u{1c}", "\u{2028}", "\u{c}", "\r\n", "\r",
    ];
    let (chorus, hebrew) = ("Chorus", "שיר יפה");
    let end = Point::new(TEXT_X + 1.0, LINE_TOP + 7.0);
    for (first, second) in [(chorus, hebrew), (hebrew, chorus)] {
        for br in breaks {
            let copied = format!("{first}{br}{second}");
            let lines = format!("{first}\n{second}");
            let commit =
                Event::InputMethod(iced::advanced::input_method::Event::Commit(copied.clone()));
            // ⌘V, the menu's Paste, and what an input method hands over.
            for way in 0..3 {
                let (mut window, _) = both_ways();
                window.board = Board(Some(copied.clone()));
                let mut content = Content::new();
                edit_prose(&mut window, &mut content, end, &click());
                match way {
                    0 => edit_prose(&mut window, &mut content, end, &command_letter("v")),
                    1 => {
                        edit_prose(&mut window, &mut content, end, &right_click());
                        let paste = item_point(end, 1, 0, window.size);
                        edit_prose(&mut window, &mut content, paste, &click());
                    }
                    _ => edit_prose(
                        &mut window,
                        &mut content,
                        end,
                        std::slice::from_ref(&commit),
                    ),
                }
                assert_eq!(content.text(), lines, "{copied:?}, way {way}");
            }
            // One the library holds is shown, and gone through, as it is.
            let (mut window, _) = both_ways();
            let mut content = Content::with_text(&copied);
            put_caret(&mut window, &mut content, 0, 0);
            for _ in 0..copied.chars().count() {
                let keys = [Named::ArrowRight, Named::ArrowDown];
                press_each(&mut window, &mut content, &keys, false);
            }
            press_each(
                &mut window,
                &mut content,
                &[Named::ArrowUp, Named::Home],
                true,
            );
            assert_eq!(content.text(), copied);
        }
    }
}

/// A double click at a word's start in a multi-line field selects that
/// word alone, as the single-line field's does: iced's editor took the word
/// before it too ("alpha beta" for a click on the "b" of "beta"), on any
/// line. Inside a word, that word; past the end of the text, the last word.
#[test]
fn a_double_click_at_a_words_start_in_a_multi_line_field_selects_that_word_alone() {
    let double_click = |content: &mut Content, at: Point| {
        let mut window = window();
        // Each press handled, and its published actions performed, before
        // the next comes, as the app's run loop does.
        for _ in 0..2 {
            let (messages, _) = window.run(prose(content, false), at, &click(), tick());
            for message in messages {
                if let Msg::Edit(action) = message {
                    content.perform(action);
                }
            }
        }
        content.selection()
    };
    let mut content = Content::with_text("alpha beta gamma\nAline one");
    let start = Point::new(TEXT_X + width("alpha ") + 1.0, MIDDLE);
    assert_eq!(double_click(&mut content, start).as_deref(), Some("beta"));
    let second = Point::new(TEXT_X + width("Aline ") + 1.0, LINE_TOP + LINE + 7.0);
    assert_eq!(double_click(&mut content, second).as_deref(), Some("one"));
    let middle = Point::new(TEXT_X + width("alpha beta ga"), MIDDLE);
    assert_eq!(double_click(&mut content, middle).as_deref(), Some("gamma"));
    let past = Point::new(TEXT_X + 200.0, LINE_TOP + LINE + 7.0);
    assert_eq!(double_click(&mut content, past).as_deref(), Some("one"));
}

/// A ⇧-click in a multi-line field grows the selection to it, as a macOS
/// text view's and the single-line field's do: from the caret; after a
/// double click, from the word's end farther from the click, so the word
/// stays selected, and by whole words, as a Mac's grows a word selection
/// (it grew by characters, ending in a word); a ⇧-drag carries its end
/// on, by words too after a double click. iced's editor put the caret at
/// the click.
#[test]
fn a_shift_click_in_a_multi_line_field_grows_the_selection_to_it() {
    let shift = |down: bool| {
        Event::Keyboard(keyboard::Event::ModifiersChanged(if down {
            keyboard::Modifiers::SHIFT
        } else {
            keyboard::Modifiers::empty()
        }))
    };
    let mut content = Content::with_text("alpha beta gamma\nsecond line here");
    let mut window = window();
    // Each press handled, and what it published performed, before the next.
    let run = |window: &mut Window, content: &mut Content, at: Point, events: &[Event]| {
        let (messages, _) = window.run(prose(content, false), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
    };
    let second = |text: &str| Point::new(TEXT_X + width(text), LINE_TOP + LINE + 7.0);
    let first = |text: &str| Point::new(TEXT_X + width(text), MIDDLE);
    // From the caret after "alpha" to after "second".
    run(&mut window, &mut content, first("alpha"), &click());
    let [down, up] = click();
    let shift_click = [shift(true), down.clone(), up.clone(), shift(false)];
    run(&mut window, &mut content, second("second"), &shift_click);
    assert_eq!(content.selection().as_deref(), Some(" beta gamma\nsecond"));
    // Further back than the selection's start: it grows from its end.
    run(&mut window, &mut content, first("al"), &shift_click);
    assert_eq!(
        content.selection().as_deref(),
        Some("pha beta gamma\nsecond")
    );

    // A double click on "beta", then a ⇧-click in "gamma" and one in
    // "alpha": the word stays in the selection, which grows by words.
    let beta = first("alpha be");
    let mut window = self::window();
    for _ in 0..2 {
        run(&mut window, &mut content, beta, &click());
    }
    assert_eq!(content.selection().as_deref(), Some("beta"));
    run(
        &mut window,
        &mut content,
        first("alpha beta gam"),
        &shift_click,
    );
    assert_eq!(content.selection().as_deref(), Some("beta gamma"));
    run(&mut window, &mut content, first("al"), &shift_click);
    assert_eq!(content.selection().as_deref(), Some("alpha beta gamma"));
    // A ⇧-drag after a double click grows by words as it goes, the word
    // kept, back past it too.
    let mut window = self::window();
    for _ in 0..2 {
        run(&mut window, &mut content, beta, &click());
    }
    run(
        &mut window,
        &mut content,
        first("alpha beta ga"),
        &[shift(true), down.clone()],
    );
    assert_eq!(content.selection().as_deref(), Some("beta gamma"));
    run(&mut window, &mut content, second("sec"), &[]);
    assert_eq!(content.selection().as_deref(), Some("beta gamma\nsecond"));
    run(&mut window, &mut content, first("al"), &[]);
    assert_eq!(content.selection().as_deref(), Some("alpha beta"));
    run(
        &mut window,
        &mut content,
        first("al"),
        &[up.clone(), shift(false)],
    );
    // A key's selection grows by characters again.
    run(
        &mut window,
        &mut content,
        first("al"),
        &held(keyboard::Modifiers::SHIFT, Named::ArrowRight),
    );
    run(
        &mut window,
        &mut content,
        first("alpha beta ga"),
        &shift_click,
    );
    assert_eq!(content.selection().as_deref(), Some("lpha beta ga"));

    // A ⇧-drag: the selection's end follows the pointer from the press.
    let mut window = self::window();
    run(&mut window, &mut content, first("alpha"), &click());
    run(
        &mut window,
        &mut content,
        first("alpha beta"),
        &[shift(true), down],
    );
    assert_eq!(content.selection().as_deref(), Some(" beta"));
    run(&mut window, &mut content, second("sec"), &[]);
    run(
        &mut window,
        &mut content,
        second("sec"),
        &[up, shift(false)],
    );
    assert_eq!(content.selection().as_deref(), Some(" beta gamma\nsec"));
}

/// A ⇧-click after a triple click grows the line's selection to it: the
/// line stays selected whole, and it grows by whole lines. The ⇧-click
/// grew it from where the line was clicked (iced's cursor for a line
/// selection), which dropped the line's start.
#[test]
fn a_shift_click_after_a_triple_click_keeps_the_whole_line_selected() {
    let mut content = Content::with_text("alpha beta gamma\nsecond line here\nthird one");
    let mut window = window();
    let run = |window: &mut Window, content: &mut Content, at: Point, events: &[Event]| {
        let (messages, _) = window.run(prose(content, false), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
    };
    let line = |n: f32, text: &str| Point::new(TEXT_X + width(text), LINE_TOP + LINE * n + 7.0);
    for _ in 0..3 {
        run(&mut window, &mut content, line(1.0, "second li"), &click());
    }
    assert_eq!(content.selection().as_deref(), Some("second line here"));
    let shift = |modifiers| Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers));
    let [down, up] = click();
    let shift_click = [
        shift(keyboard::Modifiers::SHIFT),
        down,
        up,
        shift(keyboard::Modifiers::empty()),
    ];
    run(&mut window, &mut content, line(2.0, "third"), &shift_click);
    assert_eq!(
        content.selection().as_deref(),
        Some("second line here\nthird one")
    );
}

impl Window {
    /// What the fields in `view` last asked the view around them to show.
    fn requests<'a, M>(&mut self, view: impl Into<Element<'a, M>>) -> Vec<show_on_screen::Request> {
        let mut ui = UserInterface::build(
            view,
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut take = show_on_screen::Take::default();
        ui.operate(&self.renderer, &mut take);
        self.cache = ui.into_cache();
        take.0
    }
}

/// A selection grown by the keyboard asks the view around to show the
/// line its moving end is on. One ending at a line's start was shown by
/// the line above it (iced's highlight has nothing on its last line), and
/// one of a line break alone by the field's first line.
#[test]
fn a_keyboard_selection_reveals_the_line_its_moving_end_is_on() {
    let mut content = Content::with_text("line zero\nline one\nline two\nline three");
    let mut window = window();
    let at = Point::new(TEXT_X + 1.0, MIDDLE);
    let run = |window: &mut Window, content: &mut Content, events: &[Event]| {
        let (messages, _) = window.run(prose(content, false), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        // The frame that lays out what the owner did, after which the
        // field asks.
        window.run(prose(content, false), at, &[], tick());
    };
    // The top of what the field asks to show at once.
    let jumped = |window: &mut Window, content: &Content| -> f32 {
        let requests = window.requests(prose(content, false));
        let jump = requests.iter().find(|r| !r.animate).expect("a jump");
        jump.rect.y
    };
    run(&mut window, &mut content, &click());
    let shift = keyboard::Modifiers::SHIFT;
    let none = keyboard::Modifiers::empty();
    // The caret on each line, for where its line box lies.
    let mut caret_tops = Vec::new();
    for _ in 0..3 {
        run(&mut window, &mut content, &held(none, Named::ArrowDown));
        caret_tops.push(jumped(&mut window, &content) + caret::OVERHANG);
    }
    let top_of = |line: usize| caret_tops[line - 1];

    // The caret put at `column` of `line` (as an empty selection there: a
    // move without one keeps the selection before).
    let caret_at = |content: &mut Content, line, column| {
        let at = Position { line, column };
        content.move_to(editor::Cursor {
            position: at,
            selection: Some(at),
        });
    };

    // From line one's start, ⇧↓ to line two's start.
    caret_at(&mut content, 1, 0);
    run(&mut window, &mut content, &held(shift, Named::ArrowDown));
    assert_eq!(content.selection().as_deref(), Some("line one\n"));
    assert_eq!(jumped(&mut window, &content), top_of(2));
    // From line one's end, ⇧→ over its line break alone.
    caret_at(&mut content, 1, "line one".len());
    run(&mut window, &mut content, &held(shift, Named::ArrowRight));
    assert_eq!(content.selection().as_deref(), Some("\n"));
    assert_eq!(jumped(&mut window, &content), top_of(2));
    // Back from line three's start over line two's break: line two.
    caret_at(&mut content, 3, 0);
    run(&mut window, &mut content, &held(shift, Named::ArrowLeft));
    assert_eq!(content.selection().as_deref(), Some("\n"));
    assert_eq!(jumped(&mut window, &content), top_of(2));
}

#[test]
fn a_read_only_field_selects_and_copies_and_shows_no_caret() {
    let content = Content::with_text("https://example.com/download");
    let mut window = window();
    window.board = Board(Some("x".into()));
    // A click focuses it: no caret.
    let at = Point::new(TEXT_X + width("https://ex"), MIDDLE);
    window.run(prose(&content, true), at, &click(), Instant::now());
    window.run(prose(&content, true), at, &[], Instant::now());
    for x in TEXT_X as u32..(TEXT_X + width("https://example.com/download")) as u32 {
        assert!(
            !near(window.pixel(x, LINE_TOP as u32 + 7), Studio::ACCENT),
            "x {x}"
        );
    }
    // The menu offers Copy alone, which copies the word.
    window.run(prose(&content, true), at, &right_click(), Instant::now());
    let copy = item_point(at, 1, 0, window.size);
    window.run(prose(&content, true), copy, &click(), Instant::now());
    assert_eq!(window.board.0.as_deref(), Some("example.com"));
}

#[test]
fn a_multi_line_field_wraps_its_text_short_of_its_width_by_the_carets_room() {
    let text = "aaa bbb";
    let full = width(text);
    let height = |w: f32| {
        let content = Content::with_text(text);
        let id = iced::widget::Id::unique();
        let mut ui = iced_test::simulator(Element::from(
            container(
                text_editor::<Msg>(&content)
                    .id(id.clone())
                    .on_action(Msg::Edit)
                    .font(font::REGULAR)
                    .size(14)
                    .line_height(1.0)
                    .padding(0),
            )
            .width(w),
        ));
        ui.find(id).expect("the field").bounds().height
    };
    // Room for the line but not for the caret after it: two lines.
    assert_eq!(height(full + 2.0), 28.0);
    assert_eq!(height(full + caret::MARGIN + 0.5), 14.0);
}

#[test]
fn a_word_longer_than_a_multi_line_fields_line_breaks_inside_it() {
    // A pasted URL or ID ran on in one line past the field, the dialog
    // round it and the window's edge: iced's editor wraps at words only.
    let content = Content::with_text(&format!("A note: {}", "A".repeat(300)));
    let mut window = window();
    window.run(prose(&content, false), Point::ORIGIN, &[], Instant::now());
    // The field is 260 wide at (20, 20): nothing is drawn right of it.
    for y in LINE_TOP as u32..(LINE_TOP + 3.0 * LINE) as u32 {
        for x in 282..400 {
            assert!(near(window.pixel(x, y), BACKGROUND), "({x}, {y})");
        }
    }
    let id = iced::widget::Id::unique();
    let mut ui = iced_test::simulator(Element::from(
        container(
            text_editor::<Msg>(&content)
                .id(id.clone())
                .on_action(Msg::Edit)
                .font(font::REGULAR)
                .size(14)
                .line_height(1.0)
                .padding(0),
        )
        .width(260),
    ));
    // "A note:" on the first line, the word across the next ten or more.
    let height = ui.find(id).expect("the field").bounds().height;
    assert!(height >= 11.0 * LINE, "{height}");
}

#[test]
fn a_multi_line_field_draws_the_caret_on_its_line() {
    let content = Content::with_text("one\ntwo");
    let mut window = window();
    // A click after "two" puts the caret at the end of the second line.
    let at = Point::new(TEXT_X + 150.0, LINE_TOP + LINE + 7.0);
    let (messages, _) = window.run(prose(&content, false), at, &click(), tick());
    let mut content = content;
    for message in messages {
        if let Msg::Edit(action) = message {
            content.perform(action);
        }
    }
    window.run(prose(&content, false), at, &[], tick());
    let x = (TEXT_X + width("two")).round() as u32;
    let top = (LINE_TOP + LINE) as u32;
    for y in top + 1..top + LINE as u32 - 1 {
        assert!(near(window.pixel(x, y), Studio::ACCENT), "({x}, {y})");
    }
    // Not on the first line.
    assert!(!near(window.pixel(x, LINE_TOP as u32 + 7), Studio::ACCENT));
}

/// [`prose`] with 14 px lines at 1.4.
fn prose_at_1_4(content: &Content) -> Element<'_, Msg> {
    container(
        text_editor(content)
            .on_action(Msg::Edit)
            .font(font::REGULAR)
            .size(14)
            .line_height(1.4)
            .padding(theme::FIELD_PADDING)
            .caret_color(Studio::ACCENT),
    )
    .width(280)
    .padding(Padding {
        top: 20.0,
        left: 20.0,
        ..Padding::ZERO
    })
    .into()
}

/// Runs [`prose_at_1_4`] over `content` with `events` at `at`, performing
/// what it publishes.
fn edit_at_1_4(window: &mut Window, content: &mut Content, at: Point, events: &[Event]) {
    let (messages, _) = window.run(prose_at_1_4(content), at, events, tick());
    for message in messages {
        if let Msg::Edit(action) = message {
            content.perform(action);
        }
    }
}

#[test]
fn a_multi_line_fields_caret_and_selection_lie_on_skparagraphs_lines() {
    // 14 px at 1.4: iced's editor puts each line 19.6 below the last, but
    // SkParagraph's are 20 tall, which the text is laid out and drawn on:
    // the fifth line's top is 80 down, not 78.4, and the caret and the
    // selection lie on it.
    let line = 20.0;
    let top = LINE_TOP + 4.0 * line;
    let mut content = Content::with_text("a\nb\nc\nd\nend");
    let mut window = window();
    // A click after "end" puts the caret at the end of the fifth line.
    let after = Point::new(TEXT_X + 150.0, top + line / 2.0);
    edit_at_1_4(&mut window, &mut content, after, &click());
    edit_at_1_4(&mut window, &mut content, after, &[]);
    let x = (TEXT_X + width("end")).round() as u32;
    for y in top as u32 + 1..(top + line) as u32 - 1 {
        assert!(near(window.pixel(x, y), Studio::ACCENT), "({x}, {y})");
    }
    // A pixel above it (where iced's line began) and below it are not.
    assert!(!near(window.pixel(x, top as u32 - 3), Studio::ACCENT));
    assert!(!near(
        window.pixel(x, (top + line) as u32 + 2),
        Studio::ACCENT
    ));

    // A right-click on "end" selects it, on the same line.
    let on_end = Point::new(TEXT_X + 4.0, top + line / 2.0);
    edit_at_1_4(&mut window, &mut content, on_end, &right_click());
    assert_eq!(content.selection().as_deref(), Some("end"));
    edit_at_1_4(&mut window, &mut content, on_end, &[escape()]);
    let field = window.pixel((TEXT_X + 100.0) as u32, top as u32 + 1);
    let selected = window.pixel(TEXT_X as u32 + 2, top as u32 + 1);
    assert!(!near(selected, field), "{selected:?} on {field:?}");
    // Under "d", above the line, nothing (iced's selection began at 78.4).
    let above = window.pixel(TEXT_X as u32 + 2, top as u32 - 2);
    assert!(near(above, field), "{above:?} on {field:?}");
}

// ------------------------------------------------------------ the scroll

/// Reads the first single-line field's scroll.
struct ReadScroll(Option<f32>);

impl iced::advanced::widget::Operation for ReadScroll {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation)) {
        operate(self);
    }

    fn custom(
        &mut self,
        _id: Option<&iced::widget::Id>,
        _bounds: iced::Rectangle,
        state: &mut dyn std::any::Any,
    ) {
        if let Some(state) = state.downcast_ref::<input::State>() {
            self.0.get_or_insert(state.scroll_offset());
        }
    }
}

impl Window {
    /// How far the single-line field in `view` has its text scrolled, as
    /// last drawn.
    fn scroll<'a, M>(&mut self, view: impl Into<Element<'a, M>>) -> f32 {
        let mut ui = UserInterface::build(
            view,
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut read = ReadScroll(None);
        ui.operate(&self.renderer, &mut read);
        self.cache = ui.into_cache();
        read.0.expect("a single-line field")
    }
}

/// The field's text box: 240 wide (the 260 field less its inset).
const BOX: f32 = 240.0;

fn typed(text: &str) -> Event {
    iced_test::simulator::press_key(keyboard::Key::Character(text.into()), Some(text.into()))
}

/// A letter pressed with ⌃ held, as AppKit sends it: `letter` as the key
/// and the control character it makes as the text.
#[cfg(target_os = "macos")]
fn control_typed(letter: &str, text: &str) -> Event {
    let key = keyboard::Key::Character(letter.into());
    let mut pressed = iced_test::simulator::press_key(key, Some(text.into()));
    if let Event::Keyboard(keyboard::Event::KeyPressed { modifiers, .. }) = &mut pressed {
        *modifiers = keyboard::Modifiers::CTRL;
    }
    pressed
}

fn key(named: Named) -> Event {
    iced_test::simulator::press_key(keyboard::Key::Named(named), None)
}

fn command() -> Event {
    Event::Keyboard(keyboard::Event::ModifiersChanged(
        keyboard::Modifiers::COMMAND,
    ))
}

/// The text the field published last among `messages`, if any.
fn input_of(messages: Vec<Msg>) -> Option<String> {
    messages.into_iter().rev().find_map(|m| match m {
        Msg::Input(text) => Some(text),
        _ => None,
    })
}

/// The longest run of a's the box holds with the caret's room after it.
fn filler() -> String {
    let mut text = String::from("a");
    while width(&format!("{text}a")) + caret::MARGIN < BOX {
        text.push('a');
    }
    text
}

/// Where the caret at the end of `text` is revealed: its right edge (2 px
/// wide, from the glyph edge on, on a pixel) on the box's.
fn revealed_end(text: &str) -> f32 {
    let left = (TEXT_X + width(text)).round() - TEXT_X;
    left + caret::WIDTH - BOX
}

/// The field holding the filler, clicked at its end, then `more` typed
/// there at `t0` (one frame): the text, after the frame that shows it.
fn type_past_the_end(window: &mut Window, more: &str, t0: Instant) -> String {
    let text = filler();
    let at = Point::new(TEXT_X + width(&text) + 1.0, MIDDLE);
    window.run(field(&text), at, &click(), t0 - 300 * MS);
    window.run(field(&text), at, &[], t0 - 200 * MS);
    let keys: Vec<Event> = more.chars().map(|c| typed(&c.to_string())).collect();
    let (messages, _) = window.run(field(&text), at, &keys, t0);
    input_of(messages).expect("typed")
}

#[test]
fn typing_past_the_edge_scrolls_only_as_far_as_shows_the_caret_over_100_ms() {
    caret::set_scale_factor(1.0);
    let mut window = window();
    let at = Point::new(150.0, MIDDLE);
    // The frames' clock starts now. The caret's blink restarts at the
    // keys', t0 (`caret::blink_from`), and the frames within 500 ms of it
    // find it shown.
    let t0 = Instant::now();
    let text = type_past_the_end(&mut window, "WW", t0);
    // The frame that showed it, still unscrolled; then the run's first
    // frame...
    assert_eq!(window.scroll(field(&text)), 0.0);
    let t1 = t0 + 16 * MS;
    window.run(field(&text), at, &[], t1);
    assert_eq!(window.scroll(field(&text)), 0.0);
    // ...half way on fastOutSlowIn...
    let to = revealed_end(&text);
    assert!(
        to > 0.0 && to < width("WW"),
        "only as far as the caret: {to}"
    );
    window.run(field(&text), at, &[], t1 + 50 * MS);
    let half = to * Curve::FastOutSlowIn.transform(0.5);
    assert!((window.scroll(field(&text)) - half).abs() < 0.01);
    // ...and there after 100 ms.
    window.run(field(&text), at, &[], t1 + 100 * MS);
    assert!((window.scroll(field(&text)) - to).abs() < 0.01);
    // The caret on the box's last two pixels, over the text.
    let x = (TEXT_X + BOX) as u32;
    assert!(near(
        window.pixel(x - 1, LINE_TOP as u32 + 7),
        Studio::ACCENT
    ));
    assert!(near(
        window.pixel(x - 2, LINE_TOP as u32 + 7),
        Studio::ACCENT
    ));

    // The focus going elsewhere puts the text back at its start at once,
    // as an unfocused AppKit field shows it: Flutter's stayed at its end,
    // and a long name went on showing its last words.
    let away = Point::new(10.0, 150.0);
    window.run(field(&text), away, &click(), t1 + 300 * MS);
    assert_eq!(window.scroll(field(&text)), 0.0);
    window.run(field(&text), away, &[], t1 + 400 * MS);
    assert_eq!(window.scroll(field(&text)), 0.0);
    // A click back in puts the caret where it lands, which is in view:
    // nothing moves. End takes it back to the end, revealed.
    window.run(field(&text), at, &click(), t1 + 1000 * MS);
    window.run(field(&text), at, &[], t1 + 1016 * MS);
    window.run(field(&text), at, &[], t1 + 1200 * MS);
    assert_eq!(window.scroll(field(&text)), 0.0);
    window.run(field(&text), at, &[key(Named::End)], t1 + 1300 * MS);
    assert!((window.scroll(field(&text)) - to).abs() < 0.01);
    // Escape takes the focus too, and the text back to its start.
    window.run(field(&text), at, &[key(Named::Escape)], t1 + 1400 * MS);
    assert_eq!(window.scroll(field(&text)), 0.0);
}

#[test]
fn deleting_at_the_end_slides_the_text_back_into_range() {
    caret::set_scale_factor(1.0);
    let mut window = window();
    let at = Point::new(150.0, MIDDLE);
    let t0 = Instant::now() + 1000 * MS;
    let text = type_past_the_end(&mut window, "WWW", t0);
    window.run(field(&text), at, &[], t0 + 16 * MS);
    window.run(field(&text), at, &[], t0 + 200 * MS);
    let before = window.scroll(field(&text));
    assert!((before - revealed_end(&text)).abs() < 0.01);

    let (messages, _) = window.run(field(&text), at, &[key(Named::Backspace)], t0 + 300 * MS);
    let text = input_of(messages).expect("deleted");
    let max = width(&text) + caret::MARGIN - BOX;
    assert!(before > max, "out of range");
    // Out of range for the frame that shows the edit, then back over
    // 100 ms.
    assert_eq!(window.scroll(field(&text)), before);
    let t1 = t0 + 316 * MS;
    window.run(field(&text), at, &[], t1);
    assert_eq!(window.scroll(field(&text)), before);
    window.run(field(&text), at, &[], t1 + 50 * MS);
    let half = before + (max - before) * Curve::FastOutSlowIn.transform(0.5);
    assert!((window.scroll(field(&text)) - half).abs() < 0.01);
    window.run(field(&text), at, &[], t1 + 100 * MS);
    assert!((window.scroll(field(&text)) - max).abs() < 0.01);
}

#[test]
fn a_keyboard_move_reveals_the_caret_at_once() {
    caret::set_scale_factor(1.0);
    let mut window = window();
    let at = Point::new(150.0, MIDDLE);
    let t0 = Instant::now() + 1000 * MS;
    let text = type_past_the_end(&mut window, "WWWW", t0);
    window.run(field(&text), at, &[], t0 + 16 * MS);
    window.run(field(&text), at, &[], t0 + 200 * MS);
    let end = window.scroll(field(&text));
    assert!(end > 0.0);
    // Home (on macOS it scrolls alone; elsewhere it takes the caret
    // along): at once, in the frame of the key.
    window.run(field(&text), at, &[key(Named::Home)], t0 + 300 * MS);
    assert_eq!(window.scroll(field(&text)), 0.0);
    // End: back to the end, at once.
    window.run(field(&text), at, &[key(Named::End)], t0 + 400 * MS);
    let back = window.scroll(field(&text));
    assert!((back - end).abs() < 0.01, "{back} {end}");
    // Select All shows the selection's end, at once.
    window.run(field(&text), at, &[key(Named::Home)], t0 + 500 * MS);
    window.run(field(&text), at, &[command(), typed("a")], t0 + 600 * MS);
    let back = window.scroll(field(&text));
    assert!((back - end).abs() < 0.01, "{back} {end}");
}

/// ⌘Z (⇧⌘Z with `shift`) as winit reports it: ⌘ (and ⇧) held, the key
/// pressed with them and no text, the keys let go.
fn command_z(shift: bool) -> [Event; 3] {
    let held = if shift {
        keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT
    } else {
        keyboard::Modifiers::COMMAND
    };
    let key = keyboard::Key::Character(if shift { "Z" } else { "z" }.into());
    [
        Event::Keyboard(keyboard::Event::ModifiersChanged(held)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyZ),
            location: keyboard::Location::Standard,
            modifiers: held,
            text: None,
            repeat: false,
        }),
        Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::empty(),
        )),
    ]
}

/// ⌘Z takes the edits back one step at a time and ⇧⌘Z puts them back, in
/// a one-line field: each letter here is a step of its own, the caret moved
/// between them (a run of typing is one step: `undo`).
#[test]
fn command_z_undoes_and_shift_command_z_redoes_in_a_one_line_field() {
    let mut window = window();
    let at = Point::new(TEXT_X + 1.0, MIDDLE);
    let t0 = Instant::now();
    window.run(field(""), at, &click(), t0);
    let mut text = String::new();
    let step = |window: &mut Window, events: &[Event], text: &mut String| {
        let (messages, _) = window.run(field(text), at, events, t0);
        if let Some(changed) = input_of(messages) {
            *text = changed;
        }
    };
    step(&mut window, &[typed("a")], &mut text);
    step(&mut window, &[key(Named::ArrowLeft), typed("b")], &mut text);
    step(
        &mut window,
        &[key(Named::ArrowRight), typed("c")],
        &mut text,
    );
    assert_eq!(text, "bac");
    let (undo, redo) = (command_z(false), command_z(true));
    let mut seen = Vec::new();
    for _ in 0..4 {
        step(&mut window, &undo, &mut text);
        seen.push(text.clone());
    }
    assert_eq!(seen, ["ba", "a", "", ""], "and no z typed");
    step(&mut window, &redo, &mut text);
    step(&mut window, &redo, &mut text);
    assert_eq!(text, "ba");
    // The caret came back with the text, after the change redone ("b"),
    // where that edit left it: typing goes on there. It went where the
    // later ⌘Z had left it (the end, where "c" had been).
    step(&mut window, &[typed("d")], &mut text);
    assert_eq!(text, "bda");
}

/// The same in a multi-line field, whose owner performs each edit: the
/// whole text is put back, then its caret.
#[test]
fn command_z_undoes_and_shift_command_z_redoes_in_a_multi_line_field() {
    let mut window = window();
    let mut content = Content::new();
    let at = Point::new(TEXT_X + 1.0, MIDDLE);
    let run = |window: &mut Window, content: &mut Content, events: &[Event]| {
        let (messages, _) = window.run(prose(content, false), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
    };
    run(&mut window, &mut content, &click());
    run(&mut window, &mut content, &[typed("a")]);
    run(&mut window, &mut content, &[key(Named::Enter)]);
    run(&mut window, &mut content, &[key(Named::ArrowUp)]);
    run(&mut window, &mut content, &[typed("b")]);
    assert_eq!(content.text(), "ba\n");
    let (undo, redo) = (command_z(false), command_z(true));
    run(&mut window, &mut content, &undo);
    assert_eq!(content.text(), "a\n");
    // Its caret is put back where the text was, on the next frame.
    run(&mut window, &mut content, &[]);
    run(&mut window, &mut content, &[typed("c")]);
    assert_eq!(content.text(), "ca\n");
    run(&mut window, &mut content, &undo);
    assert_eq!(content.text(), "a\n");
    run(&mut window, &mut content, &undo);
    assert_eq!(content.text(), "", "a run of typing, one step");
    run(&mut window, &mut content, &redo);
    run(&mut window, &mut content, &redo);
    assert_eq!(content.text(), "ca\n");
    run(&mut window, &mut content, &[]);
    // A text the owner puts in from outside leaves nothing to undo.
    content = Content::with_text("another note");
    run(&mut window, &mut content, &undo);
    assert_eq!(content.text(), "another note");
}

/// `letter` pressed with ⌘ held (⌃ off macOS), as winit reports it.
fn command_letter(letter: &str) -> [Event; 3] {
    let key = keyboard::Key::Character(letter.into());
    [
        Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::COMMAND,
        )),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::COMMAND,
            text: None,
            repeat: false,
        }),
        Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::empty(),
        )),
    ]
}

/// Six paragraphs of thirty words, as the tester pasted them.
fn six_paragraphs() -> String {
    (1..=6)
        .map(|p| {
            (1..=30)
                .map(|w| format!("p{p}w{w}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Which of a six-line prose field's 16 px rows the caret is drawn on.
fn caret_rows(window: &Window, lines: u32) -> Vec<u32> {
    (0..lines)
        .filter(|row| {
            let y = (LINE_TOP + 16.0 * *row as f32 + 8.0) as u32;
            (TEXT_X as u32..(TEXT_X + BOX) as u32).any(|x| near(window.pixel(x, y), Studio::ACCENT))
        })
        .collect()
}

/// ⌘Z and ⇧⌘Z in a long field, typed in with its view at its top, its
/// middle and its end. The whole text put back is laid out only where the
/// view ends up (its end, after the paste), and a caret then put back on a
/// paragraph not laid out panicked as the field asked for its place ("Line
/// layout should be cached"), losing the edits. In one long paragraph the
/// view stayed at the end of the text, the caret out of it. The frame that
/// puts the caret back now shows it, as after any edit.
#[test]
fn undo_and_redo_in_a_long_field_put_the_caret_back_in_view() {
    caret::set_scale_factor(1.0);
    let at = Point::new(TEXT_X + 1.0, LINE_TOP + 8.0);
    // A frame of `events`, the owner performing what the field published,
    // and the frame that lays it out (the one that puts an undo's caret
    // back), at a tick of the test's clock: the caret's blink restarts at
    // the key's (`caret::blink_from`), so the frame finds it shown however
    // long a busy machine took over them.
    let run = |window: &mut Window, content: &mut Content, events: &[Event]| {
        let now = tick();
        let (messages, _) = window.run(prose_lines(content, 6.0), at, events, now);
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        window.run(prose_lines(content, 6.0), at, &[], now);
    };
    let words: Vec<String> = (0..200).map(|i| format!("dword{i}")).collect();
    for text in [six_paragraphs(), words.join(" ")] {
        let last = text.lines().count() - 1;
        let middle = if last > 0 {
            Position { line: 3, column: 0 }
        } else {
            Position {
                line: 0,
                column: text.len() / 2,
            }
        };
        let end = Position {
            line: last,
            column: text.lines().last().map_or(0, str::len),
        };
        for (view, place) in [("top", None), ("middle", Some(middle)), ("end", Some(end))] {
            let mut content = Content::new();
            let mut window = window();
            window.board = Board(Some(text.clone()));
            run(&mut window, &mut content, &click());
            run(&mut window, &mut content, &command_letter("v"));
            assert_eq!(content.text(), text, "{view}: pasted");
            run(&mut window, &mut content, &document_key(true, false));
            if let Some(position) = place {
                content.move_to(editor::Cursor {
                    position,
                    selection: None,
                });
                run(&mut window, &mut content, &[]);
            }
            run(&mut window, &mut content, &[typed("X")]);
            let typed_text = content.text();
            assert_ne!(typed_text, text, "{view}: typed");
            run(&mut window, &mut content, &command_z(false));
            assert_eq!(content.text(), text, "{view}: undone");
            assert_eq!(caret_rows(&window, 6).len(), 1, "{view}: undone, in view");
            run(&mut window, &mut content, &command_z(true));
            assert_eq!(content.text(), typed_text, "{view}: redone");
            assert_eq!(caret_rows(&window, 6).len(), 1, "{view}: redone, in view");
            // Typing goes on where the caret was put back.
            run(&mut window, &mut content, &[typed("Y")]);
            assert_eq!(
                content.text().replacen("XY", "X", 1),
                typed_text,
                "{view}: typed after it"
            );
        }
    }
}

/// Keys typed a second apart, on the events' clock, are two runs of
/// typing, which ⌘Z takes back one at a time, in a one-line and in a
/// multi-line field. The history timed them off the wall clock, so keys a
/// test handed in a second apart, typed in a few milliseconds, were one
/// run, and ⌘Z took both back.
#[test]
fn keys_typed_a_pause_apart_on_the_events_clock_are_two_undo_steps() {
    let t0 = Instant::now();
    let at = |n: u32| t0 + 1000 * n * MS;
    let at_time = |n: u32, run: &mut dyn FnMut()| {
        set_event_time(Some(at(n)));
        run();
        set_event_time(None);
    };

    // A one-line field.
    let mut window = window();
    let point = Point::new(TEXT_X + 1.0, MIDDLE);
    let mut text = String::new();
    for (n, events) in [
        (0, click().to_vec()),
        (1, vec![typed("a")]),
        (2, vec![typed("b")]),
        (3, command_z(false).to_vec()),
    ] {
        at_time(n, &mut || {
            let (messages, _) = window.run(field(&text), point, &events, at(n));
            if let Some(changed) = input_of(messages) {
                text = changed;
            }
        });
    }
    assert_eq!(text, "a", "one line");

    // A multi-line field.
    let mut window = self::window();
    let mut content = Content::with_text("");
    for (n, events) in [
        (0, click().to_vec()),
        (1, vec![typed("a")]),
        (2, vec![typed("b")]),
        (3, command_z(false).to_vec()),
    ] {
        at_time(n, &mut || {
            let (messages, _) = window.run(prose(&content, false), point, &events, at(n));
            for message in messages {
                if let Msg::Edit(action) = message {
                    content.perform(action);
                }
            }
            window.run(prose(&content, false), point, &[], at(n));
        });
    }
    assert_eq!(content.text(), "a", "multi-line");
}

/// ⌘Z and a key typed in the same frame, before the owner has put the
/// undo's text in: the key's text goes where the undo puts the caret back,
/// and the caret after it. Published as it was, after the owner had pasted
/// the whole text back (its caret at the end), it went at the end.
#[test]
fn a_key_typed_in_the_frame_of_an_undo_goes_where_it_puts_the_caret_back() {
    let mut content = Content::with_text("one two\nthree");
    let mut window = window();
    let at = Point::new(TEXT_X + 1.0, MIDDLE);
    let run = |window: &mut Window, content: &mut Content, events: &[Event]| {
        let now = tick();
        let (messages, _) = window.run(prose(content, false), at, events, now);
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        window.run(prose(content, false), at, &[], now);
    };
    run(&mut window, &mut content, &click());
    content.move_to(editor::Cursor {
        position: Position { line: 0, column: 3 },
        selection: None,
    });
    run(&mut window, &mut content, &[]);
    run(&mut window, &mut content, &[typed("X")]);
    assert_eq!(content.text(), "oneX two\nthree");
    let mut undo_and_type = command_z(false).to_vec();
    undo_and_type.push(typed("Y"));
    run(&mut window, &mut content, &undo_and_type);
    assert_eq!(content.text(), "oneY two\nthree");
    assert_eq!(
        content.cursor().position,
        Position { line: 0, column: 4 },
        "after the Y"
    );
    // Typing goes on there, and ⌘Z takes the Y back off.
    run(&mut window, &mut content, &[typed("Z")]);
    assert_eq!(content.text(), "oneYZ two\nthree");
    run(&mut window, &mut content, &command_z(false));
    assert_eq!(content.text(), "one two\nthree");
}

/// ⌥← on macOS, ⌃← elsewhere: a move to the word before (iced's
/// `Modifiers::jump`).
fn word_left() -> [Event; 3] {
    let held = if cfg!(target_os = "macos") {
        keyboard::Modifiers::ALT
    } else {
        keyboard::Modifiers::CTRL
    };
    let key = keyboard::Key::Named(Named::ArrowLeft);
    [
        Event::Keyboard(keyboard::Event::ModifiersChanged(held)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: held,
            text: None,
            repeat: false,
        }),
        Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::empty(),
        )),
    ]
}

/// "one two" with an X typed at `typed_at`, then `then` selected or the
/// caret put there; ⌘Z and `events` in one frame, with `board` on the
/// clipboard: the text and the clipboard after.
fn undo_and(
    typed_at: editor::Cursor,
    then: editor::Cursor,
    events: &[Event],
    board: Option<&str>,
) -> (Content, Option<String>) {
    let mut content = Content::with_text("one two");
    let mut window = window();
    let at = Point::new(TEXT_X + 1.0, MIDDLE);
    let run = |window: &mut Window, content: &mut Content, events: &[Event]| {
        let now = tick();
        let (messages, _) = window.run(prose(content, false), at, events, now);
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        window.run(prose(content, false), at, &[], now);
    };
    run(&mut window, &mut content, &click());
    content.move_to(typed_at);
    run(&mut window, &mut content, &[]);
    run(&mut window, &mut content, &[typed("X")]);
    content.move_to(then);
    run(&mut window, &mut content, &[]);
    window.board = Board(board.map(str::to_string));
    let mut frame = command_z(false).to_vec();
    frame.extend_from_slice(events);
    run(&mut window, &mut content, &frame);
    (content, window.board.0.clone())
}

/// A key that reads or moves the selection, in the frame of a ⌘Z before
/// the owner has put the undo's text in, acts on the text, the caret and
/// the selection the undo puts back. Read from the owner's text, ⌘X cut
/// the word selected after the typing the undo took away, and its delete,
/// made at the caret the undo put back with nothing selected, took the
/// character after it ("one two" came back "onetwo"); ⌘C copied that
/// word; and the undo's caret, put back after them, undid ⌘A and ⌥←.
#[test]
fn a_key_in_the_frame_of_an_undo_acts_on_what_the_undo_puts_back() {
    let at = |column: usize| Position { line: 0, column };
    let caret = |column: usize| editor::Cursor {
        position: at(column),
        selection: None,
    };
    let selecting = |from: usize, to: usize| editor::Cursor {
        position: at(to),
        selection: Some(at(from)),
    };
    // X typed after "one", then "two" selected: the undo puts back "one
    // two" with the caret after "one" and nothing selected.
    let after_one =
        |events: &[Event], board: Option<&str>| undo_and(caret(3), selecting(5, 8), events, board);
    // "two" selected and an X typed over it: the undo puts back "one two"
    // with "two" selected.
    let over_two =
        |events: &[Event], board: Option<&str>| undo_and(selecting(4, 7), caret(5), events, board);

    // ⌘X: nothing selected is nothing cut; what the undo selects is cut.
    let (content, board) = after_one(&command_letter("x"), Some("Z"));
    assert_eq!(content.text(), "one two", "cut, nothing selected");
    assert_eq!(board.as_deref(), Some("Z"), "cut, nothing selected");
    let (content, board) = over_two(&command_letter("x"), Some("Z"));
    assert_eq!(content.text(), "one ", "cut, two selected");
    assert_eq!(board.as_deref(), Some("two"), "cut, two selected");

    // ⌘C, the same.
    let (_, board) = after_one(&command_letter("c"), Some("Z"));
    assert_eq!(board.as_deref(), Some("Z"), "copy, nothing selected");
    let (content, board) = over_two(&command_letter("c"), Some("Z"));
    assert_eq!(board.as_deref(), Some("two"), "copy, two selected");
    assert_eq!(content.text(), "one two", "copy, two selected");

    // ⌘A selects the whole text put back.
    let (content, _) = after_one(&command_letter("a"), None);
    assert_eq!(content.text(), "one two", "select all");
    assert_eq!(
        content.selection().as_deref(),
        Some("one two"),
        "select all"
    );

    // ⌥← goes a word back from the caret put back.
    let (content, _) = after_one(&word_left(), None);
    assert_eq!(content.text(), "one two", "word left");
    assert_eq!(content.cursor(), caret(0), "word left");

    // A paste, a delete and a backspace are made at the caret put back.
    let (content, _) = after_one(&command_letter("v"), Some("Z"));
    assert_eq!(content.text(), "oneZ two", "paste");
    assert_eq!(content.cursor(), caret(4), "paste");
    let (content, _) = after_one(&[key(Named::Delete)], None);
    assert_eq!(content.text(), "onetwo", "delete");
    let (content, _) = after_one(&[key(Named::Backspace)], None);
    assert_eq!(content.text(), "on two", "backspace");
    assert_eq!(content.cursor(), caret(2), "backspace");
}

/// ↑ and Home in the frame of a ⌘Z, before the owner has put the undo's
/// text in, go by the lines the field shows, from the caret the undo puts
/// back, as at any other time. They acted on a copy of the text laid out
/// nowhere, one line to a paragraph: ↑ went up a paragraph and Home to the
/// paragraph's start.
#[test]
fn up_and_home_in_the_frame_of_an_undo_go_by_the_lines_shown() {
    let words: Vec<String> = (1..=30).map(|i| format!("word{i}")).collect();
    let long = words.join(" ");
    let text = format!("top\n{long}");
    let end = Position {
        line: 1,
        column: long.len(),
    };
    let at = Point::new(TEXT_X + 1.0, MIDDLE);
    let after = |key: Event| -> Position {
        let mut content = Content::with_text(&text);
        let mut window = window();
        let run = |window: &mut Window, content: &mut Content, events: &[Event]| {
            let now = tick();
            let (messages, _) = window.run(prose(content, false), at, events, now);
            for message in messages {
                if let Msg::Edit(action) = message {
                    content.perform(action);
                }
            }
            window.run(prose(content, false), at, &[], now);
        };
        run(&mut window, &mut content, &click());
        // An X typed at the end of the long paragraph, the caret then put
        // back at the start; ⌘Z and the key in one frame.
        content.move_to(editor::Cursor {
            position: end,
            selection: None,
        });
        run(&mut window, &mut content, &[]);
        run(&mut window, &mut content, &[typed("X")]);
        content.move_to(editor::Cursor {
            position: Position { line: 0, column: 0 },
            selection: None,
        });
        run(&mut window, &mut content, &[]);
        let mut frame = command_z(false).to_vec();
        frame.push(key);
        run(&mut window, &mut content, &frame);
        assert_eq!(content.text(), text);
        content.cursor().position
    };
    // The paragraph wraps: its last line starts well into it.
    let up = after(key(Named::ArrowUp));
    assert_eq!(up.line, 1, "a line up, in the paragraph: {up:?}");
    let home = after(key(Named::Home));
    assert_eq!(home.line, 1, "{home:?}");
    assert!(
        0 < home.column && home.column < end.column,
        "the start of the paragraph's last line: {home:?}"
    );
    assert!(up.column < home.column, "{up:?} above {home:?}");
}

/// ↓ on a multi-line field's last line takes the caret to the end of the
/// text and ↑ on its first line to the start, as a macOS text view's do
/// (cosmic-text left the caret where it was on that line, so a summary
/// that looks like one line could not be reached the end of with ↓); with
/// ⇧ they select to there. Between lines they move a line.
#[test]
fn up_and_down_past_a_multi_line_fields_first_and_last_lines_go_to_its_ends() {
    let shifted = |named: Named| {
        let shift = keyboard::Modifiers::SHIFT;
        [
            Event::Keyboard(keyboard::Event::ModifiersChanged(shift)),
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(named),
                modified_key: keyboard::Key::Named(named),
                physical_key: keyboard::key::Physical::Unidentified(
                    keyboard::key::NativeCode::Unidentified,
                ),
                location: keyboard::Location::Standard,
                modifiers: shift,
                text: None,
                repeat: false,
            }),
            Event::Keyboard(keyboard::Event::ModifiersChanged(
                keyboard::Modifiers::empty(),
            )),
        ]
    };
    let mut window = window();
    let mut content = Content::with_text("line one\nline two");
    // At the start of the second line.
    let at = Point::new(TEXT_X + 1.0, LINE_TOP + LINE + 7.0);
    let run = |window: &mut Window, content: &mut Content, events: &[Event]| {
        let (messages, _) = window.run(prose(content, false), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
    };
    run(&mut window, &mut content, &click());
    run(
        &mut window,
        &mut content,
        &[key(Named::ArrowDown), typed("Z")],
    );
    assert_eq!(content.text(), "line one\nline twoZ");
    // Up from the last line moves a line; again, on the first, the start.
    run(&mut window, &mut content, &[key(Named::ArrowUp)]);
    run(
        &mut window,
        &mut content,
        &[key(Named::ArrowUp), typed("A")],
    );
    assert_eq!(content.text(), "Aline one\nline twoZ");
    // ⇧↓ selects down a line, then to the end.
    run(&mut window, &mut content, &shifted(Named::ArrowDown));
    run(&mut window, &mut content, &shifted(Named::ArrowDown));
    assert_eq!(content.selection().as_deref(), Some("line one\nline twoZ"));
    // From the end, ⇧↑ selects up a line, then to the start.
    run(&mut window, &mut content, &[key(Named::ArrowDown)]);
    assert_eq!(content.selection(), None);
    run(&mut window, &mut content, &shifted(Named::ArrowUp));
    run(&mut window, &mut content, &shifted(Named::ArrowUp));
    assert_eq!(content.selection().as_deref(), Some("Aline one\nline twoZ"));
}

/// Edit ▸ Emoji & Symbols inserts with no key press and nothing marked,
/// which winit drops; the run loop commits that text alone
/// (`iced_winit::insert_text`), never typed text nor a composition's, and
/// the commit lands in the focused field.
#[test]
fn text_macos_inserts_with_no_key_press_reaches_the_field() {
    use iced_winit::insert_text::dropped;
    assert_eq!(dropped("🎤", false, false, false), Some("🎤"));
    assert_eq!(dropped("a", true, false, false), None, "typed");
    assert_eq!(dropped("你好", true, true, false), None, "composed");
    assert_eq!(dropped("你好", false, true, false), None, "a candidate");
    assert_eq!(dropped("é", false, false, true), None, "an accent");
    let mut window = window();
    let at = Point::new(TEXT_X + width("hi") + 1.0, MIDDLE);
    let t0 = Instant::now();
    window.run(field("hi"), at, &click(), t0);
    let commit = Event::InputMethod(iced::advanced::input_method::Event::Commit(
        "🎤".to_string(),
    ));
    let (messages, _) = window.run(field("hi"), at, &[commit], t0 + 100 * MS);
    assert_eq!(input_of(messages), Some("hi🎤".to_string()));
}

/// ↑ and ↓ in a one-line field move its caret to the start and the end, as
/// a macOS field's do, and go no further: passed on, they reached a video's
/// controls holding the keyboard, which turned its volume.
#[test]
fn up_and_down_move_the_caret_to_the_ends_and_go_no_further() {
    let mut window = window();
    let at = Point::new(TEXT_X + width("hel"), MIDDLE);
    let t0 = Instant::now();
    window.run(field("hello"), at, &click(), t0);
    let (messages, statuses) = window.run(
        field("hello"),
        at,
        &[key(Named::ArrowUp), typed("X")],
        t0 + 100 * MS,
    );
    assert_eq!(input_of(messages), Some("Xhello".to_string()));
    assert_eq!(statuses[0], event::Status::Captured);
    let (messages, statuses) = window.run(
        field("Xhello"),
        at,
        &[key(Named::ArrowDown), typed("Y")],
        t0 + 200 * MS,
    );
    assert_eq!(input_of(messages), Some("XhelloY".to_string()));
    assert_eq!(statuses[0], event::Status::Captured);
}

/// macOS's Emacs keys move the caret: ⌃A to the start, ⌃E to the end
/// (they became Home and End, which on macOS only scroll the text). Each
/// press arrives as AppKit sends it: the letter as its key, and as its text
/// the control character the press makes (`characters`, which winit hands
/// on as the text with all modifiers), U+0001 and U+0005.
#[cfg(target_os = "macos")]
#[test]
fn control_a_and_control_e_move_the_caret_on_macos() {
    caret::set_scale_factor(1.0);
    let mut window = window();
    let at = Point::new(150.0, MIDDLE);
    let t0 = Instant::now() + 1000 * MS;
    let text = type_past_the_end(&mut window, "WW", t0);
    let control = Event::Keyboard(keyboard::Event::ModifiersChanged(keyboard::Modifiers::CTRL));
    let release = Event::Keyboard(keyboard::Event::ModifiersChanged(
        keyboard::Modifiers::empty(),
    ));
    let (messages, _) = window.run(
        field(&text),
        at,
        &[
            control.clone(),
            control_typed("a", "\u{1}"),
            release.clone(),
            typed("X"),
        ],
        t0 + 300 * MS,
    );
    assert_eq!(input_of(messages), Some(format!("X{text}")));
    let text = format!("X{text}");
    let (messages, _) = window.run(
        field(&text),
        at,
        &[control, control_typed("e", "\u{5}"), release, typed("Y")],
        t0 + 400 * MS,
    );
    assert_eq!(input_of(messages), Some(format!("{text}Y")));
}

/// ⌃P and ⌃N go to the ends of a one-line field as ↑ and ↓ do, ⌃B and ⌃F a
/// letter back and on, and with ⇧ held each marks the text it passes, as in
/// a field of several lines: with ⇧ none of them did anything.
#[cfg(target_os = "macos")]
#[test]
fn control_and_a_letter_mark_the_text_with_shift_on_macos() {
    let mut window = window();
    let at = Point::new(TEXT_X + width("hel"), MIDDLE);
    // What a letter typed after each leaves of "hel|lo", ⇧ held or not.
    for (letter, moved, marked) in [
        ("a", "Xhello", "Xlo"),
        ("p", "Xhello", "Xlo"),
        ("e", "helloX", "helX"),
        ("n", "helloX", "helX"),
        ("b", "heXllo", "heXlo"),
        ("f", "hellXo", "helXo"),
    ] {
        for (shift, left) in [(false, moved), (true, marked)] {
            for _ in 0..9 {
                tick();
            }
            window.run(field("hello"), at, &click(), tick());
            let mut held = keyboard::Modifiers::CTRL;
            held.set(keyboard::Modifiers::SHIFT, shift);
            let character = char::from(letter.as_bytes()[0] - b'a' + 1);
            let mut pressed = control_typed(letter, &character.to_string());
            if let Event::Keyboard(keyboard::Event::KeyPressed { modifiers, .. }) = &mut pressed {
                *modifiers = held;
            }
            let hold = |held| Event::Keyboard(keyboard::Event::ModifiersChanged(held));
            let events = [
                hold(held),
                pressed,
                hold(keyboard::Modifiers::empty()),
                typed("X"),
            ];
            let (messages, _) = window.run(field("hello"), at, &events, tick());
            let why = format!("⌃{letter}, ⇧ {shift}");
            assert_eq!(input_of(messages), Some(left.to_string()), "{why}");
        }
    }
}

/// In a field of several lines too, where ⌃A and ⌃E go to the ends of the
/// paragraph and ⌃P and ⌃N are ↑ and ↓. All but ⌃H did nothing there: iced
/// took the control character of the press for a letter typed. The field
/// keeps each of them. With ⇧ held those that move the caret mark the text.
#[cfg(target_os = "macos")]
#[test]
fn control_and_a_letter_do_in_a_field_of_several_lines_what_they_do_on_macos() {
    use Named::*;
    let text = "The quick brown fox jumps over the lazy dog and sings\nשיר יפה";
    let (mut window, _) = both_ways();
    let control = |letter: &str, shift: bool| {
        let mut held = keyboard::Modifiers::CTRL;
        held.set(keyboard::Modifiers::SHIFT, shift);
        let character = char::from(letter.as_bytes()[0] - b'a' + 1);
        let mut pressed = control_typed(letter, &character.to_string());
        if let Event::Keyboard(keyboard::Event::KeyPressed { modifiers, .. }) = &mut pressed {
            *modifiers = held;
        }
        [
            Event::Keyboard(keyboard::Event::ModifiersChanged(held)),
            pressed,
            Event::Keyboard(keyboard::Event::ModifiersChanged(
                keyboard::Modifiers::empty(),
            )),
        ]
    };
    // What a field holds once it has had `events`, and whether it kept any.
    let done = |window: &mut Window, line: usize, column: usize, events: &[Event]| {
        let mut content = Content::with_text(text);
        put_caret(window, &mut content, line, column);
        let now = tick();
        let (messages, statuses) = window.run(prose(&content, false), Point::ORIGIN, events, now);
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        let kept = statuses.contains(&event::Status::Captured);
        (content.text(), content.cursor(), kept)
    };
    // On the first line's two rows, and on the second line.
    for (line, column) in [(0, 10), (0, 45), (1, "שיר".len())] {
        let from = Position { line, column };
        for (letter, named, in_hebrew) in [
            // By the text: a line read from the right goes on to the left.
            ("b", ArrowLeft, ArrowRight),
            ("f", ArrowRight, ArrowLeft),
            ("p", ArrowUp, ArrowUp),
            ("n", ArrowDown, ArrowDown),
            ("h", Backspace, Backspace),
            ("d", Delete, Delete),
        ] {
            let same = if line == 1 { in_hebrew } else { named };
            for shift in [false, true] {
                let deletes = matches!(letter, "h" | "d");
                if deletes && shift {
                    continue;
                }
                let why = format!("⌃{letter} from {from:?}, ⇧ {shift}");
                let by_control = done(&mut window, line, column, &control(letter, shift));
                let by_name = done(&mut window, line, column, &with_shift(same, shift));
                assert_eq!(by_control, by_name, "{why}");
                let (now, to, kept) = by_control;
                assert!(kept, "{why}");
                assert_eq!(now != text, deletes, "{why}");
                assert_eq!(to.position == from, letter == "d", "{why}");
                let marked = (shift && to.position != from).then_some(from);
                assert_eq!(to.selection, marked, "{why}");
            }
        }
        let end = text.lines().nth(line).map_or(0, str::len);
        for (letter, to) in [("a", 0), ("e", end)] {
            for shift in [false, true] {
                // Typed with the press, before its owner has performed it.
                let typed = [&control(letter, shift)[..], &[typed("X")]].concat();
                let why = format!("⌃{letter} from {from:?}, ⇧ {shift}");
                let position = Position { line, column: to };
                let there = Cursor {
                    position,
                    selection: shift.then_some(from),
                };
                let pressed = done(&mut window, line, column, &typed[..3]);
                assert_eq!(pressed, (text.to_string(), there, true), "{why}");
                let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
                let over = if shift {
                    to.min(column)..to.max(column)
                } else {
                    to..to
                };
                lines[line].replace_range(over, "X");
                let (now, _, _) = done(&mut window, line, column, &typed);
                assert_eq!(now, lines.join("\n"), "{why}");
            }
        }
    }
    // Pressed with ↑, which its owner has yet to perform: on from there.
    let pressed = [&with_shift(ArrowUp, false)[..], &control("a", false)].concat();
    let (_, to, _) = done(&mut window, 1, "שיר".len(), &pressed);
    assert_eq!(to.position, Position { line: 0, column: 0 }, "↑ and ⌃A");
}

/// The same, told on any system: which letter is which, and that a press
/// with another modifier held, or of another letter, is none of them.
#[test]
fn control_and_a_letter_are_the_keys_of_a_macos_text_view() {
    use editor::{emacs_binding, paragraph_key, Edge, Motion};
    use keyboard::Modifiers;
    type Binding = iced::widget::text_editor::Binding<Msg>;
    let letter = |letter: &str| keyboard::Key::Character(letter.into());
    let (control, shift) = (Modifiers::CTRL, Modifiers::SHIFT);
    let others = [
        Modifiers::empty(),
        shift,
        Modifiers::LOGO,
        control | Modifiers::ALT,
        control | Modifiers::LOGO,
    ];
    let (back, on) = (Motion::Left, Motion::Right);
    for (key, is, from_the_right) in [
        ("b", Some(back), on),
        ("f", Some(on), back),
        ("p", Some(Motion::Up), Motion::Up),
        ("n", Some(Motion::Down), Motion::Down),
        ("a", None, back),
        ("e", None, back),
        ("z", None, back),
    ] {
        let binding = |held, right| emacs_binding::<Msg>(&letter(key), held, right);
        let there = is.map(|_| from_the_right);
        for (right, motion) in [(false, is), (true, there)] {
            let why = format!("⌃{key}, on a Hebrew line {right}");
            assert_eq!(binding(control, right), motion.map(Binding::Move), "{why}");
            let marks = motion.map(Binding::Select);
            assert_eq!(binding(control | shift, right), marks, "⇧ and {why}");
        }
        for held in others {
            assert_eq!(binding(held, false), None, "{key} with {held:?}");
        }
    }
    for (key, deletes) in [("h", Binding::Backspace), ("d", Binding::Delete)] {
        let binding = |held| emacs_binding::<Msg>(&letter(key), held, false);
        assert_eq!(binding(control), Some(deletes), "⌃{key}");
        for held in others.into_iter().chain([control | shift]) {
            assert_eq!(binding(held), None, "{key} with {held:?}");
        }
    }
    for (key, edge) in [
        ("a", Some(Edge::Start)),
        ("e", Some(Edge::End)),
        ("b", None),
    ] {
        let goes = |held| paragraph_key(&letter(key), held);
        assert_eq!(goes(control), edge.map(|edge| (edge, false)), "⌃{key}");
        assert_eq!(
            goes(control | shift),
            edge.map(|edge| (edge, true)),
            "⌃⇧{key}"
        );
        for held in others {
            assert_eq!(goes(held), None, "{key} with {held:?}");
        }
    }
    // In a field of one line, the keys whose work they do.
    for (key, named, marks) in [
        ("a", Some(Named::Home), true),
        ("e", Some(Named::End), true),
        ("b", Some(Named::ArrowLeft), true),
        ("f", Some(Named::ArrowRight), true),
        ("p", Some(Named::ArrowUp), true),
        ("n", Some(Named::ArrowDown), true),
        ("h", Some(Named::Backspace), false),
        ("d", Some(Named::Delete), false),
        ("z", None, false),
    ] {
        let does = |held| input::convert_macos_shortcut(&letter(key), held);
        let named = named.map(keyboard::Key::Named);
        assert_eq!(does(control), named, "⌃{key} in one line");
        let marked = named.filter(|_| marks);
        assert_eq!(does(control | shift), marked, "⌃⇧{key} in one line");
        for held in others {
            assert_eq!(does(held), None, "{key} with {held:?} in one line");
        }
    }
    let named = keyboard::Key::Named(Named::ArrowUp);
    assert_eq!(emacs_binding::<Msg>(&named, control, false), None);
    assert_eq!(paragraph_key(&named, control), None);
    assert_eq!(input::convert_macos_shortcut(&named, control), None);
}

/// ⌃A and ⌃E go to the ends of the paragraph over the rows it takes, from
/// any place in it, and stay there when pressed again. With ⇧ they mark the
/// text on the way; without it they leave marked text from its own start
/// and end.
#[test]
fn control_a_and_e_go_to_the_ends_of_the_paragraph() {
    use editor::{to_paragraph_edge, Edge};
    let long_word = "W".repeat(60);
    let hebrew =
        "שיר יפה על אהבה ישנה וגשם של ערב בעיר גדולה מאוד ורחוקה מכאן, ומישהו שר אותה עד הבוקר";
    let mut lines = vec![
        "The quick brown fox jumps over the lazy dog and sings of it all night long",
        hebrew,
        "",
        &long_word,
    ];
    let paragraphs = lines.len();
    // One more far below the view, laid out nowhere yet.
    lines.extend(["short"; 16]);
    lines.push(hebrew);
    let text = lines.join("\n");
    let window = std::cell::RefCell::new(both_ways().0);
    let lay_out = |content: &Content| {
        let prose = prose(content, false);
        window.borrow_mut().run(prose, Point::ORIGIN, &[], tick());
    };
    // Where the moves leave the caret in the field.
    let goes = |from: Cursor, edge, mark| {
        let [mut content, copy] = [(); 2].map(|()| {
            let mut content = Content::with_text(&text);
            content.move_to(from);
            content
        });
        lay_out(&content);
        for action in to_paragraph_edge(copy, edge, mark, &lay_out) {
            content.perform(action);
            lay_out(&content);
        }
        content.cursor()
    };
    let at = |line, column| Position { line, column };
    let start_of = |line| (Edge::Start, at(line, 0));
    let end_of = |line: usize| (Edge::End, at(line, lines[line].len()));
    for (line, words) in lines.iter().enumerate().take(paragraphs) {
        let places = words.char_indices().map(|(at, _)| at).step_by(3);
        for column in places.chain([words.len()]) {
            let from = at(line, column);
            for (edge, position) in [start_of(line), end_of(line)] {
                for mark in [false, true] {
                    let caret = Cursor {
                        position: from,
                        selection: None,
                    };
                    let there = Cursor {
                        position,
                        selection: (mark && position != from).then_some(from),
                    };
                    assert_eq!(goes(caret, edge, mark), there, "{edge:?} of {from:?}");
                }
            }
        }
    }
    // Marked from the first line to the last one: from the middle of the
    // one to that of the other, and from the end to the start.
    let last = lines.len() - 1;
    let (start, end) = (at(0, 50), at(last, "שיר יפה על אהבה".len()));
    let (first_end, last_start) = (end_of(0).1, start_of(last).1);
    for (position, anchor) in [
        (start, end),
        (end, start),
        (first_end, last_start),
        (last_start, first_end),
    ] {
        let marked = Cursor {
            position,
            selection: Some(anchor),
        };
        for (edge, position) in [start_of(0), end_of(last)] {
            let there = Cursor {
                position,
                selection: None,
            };
            assert_eq!(goes(marked, edge, false), there, "{edge:?} of {marked:?}");
        }
        for (edge, position) in [start_of(position.line), end_of(position.line)] {
            let there = Cursor {
                position,
                selection: Some(anchor),
            };
            assert_eq!(goes(marked, edge, true), there, "⇧ {edge:?} of {marked:?}");
        }
    }
}

/// Off macOS ⌃A marks the whole text, and the other letters do nothing.
#[cfg(not(target_os = "macos"))]
#[test]
fn control_a_marks_the_whole_text_off_macos() {
    let text = "one two\nthree four";
    let (mut window, _) = both_ways();
    for (letter, character) in [
        ("a", '\u{1}'),
        ("e", '\u{5}'),
        ("n", '\u{e}'),
        ("d", '\u{4}'),
    ] {
        let mut content = Content::with_text(text);
        put_caret(&mut window, &mut content, 0, 3);
        let mut pressed = typed(letter);
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            modifiers, text, ..
        }) = &mut pressed
        {
            *modifiers = keyboard::Modifiers::CTRL;
            *text = Some(character.to_string().into());
        }
        edit_prose(&mut window, &mut content, Point::ORIGIN, &[pressed]);
        assert_eq!(content.text(), text, "⌃{letter}");
        let marked = (letter == "a").then(|| text.to_string());
        assert_eq!(content.selection(), marked, "⌃{letter}");
        if letter != "a" {
            let there = Position { line: 0, column: 3 };
            assert_eq!(content.cursor().position, there, "⌃{letter}");
        }
    }
}

#[test]
fn a_scroll_signal_across_the_field_scrolls_it_and_one_down_is_the_pages() {
    caret::set_scale_factor(1.0);
    let mut window = window();
    let text = format!("{}WWWW", filler());
    let at = Point::new(150.0, MIDDLE);
    let t0 = Instant::now();
    let mut pad = Trackpad::new();
    // A precise device's points without phases: a signal, by its delta.
    let (_, statuses) = window.run_sent(field(&text), at, &[pad.pixels(-30.0, 2.0, t0)], t0);
    assert_eq!(statuses, vec![event::Status::Captured]);
    assert_eq!(window.scroll(field(&text)), 30.0);
    // Down: no delta across, the page's.
    let (_, statuses) = window.run_sent(field(&text), at, &[pad.pixels(0.0, -20.0, t0)], t0);
    assert_eq!(statuses, vec![event::Status::Ignored]);
    // No further than the line and the caret's room.
    window.run_sent(field(&text), at, &[pad.pixels(-500.0, 0.0, t0)], t0);
    let max = width(&text) + caret::MARGIN - BOX;
    assert!((window.scroll(field(&text)) - max).abs() < 0.01);
}

/// A prose field's text as the technique editor sets it (12 px on 16 px
/// lines), at most `lines` lines tall (it scrolls past them).
fn prose_lines(content: &Content, lines: f32) -> Element<'_, Msg> {
    prose_lines_in(content, lines, font::REGULAR)
}

/// [`prose_lines`] in `face`.
fn prose_lines_in(content: &Content, lines: f32, face: iced::Font) -> Element<'_, Msg> {
    container(
        text_editor(content)
            .on_action(Msg::Edit)
            .font(face)
            .size(12)
            .line_height(iced::Pixels(16.0))
            .padding(theme::FIELD_PADDING)
            .max_height(16.0 * lines + theme::FIELD_PADDING.y())
            .caret_color(Studio::ACCENT),
    )
    .width(280)
    .padding(Padding {
        top: 20.0,
        left: 20.0,
        ..Padding::ZERO
    })
    .into()
}

#[test]
fn a_wheel_over_a_multi_line_field_with_more_text_than_shows_scrolls_it() {
    // A field at its top read as fitting (the editor measures only the
    // lines in view), so the wheel scrolled the page around it, and the
    // field's last lines could not be reached but with the caret.
    let content = Content::with_text(&"Supercalifragilistic word ".repeat(30));
    let mut window = window();
    let at = Point::new(150.0, MIDDLE);
    let t0 = Instant::now();
    let mut pad = Trackpad::new();
    window.run(prose_lines(&content, 2.0), at, &[], t0);
    let (messages, statuses) = window.run_sent(
        prose_lines(&content, 2.0),
        at,
        &[pad.lines(0.0, -1.0, t0)],
        t0,
    );
    assert_eq!(statuses, vec![event::Status::Captured]);
    assert!(
        messages
            .iter()
            .any(|m| matches!(m, Msg::Edit(Action::Scroll { lines }) if *lines > 0)),
        "{messages:?}"
    );
    // A field its text fits leaves the wheel to the view around it.
    let short = Content::with_text("Supercalifragilistic");
    let (messages, statuses) = window.run_sent(
        prose_lines(&short, 2.0),
        at,
        &[pad.lines(0.0, -1.0, t0)],
        t0,
    );
    assert_eq!(statuses, vec![event::Status::Ignored]);
    assert!(messages.is_empty(), "{messages:?}");
}

/// A wheel's notch scrolls a multi-line field as far as it scrolls the
/// app's scroll views, 40 px (in the field's whole lines, the rest carried
/// on), but never more than the lines it shows less one; a precise delta
/// scrolls it as far as it is. iced's editor took a notch as 4 lines and
/// 4 px as one: a two-line summary skipped six lines a notch.
#[test]
fn a_wheels_notch_scrolls_a_multi_line_field_as_far_as_the_apps_views_skipping_no_line() {
    let content = Content::with_text(&"Supercalifragilistic word ".repeat(60));
    let at = Point::new(150.0, MIDDLE);
    let t0 = Instant::now();
    let mut pad = Trackpad::new();
    let scrolled = |messages: Vec<Msg>| -> Vec<i32> {
        messages
            .into_iter()
            .filter_map(|m| match m {
                Msg::Edit(Action::Scroll { lines }) => Some(lines),
                _ => None,
            })
            .collect()
    };
    // Two lines of 16 px: one a notch.
    let mut window = window();
    window.run(prose_lines(&content, 2.0), at, &[], t0);
    let (messages, _) = window.run_sent(
        prose_lines(&content, 2.0),
        at,
        &[pad.lines(0.0, -1.0, t0)],
        t0,
    );
    assert_eq!(scrolled(messages), [1]);
    // Six: 2.5 lines a notch, the half carried to the next.
    let mut window = self::window();
    window.run(prose_lines(&content, 6.0), at, &[], t0);
    let mut notches = Vec::new();
    for _ in 0..2 {
        let (messages, _) = window.run_sent(
            prose_lines(&content, 6.0),
            at,
            &[pad.lines(0.0, -1.0, t0)],
            t0,
        );
        notches.extend(scrolled(messages));
    }
    assert_eq!(notches, [2, 3]);
    // A precise device's 32 px: two lines.
    let (messages, _) = window.run_sent(
        prose_lines(&content, 6.0),
        at,
        &[pad.pixels(0.0, -32.0, t0)],
        t0,
    );
    assert_eq!(scrolled(messages), [2]);
}

/// Reads the first multi-line field's text box.
struct ReadTextBox(Option<Rectangle>);

impl iced::advanced::widget::Operation for ReadTextBox {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation)) {
        operate(self);
    }

    fn custom(
        &mut self,
        _id: Option<&iced::widget::Id>,
        bounds: Rectangle,
        state: &mut dyn std::any::Any,
    ) {
        if state.downcast_ref::<editor::State>().is_some() {
            self.0.get_or_insert(bounds);
        }
    }
}

impl Window {
    /// The text box of the multi-line field in `view`, as last laid out.
    fn text_box<'a, M>(&mut self, view: impl Into<Element<'a, M>>) -> Rectangle {
        let mut ui = UserInterface::build(
            view,
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut read = ReadTextBox(None);
        ui.operate(&self.renderer, &mut read);
        self.cache = ui.into_cache();
        read.0.expect("a multi-line field")
    }

    /// Which of the `rows` 16 px rows of a prose field (its text box at
    /// [`TEXT_X`], [`LINE_TOP`]) have text drawn across their middle.
    fn inked_rows(&self, rows: u32) -> Vec<u32> {
        let fill = self.pixel(TEXT_X as u32 - 6, LINE_TOP as u32 + 2);
        (0..rows)
            .filter(|row| {
                let y = (LINE_TOP + 16.0 * *row as f32 + 9.0) as u32;
                (TEXT_X as u32..(TEXT_X + BOX) as u32).any(|x| !near(self.pixel(x, y), fill))
            })
            .collect()
    }
}

/// A field holding one long paragraph, wheeled down to its end, stops with
/// the paragraph's last line at its bottom, as tall as before. cosmic-text
/// held a scroll only past a paragraph, not inside the first, so it
/// scrolled on until the last line alone showed; and the field, as tall as
/// the lines in view, shrank to them, moving the page under the pointer.
#[test]
fn a_long_paragraph_wheeled_to_its_end_keeps_the_field_full_and_its_last_line_at_the_bottom() {
    let words: Vec<String> = (1..200).map(|i| format!("dword{i}")).collect();
    let mut content = Content::with_text(&words.join(" "));
    let at = Point::new(150.0, LINE_TOP + 20.0);
    let t0 = Instant::now();
    let mut pad = Trackpad::new();
    let mut window = window();
    window.run(prose_lines(&content, 8.0), at, &[], t0);
    let full = window.text_box(prose_lines(&content, 8.0));
    assert_eq!(full.height, 16.0 * 8.0);
    for notch in 0..40 {
        let (messages, _) = window.run_sent(
            prose_lines(&content, 8.0),
            at,
            &[pad.lines(0.0, -1.0, t0)],
            t0,
        );
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        window.run(prose_lines(&content, 8.0), at, &[], t0);
        assert_eq!(
            window.text_box(prose_lines(&content, 8.0)),
            full,
            "notch {notch}"
        );
        assert_eq!(
            window.inked_rows(8),
            (0..8).collect::<Vec<_>>(),
            "notch {notch}"
        );
    }
}

/// A click in a scrolled field's padding, above its first line in view or
/// below its last, puts the caret on that line at the click's x, as a
/// macOS text view does. cosmic-text put one above at the start of that
/// line's paragraph, lines up and out of view (the field jumped there and
/// typing went there), and one below on the line under the view.
#[test]
fn a_click_in_a_scrolled_fields_padding_goes_to_the_nearest_line_in_view() {
    let mut content = Content::with_text(&six_paragraphs());
    let mut window = window();
    let x = TEXT_X + 60.0;
    let run = |window: &mut Window, content: &mut Content, at: Point, events: &[Event]| {
        let (messages, _) = window.run(prose_lines(content, 6.0), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        window.run(prose_lines(content, 6.0), at, &[], tick());
    };
    // Focused, then each click from one view: nine lines down from the
    // top, lines hidden above and below.
    run(
        &mut window,
        &mut content,
        Point::new(x, LINE_TOP + 40.0),
        &click(),
    );
    let mut clicked = |y: f32| -> Position {
        let at = Point::new(x, y);
        run(&mut window, &mut content, at, &document_key(true, false));
        content.perform(Action::Scroll { lines: 9 });
        run(&mut window, &mut content, at, &[]);
        run(&mut window, &mut content, at, &click());
        content.cursor().position
    };
    let first = clicked(LINE_TOP + 8.0);
    let last = clicked(LINE_TOP + 16.0 * 5.0 + 8.0);
    assert_ne!(
        first.column, 0,
        "inside the line, not at a paragraph's start"
    );
    assert_eq!(clicked(LINE_TOP - 4.0), first, "the top padding");
    assert_eq!(
        clicked(LINE_TOP + 16.0 * 6.0 + 3.0),
        last,
        "the bottom padding"
    );
}

/// A selection whose moving end was scrolled out of view keeps its
/// highlight on the lines in view when the lines are shaped afresh (a face
/// loaded, or another face set), which lays out only the lines in view.
/// The field asked for the moving end's line before drawing any of the
/// range, so the whole highlight went, though copy and cut still took the
/// selection.
#[test]
fn a_selection_scrolled_from_its_end_keeps_its_highlight_when_the_lines_are_shaped_afresh() {
    let mut content = Content::with_text(&six_paragraphs());
    let mut window = window();
    let at = Point::new(TEXT_X + 60.0, LINE_TOP + 40.0);
    let run = |window: &mut Window, content: &mut Content, face: iced::Font, events: &[Event]| {
        let (messages, _) = window.run(prose_lines_in(content, 6.0, face), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        window.run(prose_lines_in(content, 6.0, face), at, &[], tick());
    };
    run(&mut window, &mut content, font::REGULAR, &click());
    run(
        &mut window,
        &mut content,
        font::REGULAR,
        &command_letter("a"),
    );
    assert_eq!(content.selection(), Some(six_paragraphs()));
    // Back at the top, the selection's end lines below.
    content.perform(Action::Scroll { lines: -1000 });
    run(&mut window, &mut content, font::REGULAR, &[]);
    assert_eq!(content.scroll(), (0, 0.0));
    let fill = window.pixel(TEXT_X as u32 - 6, LINE_TOP as u32 + 2);
    let highlight = |window: &Window| window.pixel(TEXT_X as u32 + 1, LINE_TOP as u32 + 1);
    let shown = highlight(&window);
    assert!(!near(shown, fill), "{shown:?} on {fill:?}");
    // Every line shaped afresh in another face: those in view laid out.
    run(&mut window, &mut content, font::MEDIUM, &[]);
    assert_eq!(content.scroll(), (0, 0.0));
    let after = highlight(&window);
    assert!(near(after, shown), "{after:?}, not {shown:?}");
}

/// A ⇧-drag after a double click (by words) scrolls the field to the end
/// it moves, in the frame it moves it, as a drag by characters does; so
/// does a ⇧-click that grows a selection by lines. The field grows such a
/// selection itself, not through its owner, and was not laid out again:
/// it stayed put until some later layout scrolled it on its own.
#[test]
fn a_shift_drag_by_words_and_a_shift_click_by_lines_scroll_to_the_moving_end() {
    let text = "alpha beta gamma\nsecond line\nthird line\nfourth line";
    let shift = |down: bool| {
        Event::Keyboard(keyboard::Event::ModifiersChanged(if down {
            keyboard::Modifiers::SHIFT
        } else {
            keyboard::Modifiers::empty()
        }))
    };
    let width = |text: &str| {
        laid(&spec(text, 12.0, font::REGULAR), f32::INFINITY)
            .min_bounds
            .width
    };
    // After `text` on the `row`th 16 px row: the third shows its top half.
    let on = |row: f32, text: &str| Point::new(TEXT_X + width(text), LINE_TOP + 16.0 * row + 4.0);
    let run = |window: &mut Window, content: &mut Content, at: Point, events: &[Event]| {
        let (messages, _) = window.run(prose_lines(content, 2.5), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
    };
    let [down, up] = click();

    let mut content = Content::with_text(text);
    let mut window = window();
    for _ in 0..2 {
        run(&mut window, &mut content, on(0.0, "alpha be"), &click());
    }
    assert_eq!(content.selection().as_deref(), Some("beta"));
    run(
        &mut window,
        &mut content,
        on(0.0, "alpha beta ga"),
        &[shift(true), down.clone()],
    );
    assert_eq!(content.selection().as_deref(), Some("beta gamma"));
    assert_eq!(content.scroll(), (0, 0.0));
    run(&mut window, &mut content, on(2.0, "thi"), &[]);
    assert_eq!(
        content.selection().as_deref(),
        Some("beta gamma\nsecond line\nthird")
    );
    assert_ne!(content.scroll(), (0, 0.0), "the drag's frame");
    run(
        &mut window,
        &mut content,
        on(2.0, "thi"),
        &[up.clone(), shift(false)],
    );

    // A ⇧-click after a triple click.
    let mut content = Content::with_text(text);
    let mut window = self::window();
    for _ in 0..3 {
        run(&mut window, &mut content, on(0.0, "alpha be"), &click());
    }
    assert_eq!(content.selection().as_deref(), Some("alpha beta gamma"));
    run(
        &mut window,
        &mut content,
        on(2.0, "thi"),
        &[shift(true), down, up, shift(false)],
    );
    assert_eq!(
        content.selection().as_deref(),
        Some("alpha beta gamma\nsecond line\nthird line")
    );
    assert_ne!(content.scroll(), (0, 0.0), "the click's frame");
}

/// Text an input method commits (an accent held, a dead key, CJK) and an
/// undo are key presses: a ⇧-click after them grows the selection by
/// characters, as after any key. After a double click they left it growing
/// by words, so the ⇧-click's end jumped to a word's edge.
#[test]
fn after_an_input_methods_text_or_an_undo_a_shift_click_grows_by_characters() {
    let shift = |down: bool| {
        Event::Keyboard(keyboard::Event::ModifiersChanged(if down {
            keyboard::Modifiers::SHIFT
        } else {
            keyboard::Modifiers::empty()
        }))
    };
    let [down, up] = click();
    let shift_click = [shift(true), down, up, shift(false)];
    let run = |window: &mut Window, content: &mut Content, at: Point, events: &[Event]| {
        let (messages, _) = window.run(prose(content, false), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        window.run(prose(content, false), at, &[], tick());
    };
    let first = |text: &str| Point::new(TEXT_X + width(text), MIDDLE);

    // "é" from the accent menu over a double-clicked "beta".
    let mut content = Content::with_text("alpha beta gamma");
    let mut window = window();
    for _ in 0..2 {
        run(&mut window, &mut content, first("alpha be"), &click());
    }
    assert_eq!(content.selection().as_deref(), Some("beta"));
    let commit = iced::advanced::input_method::Event::Commit("é".into());
    run(
        &mut window,
        &mut content,
        first("alpha be"),
        &[Event::InputMethod(commit)],
    );
    assert_eq!(content.text(), "alpha é gamma");
    run(
        &mut window,
        &mut content,
        first("alpha é gam"),
        &shift_click,
    );
    assert_eq!(content.selection().as_deref(), Some(" gam"));

    // ⌘Z after a double click: "X" typed at the end taken back.
    let mut content = Content::with_text("alpha beta gamma");
    let mut window = self::window();
    let end = first("alpha beta gamma");
    run(&mut window, &mut content, end, &click());
    run(&mut window, &mut content, end, &[typed("X")]);
    assert_eq!(content.text(), "alpha beta gammaX");
    for _ in 0..2 {
        run(&mut window, &mut content, first("alpha be"), &click());
    }
    run(
        &mut window,
        &mut content,
        first("alpha be"),
        &command_z(false),
    );
    assert_eq!(content.text(), "alpha beta gamma");
    run(&mut window, &mut content, first("alpha be"), &shift_click);
    assert_eq!(content.selection().as_deref(), Some("ta gamma"));
}

/// A short note in a box six 16 px lines tall, at (20, 20), 280 wide.
fn tall(content: &Content) -> Element<'_, Msg> {
    container(
        text_editor(content)
            .on_action(Msg::Edit)
            .font(font::REGULAR)
            .size(12)
            .line_height(iced::Pixels(16.0))
            .padding(theme::FIELD_PADDING)
            .height(16.0 * 6.0 + theme::FIELD_PADDING.y())
            .caret_color(Studio::ACCENT),
    )
    .width(280)
    .padding(Padding {
        top: 20.0,
        left: 20.0,
        ..Padding::ZERO
    })
    .into()
}

/// A click below the text of a field that shows all of it goes to the end
/// of the text, in its text box or in the padding under it, as a macOS
/// text view's does. The padding's click was moved onto the last line at
/// its x, as in a field scrolled or too full, and went near that line's
/// start in a short note's tall box, while one just above it went to the
/// end.
#[test]
fn a_click_under_the_text_of_a_field_that_shows_it_all_goes_to_its_end() {
    let bottom = LINE_TOP + 16.0 * 6.0;
    let end = Position {
        line: 1,
        column: "second line".len(),
    };
    for (y, place) in [(bottom - 2.0, "the box"), (bottom + 2.0, "the padding")] {
        let mut content = Content::with_text("first line\nsecond line");
        let mut window = window();
        let at = Point::new(TEXT_X + 10.0, y);
        let (messages, _) = window.run(tall(&content), at, &click(), tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        assert_eq!(content.cursor().position, end, "{place}");
    }
}

/// A click in the padding above the text of a field that shows all of it
/// puts the caret on the first line at the click's x, as a macOS text view
/// does, and as one in a scrolled field's padding does. Taken as a click
/// below the text is (left where it landed), it went to the start of the
/// text: cosmic-text puts a point above the first line at its start.
#[test]
fn a_click_over_the_text_of_a_field_that_shows_it_all_goes_onto_its_first_line() {
    let clicked = |y: f32| -> Position {
        let mut content = Content::with_text("first line\nsecond line");
        let mut window = window();
        let at = Point::new(TEXT_X + 30.0, y);
        let (messages, _) = window.run(tall(&content), at, &click(), tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        content.cursor().position
    };
    let on_the_line = clicked(LINE_TOP + 8.0);
    assert_eq!(on_the_line.line, 0);
    assert_ne!(on_the_line.column, 0, "under the middle of its text");
    assert_eq!(clicked(LINE_TOP - 4.0), on_the_line, "the top padding");
}

/// ⌘Z pressed again before the owner has put the last undo's text in (a
/// key repeating faster than the frames) goes back a further step, from
/// the text that undo puts back; so does ⇧⌘Z. It went from the text before
/// the undo, which the history took for a text put in from outside: it
/// forgot every step, and neither key did anything after.
#[test]
fn undo_and_redo_pressed_again_before_a_frame_walk_on_through_the_steps() {
    let mut window = window();
    let mut content = Content::new();
    let at = Point::new(TEXT_X + 1.0, MIDDLE);
    let run = |window: &mut Window, content: &mut Content, events: &[Event]| {
        let (messages, _) = window.run(prose(content, false), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        window.run(prose(content, false), at, &[], tick());
    };
    run(&mut window, &mut content, &click());
    // Four steps: a paste is a step of its own.
    for word in ["one ", "two ", "three ", "four "] {
        window.board = Board(Some(word.into()));
        run(&mut window, &mut content, &command_letter("v"));
    }
    assert_eq!(content.text(), "one two three four ");
    let thrice = |redo: bool| -> Vec<Event> { (0..3).flat_map(|_| command_z(redo)).collect() };
    run(&mut window, &mut content, &thrice(false));
    assert_eq!(content.text(), "one ");
    run(&mut window, &mut content, &thrice(true));
    assert_eq!(content.text(), "one two three four ");
    // The steps are all still there.
    run(&mut window, &mut content, &command_z(false));
    assert_eq!(content.text(), "one two three ");
}

/// ⇧⌘Z puts the caret back at the end of the change it redoes, as ⌘Z puts
/// it at the change it undoes, and the field shows it there. It went where
/// the caret was when ⌘Z was pressed (the end of a long note, after ⌘↓),
/// and the field showed that, the text put back out of view.
#[test]
fn redo_puts_the_caret_at_the_end_of_the_change_it_redoes_and_shows_it() {
    caret::set_scale_factor(1.0);
    let at = Point::new(TEXT_X + 1.0, LINE_TOP + 8.0);
    let run = |window: &mut Window, content: &mut Content, events: &[Event]| {
        let (messages, _) = window.run(prose_lines(content, 6.0), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        window.run(prose_lines(content, 6.0), at, &[], tick());
    };
    let text = six_paragraphs();
    let mut content = Content::new();
    let mut window = window();
    window.board = Board(Some(text.clone()));
    run(&mut window, &mut content, &click());
    run(&mut window, &mut content, &command_letter("v"));
    let middle = Position { line: 3, column: 0 };
    content.move_to(editor::Cursor {
        position: middle,
        selection: None,
    });
    run(&mut window, &mut content, &[]);
    run(
        &mut window,
        &mut content,
        &[typed("M"), typed("I"), typed("D")],
    );
    assert!(content.text().contains("\nMIDp4w1 "));
    run(&mut window, &mut content, &document_key(false, false));
    run(&mut window, &mut content, &command_z(false));
    assert_eq!(content.text(), text);
    assert_eq!(content.cursor().position, middle, "undone");
    run(&mut window, &mut content, &document_key(true, false));
    run(&mut window, &mut content, &command_z(true));
    assert!(content.text().contains("\nMIDp4w1 "));
    assert_eq!(
        content.cursor().position,
        Position { line: 3, column: 3 },
        "redone"
    );
    assert_eq!(caret_rows(&window, 6).len(), 1, "redone, in view");
}

/// A frame of `events` handed in together at `now` on the events' clock,
/// the owner performing what a six-line field published only after them
/// all (as the run loop has it, a frame slower than the keys), and the
/// frame after.
fn handed_in(window: &mut Window, content: &mut Content, events: &[Event], now: Instant) {
    let at = Point::new(TEXT_X + 1.0, LINE_TOP + 8.0);
    let (messages, _) = window.run(prose_lines(content, 6.0), at, events, now);
    for message in messages {
        if let Msg::Edit(action) = message {
            content.perform(action);
        }
    }
    window.run(prose_lines(content, 6.0), at, &[], now);
}

/// `moves`, then `text` typed, handed in together.
fn moved_and_typed(moves: &[Event], text: &str) -> Vec<Event> {
    let keys = text.chars().map(|c| typed(&c.to_string()));
    moves.iter().cloned().chain(keys).collect()
}

/// The lyrics editor's undo with the frames slower than the keys, as a
/// tester typed into 120 lines: "AAA " at the top, then ⌃End and " ZZZ"
/// half a second on, then ⇞ three times and "MMM", each move handed in
/// with the keys after it. The owner performs what the field publishes
/// only after the events in hand, so the field read the caret from before
/// each move: " ZZZ" joined the step of "AAA ", which one ⌘Z took back
/// with the view at the top, or was a step whose ⌘Z put the caret back
/// after "AAA ", away from the change. A move ends a step however soon the
/// keys come after it, and each ⌘Z puts the caret back at its change, in
/// view.
#[test]
fn a_move_handed_in_with_the_keys_after_it_starts_a_step_that_undoes_in_view() {
    caret::set_scale_factor(1.0);
    let t0 = Instant::now();
    let ms = |n: u64| t0 + Duration::from_millis(n);
    let text = (1..=120)
        .map(|i| format!("L{i:03} night sky"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut content = Content::with_text(&text);
    let mut window = window();
    handed_in(&mut window, &mut content, &click(), ms(0));
    let top = moved_and_typed(&document_key(true, false), "AAA ");
    handed_in(&mut window, &mut content, &top, ms(1000));
    let end = moved_and_typed(&document_key(false, false), " ZZZ");
    handed_in(&mut window, &mut content, &end, ms(1500));
    let pages = [key(Named::PageUp), key(Named::PageUp), key(Named::PageUp)];
    handed_in(
        &mut window,
        &mut content,
        &moved_and_typed(&pages, "MMM"),
        ms(2000),
    );
    let typed_in = content.text();
    assert!(typed_in.starts_with("AAA L001 "), "{typed_in}");
    assert!(typed_in.ends_with("L120 night sky ZZZ"), "{typed_in}");
    let (line, row) = typed_in
        .lines()
        .enumerate()
        .find(|(_, row)| row.contains("MMM"))
        .expect("MMM typed");
    assert!((1..119).contains(&line), "pages up from the end: {line}");
    let mmm = Position {
        line,
        column: row.find("MMM").expect("MMM"),
    };
    let zzz = Position {
        line: 119,
        column: "L120 night sky".len(),
    };
    let aaa = Position { line: 0, column: 0 };

    for (n, (gone, kept, at)) in [
        ("MMM", vec!["AAA ", " ZZZ"], mmm),
        (" ZZZ", vec!["AAA "], zzz),
        ("AAA ", vec![], aaa),
    ]
    .into_iter()
    .enumerate()
    {
        handed_in(
            &mut window,
            &mut content,
            &command_z(false),
            ms(3000 + 100 * n as u64),
        );
        let undone = content.text();
        assert!(!undone.contains(gone), "undo {n} takes {gone:?} back");
        for kept in kept {
            assert!(undone.contains(kept), "undo {n} keeps {kept:?}");
        }
        assert_eq!(content.cursor().position, at, "undo {n}: at its change");
        assert_eq!(caret_rows(&window, 6).len(), 1, "undo {n}: in view");
    }
    assert_eq!(content.text(), text);
}

/// An edit, a move and an edit handed in together are two steps, each
/// undone and redone on its own; and a redo puts the caret back after
/// the change it redoes when a move came in with the edit. The field read
/// the text and the caret from before all of them: the two edits were one
/// step, and the redo put the caret where the move took it, out of view.
#[test]
fn edits_and_moves_handed_in_together_are_undone_and_redone_one_by_one() {
    caret::set_scale_factor(1.0);
    let t0 = Instant::now();
    let ms = |n: u64| t0 + Duration::from_millis(n);
    let text = (1..=20)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let end = Position {
        line: 19,
        column: "line 20".len(),
    };
    let mut content = Content::with_text(&text);
    let mut window = window();
    handed_in(&mut window, &mut content, &click(), ms(0));
    let mut keys = vec![typed("a")];
    keys.extend(document_key(false, false));
    keys.push(typed("z"));
    handed_in(&mut window, &mut content, &keys, ms(1000));
    assert_eq!(content.text(), format!("a{text}z"));

    handed_in(&mut window, &mut content, &command_z(false), ms(2000));
    assert_eq!(content.text(), format!("a{text}"), "z alone undone");
    assert_eq!(content.cursor().position, end);
    handed_in(&mut window, &mut content, &command_z(false), ms(2100));
    assert_eq!(content.text(), text, "then a");
    handed_in(&mut window, &mut content, &command_z(true), ms(2200));
    assert_eq!(content.text(), format!("a{text}"), "a redone");
    assert_eq!(content.cursor().position, Position { line: 0, column: 1 });
    handed_in(&mut window, &mut content, &command_z(true), ms(2300));
    assert_eq!(content.text(), format!("a{text}z"), "then z");

    // "X" typed at the end and ⌃Home handed in with it: redone, the caret
    // goes after "X", at the end, not to the top.
    let mut keys = vec![typed("X")];
    keys.extend(document_key(true, false));
    handed_in(&mut window, &mut content, &keys, ms(3000));
    handed_in(&mut window, &mut content, &command_z(false), ms(4000));
    assert_eq!(content.text(), format!("a{text}z"));
    handed_in(&mut window, &mut content, &command_z(true), ms(4100));
    assert_eq!(content.text(), format!("a{text}zX"));
    assert_eq!(
        content.cursor().position,
        Position {
            line: 19,
            column: "line 20zX".len()
        },
        "redone, after X"
    );
    assert_eq!(caret_rows(&window, 6).len(), 1, "redone, in view");
}

/// A short multi-line field (a form's two-line Summary, which grows to two
/// lines and then scrolls) goes back to the start of its text when it
/// loses the focus, by a click elsewhere, Escape or Tab, as a one-line
/// field does: typed to its end, it went on showing its last lines in a
/// form the user had left. Shift+Tab back shows its caret again, where it
/// was. A field as tall as its place keeps its scroll, as a text view does.
#[test]
fn a_short_multi_line_field_goes_back_to_its_start_when_it_loses_the_focus() {
    use crate::ui::core::widgets::focus_traversal::focus_scope;
    caret::set_scale_factor(1.0);
    let text = (1..=6)
        .map(|i| format!("Summary line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut content = Content::with_text(&text);
    let name = Content::with_text("Name");
    let at = Point::new(TEXT_X + 1.0, LINE_TOP + 8.0);
    let away = Point::new(390.0, 190.0);
    let mut window = window();
    let run = |window: &mut Window, content: &mut Content, at: Point, events: &[Event]| {
        let now = tick();
        let form = focus_scope(column![prose_lines(content, 2.0), prose_lines(&name, 2.0)]);
        let (messages, _) = window.run(form, at, events, now);
        // Only the first field moves its caret here (the second is only
        // tabbed through).
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        let form = focus_scope(column![prose_lines(content, 2.0), prose_lines(&name, 2.0)]);
        window.run(form, at, &[], now);
    };
    let start = (0, 0.0);
    run(&mut window, &mut content, at, &click());
    run(&mut window, &mut content, at, &document_key(false, false));
    let end = content.scroll();
    assert_ne!(end, start, "typed to its end");
    assert_eq!(caret_rows(&window, 2).len(), 1, "its caret in view");

    // A click elsewhere: back to its start, the caret where it was.
    run(&mut window, &mut content, away, &click());
    assert_eq!(content.scroll(), start, "a click elsewhere");
    assert_eq!(content.cursor().position.line, 5);

    // Tab back with Shift (round the form from nothing focused: the last
    // field, then this one): its caret shows again, at the end.
    run(
        &mut window,
        &mut content,
        away,
        &held(keyboard::Modifiers::SHIFT, Named::Tab),
    );
    run(
        &mut window,
        &mut content,
        away,
        &held(keyboard::Modifiers::SHIFT, Named::Tab),
    );
    assert_eq!(content.scroll(), end, "focused by Shift+Tab");
    assert_eq!(caret_rows(&window, 2).len(), 1, "its caret in view again");

    // Tab on to the next field: back to its start.
    run(&mut window, &mut content, away, &[key(Named::Tab)]);
    assert_eq!(content.scroll(), start, "Tab away");

    // Escape: back to its start too.
    run(&mut window, &mut content, at, &click());
    run(&mut window, &mut content, at, &document_key(false, false));
    assert_ne!(content.scroll(), start);
    run(&mut window, &mut content, at, &[key(Named::Escape)]);
    assert_eq!(content.scroll(), start, "Escape");

    // A field as tall as its place, the lyrics' editor's way, keeps its
    // scroll.
    fn tall(content: &Content) -> Element<'_, Msg> {
        container(
            text_editor(content)
                .on_action(Msg::Edit)
                .size(12)
                .line_height(iced::Pixels(16.0))
                .padding(theme::FIELD_PADDING)
                .height(32.0 + theme::FIELD_PADDING.y()),
        )
        .width(280)
        .padding(Padding {
            top: 20.0,
            left: 20.0,
            ..Padding::ZERO
        })
        .into()
    }
    let mut lyrics = Content::with_text(&text);
    let mut window = self::window();
    let run = |window: &mut Window, content: &mut Content, at: Point, events: &[Event]| {
        let now = tick();
        let (messages, _) = window.run(tall(content), at, events, now);
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        window.run(tall(content), at, &[], now);
    };
    run(&mut window, &mut lyrics, at, &click());
    run(&mut window, &mut lyrics, at, &document_key(false, false));
    let end = lyrics.scroll();
    assert_ne!(end, start);
    run(&mut window, &mut lyrics, away, &click());
    assert_eq!(lyrics.scroll(), end, "a text view keeps its scroll");
}

/// `count` lines of "alpha beta gamma" and their number: each word at the
/// same place on every line.
fn numbered_lines(count: usize) -> String {
    (1..=count)
        .map(|i| format!("alpha beta gamma {i}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A drag in a six-line prose field over `content`, in a window with room
/// above and below it: `at` with `events`, handled on the test's clock
/// (100 ms a frame), its edits performed.
fn drag_run(window: &mut Window, content: &mut Content, at: Point, events: &[Event]) {
    let (messages, _) = window.run(prose_lines(content, 6.0), at, events, tick());
    for message in messages {
        if let Msg::Edit(action) = message {
            content.perform(action);
        }
    }
}

/// The bottom of [`drag_run`]'s six-line text box.
const SIX_LINES_BOTTOM: f32 = LINE_TOP + 16.0 * 6.0;

/// A drag held below a multi-line field goes on scrolling it while the
/// button is held, a line at a time as far as the pointer lies past the
/// edge each 50 ms (faster further out), the selection's end on the last
/// line in view; let go, it stops. The field took only the moves inside
/// it, so it scrolled to the line just past its edge, then stopped.
#[test]
fn a_drag_held_below_a_multi_line_field_keeps_scrolling_it_until_let_go() {
    let mut content = Content::with_text(&numbered_lines(60));
    let mut window = Window::new(Size::new(400.0, 400.0));
    // From the start of the first line (the left padding), to the ends of
    // the lines (right of the text).
    drag_run(
        &mut window,
        &mut content,
        Point::new(TEXT_X - 4.0, LINE_TOP + 8.0),
        &[press(mouse::Button::Left)],
    );
    let x = TEXT_X + 220.0;
    let end_in_view = |content: &Content| {
        let (line, vertical) = content.scroll();
        assert_eq!(vertical, 0.0);
        let last = line + 5;
        assert_eq!(
            content.cursor().position,
            Position {
                line: last,
                column: format!("alpha beta gamma {}", last + 1).len(),
            },
            "the end on the last line in view"
        );
        line
    };

    // Half a line out: a line every other frame, and on.
    let mut lines = Vec::new();
    for _ in 0..6 {
        drag_run(
            &mut window,
            &mut content,
            Point::new(x, SIX_LINES_BOTTOM + 8.0),
            &[],
        );
        lines.push(end_in_view(&content));
    }
    assert_eq!(lines, [0, 1, 1, 2, 2, 3], "half a line a frame");

    // Four lines out: four lines a frame.
    for _ in 0..3 {
        drag_run(
            &mut window,
            &mut content,
            Point::new(x, SIX_LINES_BOTTOM + 64.0),
            &[],
        );
        lines.push(end_in_view(&content));
    }
    assert_eq!(lines[6..], [7, 11, 15], "four lines a frame");
    assert!(content
        .selection()
        .is_some_and(|selected| selected.starts_with("alpha beta gamma 1\n")
            && selected.ends_with("alpha beta gamma 21")));

    // Let go, it stops where it was.
    let at = Point::new(x, SIX_LINES_BOTTOM + 64.0);
    drag_run(
        &mut window,
        &mut content,
        at,
        &[release(mouse::Button::Left)],
    );
    let (scroll, selection) = (content.scroll(), content.selection());
    for _ in 0..3 {
        drag_run(&mut window, &mut content, at, &[]);
    }
    assert_eq!(content.scroll(), scroll);
    assert_eq!(content.selection(), selection);
}

/// A drag held above a multi-line field scrolls it up while the button is
/// held, the selection's end on the first line in view. The field took
/// no move above it: it never scrolled up.
#[test]
fn a_drag_held_above_a_multi_line_field_scrolls_it_up() {
    let mut content = Content::with_text(&numbered_lines(60));
    let mut window = Window::new(Size::new(400.0, 400.0));
    content.perform(Action::Move(editor::Motion::DocumentEnd));
    drag_run(&mut window, &mut content, Point::new(0.0, 300.0), &[]);
    assert_eq!(content.scroll(), (54, 0.0), "at the end");

    // From the end of the fourth line in view, to the starts of the
    // lines (left of the text).
    drag_run(
        &mut window,
        &mut content,
        Point::new(TEXT_X + 220.0, LINE_TOP + 16.0 * 3.0 + 8.0),
        &[press(mouse::Button::Left)],
    );
    let mut lines = Vec::new();
    for at in [-16.0, -16.0, -16.0, -64.0, -64.0] {
        drag_run(
            &mut window,
            &mut content,
            Point::new(TEXT_X - 30.0, LINE_TOP + at),
            &[],
        );
        let (line, _) = content.scroll();
        assert_eq!(
            content.cursor().position,
            Position { line, column: 0 },
            "the end at the start of the first line in view"
        );
        lines.push(line);
    }
    assert_eq!(lines, [53, 52, 51, 47, 43]);
    assert!(content
        .selection()
        .is_some_and(|selected| selected.starts_with("alpha beta gamma 44\n")
            && selected.ends_with("alpha beta gamma 58")));

    drag_run(
        &mut window,
        &mut content,
        Point::new(TEXT_X - 30.0, LINE_TOP - 64.0),
        &[release(mouse::Button::Left)],
    );
    drag_run(
        &mut window,
        &mut content,
        Point::new(TEXT_X - 30.0, LINE_TOP - 64.0),
        &[],
    );
    assert_eq!(content.scroll().0, 43, "let go");
}

/// A double click's drag held below the field grows the word it selected
/// by words as the field scrolls, and a triple click's the line by lines:
/// the end at the edge of the word or the line under the pointer, on the
/// last line in view. Neither drag did anything.
#[test]
fn a_double_or_triple_click_drag_held_below_the_field_scrolls_by_words_or_lines() {
    let width = |text: &str| {
        laid(&spec(text, 12.0, font::REGULAR), f32::INFINITY)
            .min_bounds
            .width
    };
    // In "beta" on the second line.
    let beta = Point::new(TEXT_X + width("alpha be"), LINE_TOP + 16.0 + 8.0);
    let below = Point::new(beta.x, SIX_LINES_BOTTOM + 32.0);
    for clicks in [2, 3] {
        let mut content = Content::with_text(&numbered_lines(60));
        let mut window = Window::new(Size::new(400.0, 400.0));
        for _ in 1..clicks {
            drag_run(&mut window, &mut content, beta, &click());
        }
        drag_run(
            &mut window,
            &mut content,
            beta,
            &[press(mouse::Button::Left)],
        );
        for _ in 0..3 {
            drag_run(&mut window, &mut content, below, &[]);
        }
        let (line, _) = content.scroll();
        assert_eq!(line, 6, "two lines a frame");
        let last = line + 5;
        let (start, column) = if clicks == 2 {
            ("beta gamma 2\n", "alpha beta".len())
        } else {
            (
                "alpha beta gamma 2\n",
                format!("alpha beta gamma {}", last + 1).len(),
            )
        };
        assert_eq!(
            content.cursor().position,
            Position { line: last, column },
            "{clicks} clicks"
        );
        let selected = content.selection().unwrap_or_default();
        assert!(selected.starts_with(start), "{clicks} clicks: {selected:?}");
        drag_run(
            &mut window,
            &mut content,
            below,
            &[release(mouse::Button::Left)],
        );
    }
}

/// A drag held below a multi-line field stops when the window loses its
/// focus, as when it is let go: alt-tab on Windows, or a compositor's
/// switch on Wayland, sends the release to the other window. The field
/// went on scrolling and publishing its drag every 50 ms for good,
/// unfocused too, and any move anywhere in the window after, no button
/// held, moved the selection.
#[test]
fn a_drag_stops_when_the_window_loses_focus_before_its_release() {
    let mut content = Content::with_text(&numbered_lines(60));
    let mut window = Window::new(Size::new(400.0, 400.0));
    let inside = Point::new(TEXT_X + 30.0, LINE_TOP + 8.0);
    let below = Point::new(TEXT_X + 30.0, SIX_LINES_BOTTOM + 64.0);
    drag_run(
        &mut window,
        &mut content,
        inside,
        &[press(mouse::Button::Left)],
    );
    drag_run(&mut window, &mut content, below, &[]);
    assert_ne!(content.scroll(), (0, 0.0), "scrolling");
    drag_run(
        &mut window,
        &mut content,
        below,
        &[Event::Window(window::Event::Unfocused)],
    );
    let (scroll, selection) = (content.scroll(), content.selection());
    // Frames while unfocused, then focused again and moves below the
    // field and over it.
    for (at, events) in [
        (below, vec![]),
        (below, vec![]),
        (below, vec![Event::Window(window::Event::Focused)]),
        (Point::new(TEXT_X + 100.0, LINE_TOP + 40.0), vec![]),
        (below, vec![]),
    ] {
        drag_run(&mut window, &mut content, at, &events);
        assert_eq!(content.scroll(), scroll);
        assert_eq!(content.selection(), selection);
    }
}

/// A press after a drag whose release never came (sent elsewhere, the
/// window keeping its focus) starts a drag of its own: the field scrolled
/// on toward the edge the last drag was held past, from the press's own
/// frame, before the pointer had moved.
#[test]
fn a_press_after_a_lost_release_does_not_scroll_toward_the_old_edge() {
    let mut content = Content::with_text(&numbered_lines(60));
    let mut window = Window::new(Size::new(400.0, 400.0));
    let inside = Point::new(TEXT_X + 30.0, LINE_TOP + 8.0);
    let below = Point::new(TEXT_X + 30.0, SIX_LINES_BOTTOM + 64.0);
    drag_run(
        &mut window,
        &mut content,
        inside,
        &[press(mouse::Button::Left)],
    );
    drag_run(&mut window, &mut content, below, &[]);
    let scroll = content.scroll();
    assert_ne!(scroll, (0, 0.0), "scrolling");
    // The pointer back over the field unseen, and a press there, held.
    let back = Point::new(TEXT_X + 30.0, LINE_TOP + 40.0);
    for events in [vec![press(mouse::Button::Left)], vec![], vec![]] {
        let (messages, _) = window.run_in_place(prose_lines(&content, 6.0), back, &events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        assert_eq!(content.scroll(), scroll);
    }
}

/// A drag held still past the end of the text it would scroll toward
/// publishes nothing and asks for no frame: below a field that shows all
/// of its text or is scrolled to its end, above one at its top. It
/// scrolled by nothing, published its drag and laid the field out every
/// 50 ms until the release.
#[test]
fn a_drag_held_past_an_end_it_cannot_scroll_toward_asks_for_no_frames() {
    fn field(content: &Content, read_only: bool) -> Element<'_, Msg> {
        container(
            text_editor(content)
                .on_action(Msg::Edit)
                .read_only(read_only)
                .font(font::REGULAR)
                .size(12)
                .line_height(iced::Pixels(16.0))
                .padding(theme::FIELD_PADDING)
                .max_height(16.0 * 6.0 + theme::FIELD_PADDING.y()),
        )
        .width(280)
        .padding(Padding {
            top: 20.0,
            left: 20.0,
            ..Padding::ZERO
        })
        .into()
    }
    let x = TEXT_X + 30.0;
    let below = SIX_LINES_BOTTOM + 40.0;
    let above = LINE_TOP - 40.0;
    let long = numbered_lines(60);
    for (text, at_end, to, read_only, case) in [
        (
            "first line\nsecond line",
            false,
            below,
            true,
            "short, below",
        ),
        (long.as_str(), true, below, true, "at its end, below"),
        (long.as_str(), false, above, true, "at its top, above"),
        (long.as_str(), true, below, false, "editable, below"),
    ] {
        let mut content = Content::with_text(text);
        if at_end {
            content.perform(Action::Move(editor::Motion::DocumentEnd));
        }
        let mut window = Window::new(Size::new(400.0, 400.0));
        // Laid out, pressed in the field, moved past its edge, then held
        // still there.
        let mut published = Vec::new();
        for (y, events, still) in [
            (LINE_TOP + 40.0, vec![], false),
            (LINE_TOP + 40.0, vec![press(mouse::Button::Left)], false),
            (to, vec![], false),
            (to, vec![], true),
            (to, vec![], true),
            (to, vec![], true),
        ] {
            let at = Point::new(x, y);
            let (messages, _) = if still {
                window.run_in_place(field(&content, read_only), at, &events, tick())
            } else {
                window.run(field(&content, read_only), at, &events, tick())
            };
            for message in messages {
                if let Msg::Edit(action) = message {
                    if still {
                        published.push(action.clone());
                    }
                    content.perform(action);
                }
            }
            if still && read_only {
                assert_eq!(window.redraw, window::RedrawRequest::Wait, "{case}");
            }
        }
        assert!(published.is_empty(), "{case}: {published:?}");
    }
}

/// A drag in a one-line field ends when the window loses its focus, its
/// release perhaps sent to the other window (alt-tab on Windows): a move
/// anywhere in the window after, no button held, went on moving the
/// selection.
#[test]
fn a_one_line_fields_drag_ends_when_the_window_loses_focus() {
    let value = "alpha beta gamma";
    let mut window = window();
    let start = Point::new(TEXT_X + 1.0, MIDDLE);
    window.run(field(value), start, &[press(mouse::Button::Left)], tick());
    for event in [window::Event::Unfocused, window::Event::Focused] {
        window.run(field(value), start, &[Event::Window(event)], tick());
    }
    let end = Point::new(TEXT_X + width(value) + 10.0, MIDDLE + 30.0);
    window.run(field(value), end, &[], tick());
    let (messages, _) = window.run(field(value), end, &[typed("X")], tick());
    assert_eq!(input_of(messages).as_deref(), Some("Xalpha beta gamma"));
}

/// A drag held below a long field selects to the end of its text once the
/// field is scrolled to its end, as below a field that shows all of its
/// text, and one held above it to its start once at its top, as macOS's
/// fields do: by characters, words and lines. Moved onto the last line in
/// view at the pointer's x, the drag stopped short of the last line's end
/// (and above, of the first line's start). A click under the last line of
/// a field at its end goes to the end of the text too.
#[test]
fn a_drag_held_past_a_long_fields_end_selects_to_the_end_of_its_text() {
    let width = |text: &str| {
        laid(&spec(text, 12.0, font::REGULAR), f32::INFINITY)
            .min_bounds
            .width
    };
    let text = numbered_lines(60);
    let start = Position { line: 0, column: 0 };
    let end = Position {
        line: 59,
        column: "alpha beta gamma 60".len(),
    };
    // A drag from "be|ta" on the `row`th line in view, by `clicks`, held at
    // `y` with the pointer under where it started: where its end went.
    let held = |at_end: bool, row: f32, clicks: usize, y: f32| {
        let mut content = Content::with_text(&text);
        if at_end {
            content.perform(Action::Move(editor::Motion::DocumentEnd));
        }
        let mut window = Window::new(Size::new(400.0, 400.0));
        drag_run(&mut window, &mut content, Point::new(0.0, 300.0), &[]);
        let beta = Point::new(TEXT_X + width("alpha be"), LINE_TOP + 16.0 * row + 8.0);
        for _ in 1..clicks {
            drag_run(&mut window, &mut content, beta, &click());
        }
        drag_run(
            &mut window,
            &mut content,
            beta,
            &[press(mouse::Button::Left)],
        );
        let past = Point::new(beta.x, y);
        for _ in 0..20 {
            drag_run(&mut window, &mut content, past, &[]);
        }
        drag_run(
            &mut window,
            &mut content,
            past,
            &[release(mouse::Button::Left)],
        );
        (content.scroll(), content.cursor().position)
    };
    for clicks in [1, 2, 3] {
        let below = held(false, 1.0, clicks, SIX_LINES_BOTTOM + 80.0);
        assert_eq!(below, ((54, 0.0), end), "{clicks} clicks, below");
        let above = held(true, 3.0, clicks, LINE_TOP - 80.0);
        assert_eq!(above, ((0, 0.0), start), "{clicks} clicks, above");
    }

    // A click in the bottom padding of the field scrolled to its end, the
    // caret left at the start.
    let mut content = Content::with_text(&text);
    let mut window = Window::new(Size::new(400.0, 400.0));
    drag_run(&mut window, &mut content, Point::new(0.0, 300.0), &[]);
    content.perform(Action::Scroll { lines: 1000 });
    drag_run(&mut window, &mut content, Point::new(0.0, 300.0), &[]);
    assert_eq!(content.scroll(), (54, 0.0));
    let padding = Point::new(TEXT_X + 10.0, SIX_LINES_BOTTOM + 2.0);
    drag_run(&mut window, &mut content, padding, &click());
    assert_eq!(content.cursor().position, end, "a click in the padding");
}

/// `named` pressed with `modifiers` held, as winit reports it: the
/// modifiers, the key with them and no text, the modifiers let go.
fn held(modifiers: keyboard::Modifiers, named: Named) -> [Event; 3] {
    [
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(named),
            modified_key: keyboard::Key::Named(named),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        }),
        Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::empty(),
        )),
    ]
}

/// The keys to the end of the text (to its start with `start`), ⇧ held
/// with `shift`: ⌘↓ on macOS, ⌃End elsewhere.
fn document_key(start: bool, shift: bool) -> [Event; 3] {
    let (jump, named) = if cfg!(target_os = "macos") {
        let named = if start {
            Named::ArrowUp
        } else {
            Named::ArrowDown
        };
        (keyboard::Modifiers::LOGO, named)
    } else {
        let named = if start { Named::Home } else { Named::End };
        (keyboard::Modifiers::CTRL, named)
    };
    let shift = if shift {
        keyboard::Modifiers::SHIFT
    } else {
        keyboard::Modifiers::empty()
    };
    held(jump | shift, named)
}

/// Every keyboard move and edit shows a multi-line field's caret in its
/// own text. ⌃End (⌘↓) after ↓ left the field showing its first lines,
/// and typing there too, and ← from a paragraph's start to the end of a
/// long one above showed that one's first line: cosmic-text laid out a
/// caret at a line's end that ↓ or ← had left `After` at its line's start.
/// A forward delete with the caret scrolled away left it there.
#[test]
fn every_keyboard_move_and_edit_shows_a_multi_line_fields_caret() {
    caret::set_scale_factor(1.0);
    let words: Vec<String> = (0..200).map(|i| format!("note{i}")).collect();
    let paragraph = words.join(" ");
    let mut content = Content::with_text(&format!("{paragraph}\n{paragraph}"));
    let mut window = window();
    let at = Point::new(TEXT_X + 1.0, LINE_TOP + 8.0);
    // At a tick of the test's clock, as in
    // `undo_and_redo_in_a_long_field_put_the_caret_back_in_view`.
    let run = |window: &mut Window, content: &mut Content, events: &[Event]| {
        let now = tick();
        let (messages, _) = window.run(prose_lines(content, 4.0), at, events, now);
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
        // The frame that lays out what the owner did.
        window.run(prose_lines(content, 4.0), at, &[], now);
    };
    // Which of the field's four 16 px rows the caret is drawn on.
    let rows = |window: &Window| -> Vec<u32> {
        (0..4)
            .filter(|row| {
                let y = (LINE_TOP + 16.0 * *row as f32 + 8.0) as u32;
                (TEXT_X as u32..(TEXT_X + BOX) as u32)
                    .any(|x| near(window.pixel(x, y), Studio::ACCENT))
            })
            .collect()
    };
    run(&mut window, &mut content, &click());
    assert_eq!(rows(&window), [0]);
    for row in 1..4 {
        run(&mut window, &mut content, &[key(Named::ArrowDown)]);
        assert_eq!(rows(&window), [row]);
    }
    run(&mut window, &mut content, &document_key(false, false));
    assert_eq!(rows(&window), [3], "the end");
    run(&mut window, &mut content, &[typed("Q")]);
    assert!(content.text().ends_with("note199Q"));
    assert_eq!(rows(&window), [3], "typed at the end");
    run(&mut window, &mut content, &[key(Named::PageUp)]);
    assert_eq!(rows(&window).len(), 1, "page up");
    run(&mut window, &mut content, &document_key(false, false));
    assert_eq!(rows(&window), [3], "the end after page up");
    run(&mut window, &mut content, &document_key(true, false));
    assert_eq!(rows(&window), [0], "the start");
    run(&mut window, &mut content, &[key(Named::PageDown)]);
    assert_eq!(rows(&window).len(), 1, "page down");
    for named in [Named::End, Named::Home] {
        run(&mut window, &mut content, &[key(named)]);
        assert_eq!(rows(&window).len(), 1, "{named:?}");
    }

    // ← from the second paragraph's start: the end of the first.
    content.move_to(editor::Cursor {
        position: Position { line: 1, column: 0 },
        selection: None,
    });
    run(&mut window, &mut content, &[]);
    assert_eq!(rows(&window).len(), 1);
    run(&mut window, &mut content, &[key(Named::ArrowLeft)]);
    assert_eq!(content.cursor().position.line, 0);
    assert_eq!(rows(&window).len(), 1, "the first paragraph's end");

    // ⇧⌃End (⇧⌘↓) after ↓ selects to the end and shows it: the field's
    // top row is in the selection.
    run(&mut window, &mut content, &document_key(true, false));
    let field = window.pixel(TEXT_X as u32 + 1, LINE_TOP as u32 + 1);
    run(&mut window, &mut content, &[key(Named::ArrowDown)]);
    run(&mut window, &mut content, &document_key(false, true));
    let top = window.pixel(TEXT_X as u32 + 1, LINE_TOP as u32 + 1);
    assert!(!near(top, field), "{top:?} on {field:?}");

    // A forward delete at the start, scrolled out of view, shows it.
    run(&mut window, &mut content, &document_key(true, false));
    content.perform(Action::Scroll { lines: 12 });
    run(&mut window, &mut content, &[]);
    assert_eq!(rows(&window), Vec::<u32>::new(), "scrolled away");
    run(&mut window, &mut content, &[key(Named::Delete)]);
    assert!(content.text().starts_with("ote0 "));
    assert_eq!(rows(&window), [0], "deleted");
}

/// A key repeating faster than the frames still has the view around follow
/// the caret: each key put the reveal back to waiting for a frame, so none
/// came until the key was let go.
#[test]
fn a_key_in_every_frame_still_reveals_the_caret() {
    let lines: Vec<String> = (0..20).map(|i| format!("line {i}")).collect();
    let mut content = Content::with_text(&lines.join("\n"));
    let mut window = window();
    let at = Point::new(TEXT_X + 1.0, MIDDLE);
    // One frame: its events, its redraw, then the owner performs what the
    // field published.
    let frame = |window: &mut Window, content: &mut Content, events: &[Event]| {
        let (messages, _) = window.run(prose(content, false), at, events, tick());
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
    };
    frame(&mut window, &mut content, &click());
    frame(&mut window, &mut content, &[]);
    let mut revealed = Vec::new();
    for _ in 0..6 {
        frame(&mut window, &mut content, &[key(Named::ArrowDown)]);
        let requests = window.requests(prose(&content, false));
        revealed.push(requests.iter().any(|r| !r.animate));
    }
    assert_eq!(content.cursor().position.line, 6);
    assert!(
        revealed.chunks(2).all(|two| two.contains(&true)),
        "{revealed:?}"
    );
}

/// `field` with a layer over it that takes every key while `dialog` (as
/// the app's dialogs do), under the app's root.
fn under_a_dialog(field: Element<'_, Msg>, dialog: bool) -> Element<'_, Msg> {
    use crate::ui::core::widgets::{held_modifiers, holds_keyboard::holds_keyboard};
    let mut layers = iced::widget::stack![field];
    if dialog {
        layers = layers.push(holds_keyboard(Space::new()));
    }
    held_modifiers::track(layers)
}

/// The single-line field's selection.
struct ReadSelection(Option<Option<(usize, usize)>>, Value);

impl iced::advanced::widget::Operation for ReadSelection {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation)) {
        operate(self);
    }

    fn custom(
        &mut self,
        _id: Option<&iced::widget::Id>,
        _bounds: iced::Rectangle,
        state: &mut dyn std::any::Any,
    ) {
        if let Some(state) = state.downcast_ref::<input::State>() {
            self.0.get_or_insert(state.cursor().selection(&self.1));
        }
    }
}

/// ⇧ let go while a dialog over a field took the keys left the field
/// holding it: a plain click in it afterwards grew the selection.
#[test]
fn shift_let_go_under_a_dialog_is_let_go_for_the_field_beneath() {
    let modifiers = |m| Event::Keyboard(keyboard::Event::ModifiersChanged(m));
    // A click at `first`, ⇧ held, a dialog up and ⇧ let go under it, the
    // dialog gone, and a plain click at `then`.
    let steps = |first: Point, then: Point| -> [(Point, Vec<Event>, bool); 4] {
        [
            (first, click().to_vec(), false),
            (first, vec![modifiers(keyboard::Modifiers::SHIFT)], false),
            (first, vec![modifiers(keyboard::Modifiers::empty())], true),
            (then, click().to_vec(), false),
        ]
    };

    let mut content = Content::with_text("alpha beta gamma\nsecond line here");
    let mut window = window();
    for (at, events, dialog) in steps(
        Point::new(TEXT_X + width("alpha"), MIDDLE),
        Point::new(TEXT_X + width("alpha beta"), MIDDLE),
    ) {
        let (messages, _) = window.run(
            under_a_dialog(prose(&content, false), dialog),
            at,
            &events,
            Instant::now(),
        );
        for message in messages {
            if let Msg::Edit(action) = message {
                content.perform(action);
            }
        }
    }
    assert_eq!(content.selection(), None, "the multi-line field");

    let value = "one two three";
    let mut window = self::window();
    for (at, events, dialog) in steps(
        Point::new(TEXT_X + width("one"), MIDDLE),
        Point::new(TEXT_X + width("one two"), MIDDLE),
    ) {
        window.run(
            under_a_dialog(field(value), dialog),
            at,
            &events,
            Instant::now(),
        );
    }
    let mut ui = UserInterface::build(
        under_a_dialog(field(value), false),
        window.size,
        std::mem::take(&mut window.cache),
        &mut window.renderer,
    );
    let mut read = ReadSelection(None, Value::new(value));
    ui.operate(&window.renderer, &mut read);
    assert_eq!(read.0, Some(None), "the single-line field");
}

/// `field` under the app's root, with a studio menu open over the window
/// while `menu` (a take's right-click menu, whose barrier keeps the
/// pointer and the keys from the page).
fn under_a_menu(field: Element<'_, Msg>, menu: bool) -> Element<'_, Msg> {
    use crate::ui::core::widgets::held_modifiers;
    use crate::ui::song_practice_detail::widgets::track_context_menu::menu_host;
    let menu = menu.then(|| Space::new().width(100).height(40).into());
    held_modifiers::track(iced::widget::stack![
        field,
        menu_host(Space::new(), menu, Msg::Tap)
    ])
}

/// ⇧ or ⌘ let go while a menu was up: the menu took the change, and every
/// field afterwards still held it (one opened from the menu, a rename
/// dialog's, too). A plain click grew the selection, and a typed letter
/// ran its ⌘ shortcut instead of typing.
#[test]
fn a_modifier_let_go_under_a_menu_is_let_go_for_a_field_afterwards() {
    let modifiers = |m| Event::Keyboard(keyboard::Event::ModifiersChanged(m));
    let value = "one two three";
    let first = Point::new(TEXT_X + width("one"), MIDDLE);
    let then = Point::new(TEXT_X + width("one two"), MIDDLE);
    // A click, the modifier held, a menu up and the modifier let go under
    // it, the menu gone, then a plain click or a letter.
    let steps = |held: Event, last: Vec<Event>, at: Point| {
        [
            (first, click().to_vec(), false),
            (first, vec![held], false),
            (first, vec![modifiers(keyboard::Modifiers::empty())], true),
            (at, last, false),
        ]
    };

    let mut window = window();
    let shift = modifiers(keyboard::Modifiers::SHIFT);
    for (at, events, menu) in steps(shift, click().to_vec(), then) {
        window.run(
            under_a_menu(field(value), menu),
            at,
            &events,
            Instant::now(),
        );
    }
    let mut ui = UserInterface::build(
        under_a_menu(field(value), false),
        window.size,
        std::mem::take(&mut window.cache),
        &mut window.renderer,
    );
    let mut read = ReadSelection(None, Value::new(value));
    ui.operate(&window.renderer, &mut read);
    assert_eq!(read.0, Some(None), "⇧ let go: no selection");

    let mut window = self::window();
    let mut input = None;
    for (at, events, menu) in steps(command(), vec![typed("a")], first) {
        let (messages, _) = window.run(
            under_a_menu(field(value), menu),
            at,
            &events,
            Instant::now(),
        );
        input = input_of(messages).or(input);
    }
    assert_eq!(input.as_deref(), Some("onea two three"), "⌘ let go: typed");
}

/// ⌘↑ and ⌘↓ go to the start and the end of the text, as a macOS text
/// view's do; iced's editor moved a line. ⌘← and ⌘→ go to the end of the
/// line they point to: in a line read from the right, the other way than in
/// the rest, which iced's editor sees to. (Only macOS holds ⌘ for them:
/// the mapping is checked here with it held.)
#[test]
fn command_and_an_arrow_go_to_a_multi_line_fields_ends_and_to_a_lines() {
    use editor::{command_motion, Motion};
    for (key, on_any, from_the_right) in [
        (Named::ArrowUp, Some(Motion::DocumentStart), None),
        (Named::ArrowDown, Some(Motion::DocumentEnd), None),
        (Named::ArrowLeft, None, Some(Motion::End)),
        (Named::ArrowRight, None, Some(Motion::Home)),
        (Named::Home, None, None),
    ] {
        let key = keyboard::Key::Named(key);
        let motion = |command, right| command_motion(&key, command, right);
        assert_eq!(motion(true, false), on_any, "{key:?}");
        assert_eq!(motion(true, true), on_any.or(from_the_right), "{key:?}");
        assert_eq!(motion(false, true), None, "{key:?}, ⌘ not held");
    }
}

#[test]
fn a_two_finger_swipe_alone_on_the_field_drags_it_and_flings_it() {
    caret::set_scale_factor(1.0);
    let mut window = window();
    let text = format!("{}WWWWWWWWWWWWWWWWWWWW", filler());
    let max = width(&text) + caret::MARGIN - BOX;
    let at = Point::new(150.0, MIDDLE);
    let t0 = Instant::now();
    let mut pad = Trackpad::new();
    // Alone in its arena: it drags from the first move, by the pan across
    // only.
    let (_, statuses) = window.run_sent(field(&text), at, &[pad.began(t0)], t0);
    assert_eq!(statuses, vec![event::Status::Captured]);
    let mut t = t0;
    for _ in 0..4 {
        t += 10 * MS;
        let (_, statuses) = window.run_sent(field(&text), at, &[pad.changed(-10.0, -6.0, t)], t);
        assert_eq!(statuses, vec![event::Status::Captured]);
    }
    assert_eq!(window.scroll(field(&text)), 40.0);
    // The fingers lift at 1000 px/s: it flies on, slowing, past where they
    // left it, and the momentum macOS sends moves nothing.
    let up = t + 2 * MS;
    window.run_sent(field(&text), at, &[pad.ended(up)], up);
    window.run(field(&text), at, &[], up + 16 * MS);
    let (_, statuses) = window.run_sent(
        field(&text),
        at,
        &[pad.momentum(Phase::Began, -400.0, 0.0, up)],
        up + 32 * MS,
    );
    assert_eq!(statuses, vec![event::Status::Captured]);
    let early = window.scroll(field(&text));
    assert!(early > 40.0, "{early}");
    let mut now = up + 48 * MS;
    for _ in 0..40 {
        window.run(field(&text), at, &[], now);
        now += 16 * MS;
    }
    let done = window.scroll(field(&text));
    assert!(done > early && done <= max, "{early} {done} {max}");
    window.run(field(&text), at, &[], now + 16 * MS);
    assert_eq!(window.scroll(field(&text)), done, "stopped");
}

/// A swipe across `text` in [`field`] from `t0`, the pointer at `at`:
/// four moves of 10 px 10 ms apart, lifted 2 ms after (a fling at 1000
/// px/s), then macOS's momentum changing with the fling's frame 16 ms
/// on. When the momentum changed.
fn fling_field(
    window: &mut Window,
    pad: &mut Trackpad,
    text: &str,
    at: Point,
    t0: Instant,
) -> Instant {
    window.run_sent(field(text), at, &[pad.began(t0)], t0);
    let mut t = t0;
    for _ in 0..4 {
        t += 10 * MS;
        window.run_sent(field(text), at, &[pad.changed(-10.0, 0.0, t)], t);
    }
    let up = t + 2 * MS;
    window.run_sent(field(text), at, &[pad.ended(up)], up);
    let changed = up + 16 * MS;
    let momentum = pad.momentum(Phase::Changed, -400.0, 0.0, changed);
    window.run_sent(field(text), at, &[momentum], changed);
    changed
}

#[test]
fn a_finger_on_the_trackpad_during_the_momentum_stops_the_fields_fling_under_it_alone() {
    caret::set_scale_factor(1.0);
    let mut window = window();
    let text = format!("{}{}", filler(), "W".repeat(60));
    let at = Point::new(150.0, MIDDLE);
    let mut pad = Trackpad::new();
    let t0 = Instant::now();
    let changed = fling_field(&mut window, &mut pad, &text, at, t0);
    let flown = window.scroll(field(&text));
    assert!(flown > 40.0, "{flown}");
    // A finger lands 40 ms after the momentum's change, the pointer over
    // the field: an inertia cancel, and the text stays where the last
    // frame left it.
    let touched = changed + 40 * MS;
    let cancel = pad.touch(touched).expect("within 50 ms of the change");
    let (_, statuses) = window.run_sent(field(&text), at, &[cancel], touched);
    assert_eq!(statuses, vec![event::Status::Ignored], "every view's");
    assert_eq!(window.scroll(field(&text)), flown);
    window.run(field(&text), at, &[], touched + 16 * MS);
    assert_eq!(window.scroll(field(&text)), flown, "stopped");

    // Flung again: a finger with the pointer off the field (where AppKit
    // saw it) leaves it flying, and one 50 ms after the momentum's next
    // change is no cancel at all.
    let t1 = touched + 500 * MS;
    let changed = fling_field(&mut window, &mut pad, &text, at, t1);
    let from = window.scroll(field(&text));
    let touched = changed + 10 * MS;
    let cancel = pad
        .touch_at(touched, Point::new(150.0, 150.0))
        .expect("within 50 ms of the change");
    window.run_sent(field(&text), at, &[cancel], touched);
    let on = window.scroll(field(&text));
    assert!(on > from, "flies on: {from} {on}");
    let changed = touched + 6 * MS;
    let momentum = pad.momentum(Phase::Changed, -300.0, 0.0, changed);
    window.run_sent(field(&text), at, &[momentum], changed);
    let there = window.scroll(field(&text));
    let late = changed + 50 * MS;
    assert!(pad.touch(late).is_none(), "the window is shut");
    window.run(field(&text), at, &[], late);
    assert!(window.scroll(field(&text)) > there, "flies on");
}

#[test]
fn in_a_scroll_view_a_swipe_is_the_fields_past_18_px_across_or_the_views_past_18_down() {
    use crate::ui::core::widgets::fading_scrollbar::{scrollable, Fading};

    caret::set_scale_factor(1.0);
    let mut window = window();
    let text = format!("{}WWWW", filler());
    let at = Point::new(150.0, MIDDLE);
    fn page(text: &str) -> Element<'_, Msg> {
        scrollable(column![field(text), Space::new().height(400)])
            .width(Length::Fill)
            .height(200)
            .fading()
            .into()
    }
    let t0 = Instant::now();
    let mut pad = Trackpad::new();
    // Across: neither moves until it is past 18 px; then the rest of it is
    // the field's.
    let mut sent = vec![pad.began(t0)];
    for _ in 0..3 {
        sent.push(pad.changed(-7.0, -1.0, t0));
    }
    let (_, statuses) = window.run_sent(page(&text), at, &sent, t0);
    assert!(statuses.iter().all(|s| *s == event::Status::Captured));
    assert_eq!(window.scroll(page(&text)), 0.0, "the pan before it won");
    window.run_sent(page(&text), at, &[pad.changed(-5.0, -3.0, t0)], t0);
    assert_eq!(window.scroll(page(&text)), 5.0);
    window.run_sent(page(&text), at, &[pad.ended(t0 + 200 * MS)], t0 + 200 * MS);
    // Down: the view's past 18 px; the field moves not, nor takes the rest.
    let t1 = t0 + 300 * MS;
    let sent = [
        pad.began(t1),
        pad.changed(-2.0, -10.0, t1),
        pad.changed(-2.0, -10.0, t1),
    ];
    window.run_sent(page(&text), at, &sent, t1);
    let (_, statuses) = window.run_sent(page(&text), at, &[pad.changed(-30.0, -5.0, t1)], t1);
    assert_eq!(statuses, vec![event::Status::Captured], "the view scrolled");
    assert_eq!(window.scroll(page(&text)), 5.0);
}

#[test]
fn cut_without_a_selection_cuts_nothing() {
    let mut window = window();
    let at = Point::new(TEXT_X + 1.0, MIDDLE);
    let t0 = Instant::now();
    window.run(field("abc"), at, &click(), t0);
    let (messages, _) = window.run(field("abc"), at, &[command(), typed("x")], t0 + 16 * MS);
    assert_eq!(messages, vec![]);
}

// --------------------------------------------------- the toolbar's look

#[test]
fn the_toolbar_fills_its_superellipse_seventy_percent_over_what_lies_behind() {
    let mut window = window();
    let value = "alpha beta";
    let anchor = Point::new(TEXT_X + 3.0, MIDDLE);
    // The menu away from the pointer: nothing hovered.
    window.run(field(value), anchor, &right_click(), Instant::now());
    window.run(field(value), Point::new(390.0, 190.0), &[], Instant::now());
    let menu = toolbar::place(anchor, toolbar::size(2), window.size);
    // Past the labels, on the box's middle and between its items: the
    // 70 % fill over the window's black (and the shadow's black under it).
    let x = (menu.x + toolbar::WIDTH - 20.0) as u32;
    let y = (menu.y + toolbar::PADDING + toolbar::item_height()) as u32;
    assert!(near(
        window.pixel(x, y),
        over(toolbar::BACKGROUND, BACKGROUND)
    ));
    // The corner itself is outside the shape: the window's.
    let corner = window.pixel(menu.x as u32, menu.y as u32);
    assert!(!near(corner, toolbar::BORDER), "{corner:?}");
}

/// The toolbar's outline at `bounds` (`RoundedSuperellipseBorder`), its
/// cubics cut fine into a polygon.
fn outline_polygon(bounds: Rectangle) -> Vec<Point> {
    let (start, cubics) = crate::ui::core::widgets::rsuperellipse::outline(bounds, toolbar::RADIUS);
    let mut points = vec![start];
    let mut from = start;
    for [a, b, to] in cubics {
        for step in 1..=64 {
            let t = step as f32 / 64.0;
            let u = 1.0 - t;
            let at = |p0: f32, p1: f32, p2: f32, p3: f32| {
                u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
            };
            points.push(Point::new(
                at(from.x, a.x, b.x, to.x),
                at(from.y, a.y, b.y, to.y),
            ));
        }
        from = to;
    }
    points
}

/// How far `point` lies inside `polygon`'s edge (negative: outside).
fn depth_in(polygon: &[Point], point: Point) -> f32 {
    let mut inside = false;
    let mut distance = f32::INFINITY;
    for (i, a) in polygon.iter().enumerate() {
        let b = polygon[(i + 1) % polygon.len()];
        if (a.y > point.y) != (b.y > point.y)
            && point.x < a.x + (point.y - a.y) / (b.y - a.y) * (b.x - a.x)
        {
            inside = !inside;
        }
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let length = dx * dx + dy * dy;
        let t = if length > 0.0 {
            (((point.x - a.x) * dx + (point.y - a.y) * dy) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (ex, ey) = (a.x + t * dx - point.x, a.y + t * dy - point.y);
        distance = distance.min((ex * ex + ey * ey).sqrt());
    }
    if inside {
        distance
    } else {
        -distance
    }
}

#[test]
fn the_toolbar_cuts_its_fill_and_border_at_its_outline_with_a_hard_edge() {
    // `Container(clipBehavior: Clip.hardEdge)` clipped the box's fill and
    // border (antialiased, as drawn) to its outline without antialiasing:
    // a pixel whose center lies outside shows none of them, however much
    // of it they cover, and one inside shows them as drawn.
    let mut window = window();
    let value = "alpha beta";
    let anchor = Point::new(TEXT_X + 3.0, MIDDLE);
    window.run(field(value), anchor, &right_click(), Instant::now());
    window.run(field(value), Point::new(390.0, 190.0), &[], Instant::now());
    let size = toolbar::size(2);
    let bounds = Rectangle::new(toolbar::place(anchor, size, window.size), size);
    let outline = outline_polygon(bounds);
    let mut cut = 0;
    // The bottom corners, below the field, over the window's black (and
    // the shadow's, black too).
    let bottom = (bounds.y + bounds.height) as u32;
    for left in [bounds.x as u32 - 2, (bounds.x + bounds.width) as u32 - 8] {
        for y in bottom - 8..bottom + 2 {
            for x in left..left + 10 {
                let depth = depth_in(&outline, Point::new(x as f32 + 0.5, y as f32 + 0.5));
                if depth.abs() < 0.25 {
                    // On the edge, to within how the rasterizer cuts it.
                    continue;
                }
                let drawn = window.pixel(x, y);
                if depth < 0.0 {
                    assert_eq!(drawn, BACKGROUND, "({x}, {y}), {:.2} outside", -depth);
                    // The antialiased fill and border reach this one.
                    cut += usize::from(depth > -0.7);
                } else if depth < 1.0 {
                    assert_ne!(drawn, BACKGROUND, "({x}, {y}), {depth:.2} inside");
                }
            }
        }
    }
    assert!(cut >= 4, "{cut} pixels cut");
}

/// The backdrop's colors either side of its edge (8-bit exact, muted
/// enough that the saturation boost clamps nothing).
const LEFT: Color = Color::from_rgb8(153, 128, 102);
const RIGHT: Color = Color::from_rgb8(77, 102, 128);

/// `LEFT` up to column `edge`, `RIGHT` from it on, filling the window.
fn backdrop<'a, M: 'a>(edge: f32) -> Element<'a, M> {
    iced::widget::row![
        container(Space::new().width(edge).height(Length::Fill)).style(theme::fill(LEFT)),
        container(Space::new().width(Length::Fill).height(Length::Fill)).style(theme::fill(RIGHT)),
    ]
    .into()
}

#[test]
fn the_toolbar_blurs_what_lies_behind_it() {
    let mut window = window();
    window.board = Board(Some("Z".into()));
    let value = "alpha beta gamma";
    let anchor = Point::new(TEXT_X + width("alpha be"), MIDDLE);
    let menu = toolbar::place(anchor, toolbar::size(3), window.size);
    // A sharp edge behind the menu, well right of its labels.
    let edge = (menu.x + 150.0).round();
    let view = || iced::widget::stack![backdrop::<Msg>(edge), field(value)];
    window.run(view(), anchor, &right_click(), Instant::now());
    window.run(view(), Point::new(390.0, 190.0), &[], Instant::now());
    // In the box's bottom padding, where the blur reaches no higher than
    // the backdrop below the field (and the box's shadow is the same all
    // along the row): the edge comes out as a ramp over many pixels.
    let y = menu.y + toolbar::size(3).height - 3.0;
    assert!(
        y - 3.0 * toolbar::BLUR_SIGMA > 46.0,
        "the field is out of reach"
    );
    let at = |dx: f32| window.pixel((edge + dx) as u32, y as u32);
    let ramp: Vec<Color> = [-40.0, -20.0, 0.0, 20.0, 40.0]
        .into_iter()
        .map(at)
        .collect();
    for pair in ramp.windows(2) {
        // Blue rises and red falls across it, step by step.
        assert!(pair[0].b < pair[1].b && pair[0].r > pair[1].r, "{ramp:?}");
    }
    // Either side of the edge itself, the two columns barely differ, where
    // unblurred they would show the two colors under the fill.
    let step = (at(-1.0).r - at(0.0).r).abs();
    let sharp = over(toolbar::BACKGROUND, LEFT).r - over(toolbar::BACKGROUND, RIGHT).r;
    assert!(step < 4.0 / 255.0 && sharp > 20.0 / 255.0, "{step} {sharp}");
}

/// A window filled by [`backdrop`] at `edge`, filtered as the toolbar
/// filters (`BackdropFilter`) inside `clip`.
struct Probe {
    edge: f32,
    clip: Rectangle,
}

impl iced::advanced::Widget<(), iced::Theme, Renderer> for Probe {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut iced::advanced::widget::Tree,
        _renderer: &Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        iced::advanced::layout::Node::new(limits.max())
    }

    fn draw(
        &self,
        _tree: &iced::advanced::widget::Tree,
        renderer: &mut Renderer,
        _theme: &iced::Theme,
        _style: &core_renderer::Style,
        layout: iced::advanced::Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &iced::Rectangle,
    ) {
        use crate::ui::core::widgets::opacity_layer::{BackdropFilter, Effects as _};
        use iced::advanced::Renderer as _;
        let bounds = layout.bounds();
        let (left, right) = (
            Rectangle {
                width: self.edge,
                ..bounds
            },
            Rectangle {
                x: self.edge,
                width: bounds.width - self.edge,
                ..bounds
            },
        );
        for (bounds, color) in [(left, LEFT), (right, RIGHT)] {
            renderer.fill_quad(
                core_renderer::Quad {
                    bounds,
                    ..core_renderer::Quad::default()
                },
                color,
            );
        }
        renderer.draw_backdrop_filter(
            &iced::widget::canvas::Path::rectangle(self.clip.position(), self.clip.size()),
            BackdropFilter {
                blur_sigma: toolbar::BLUR_SIGMA,
                color_matrix: BackdropFilter::saturation_matrix(toolbar::SATURATION),
            },
        );
    }
}

/// What the filter makes of column `x` of [`backdrop`] at `edge` in a
/// window `width` wide, computed afresh: a Gaussian blur of standard
/// deviation 20 cut off at 3 of them (each column beyond the window's
/// edge the nearest one inside), then Cupertino's saturation matrix at 3.
fn filtered(x: i32, edge: i32, width: i32) -> Color {
    let sigma = f64::from(toolbar::BLUR_SIGMA);
    let reach = (3.0 * sigma).ceil() as i32;
    let weight = |k: i32| (-f64::from(k * k) / (2.0 * sigma * sigma)).exp();
    let total: f64 = (-reach..=reach).map(weight).sum();
    let mut sum = [0.0_f64; 3];
    for k in -reach..=reach {
        let column = (x + k).clamp(0, width - 1);
        let c = if column < edge { LEFT } else { RIGHT };
        for (s, v) in sum.iter_mut().zip([c.r, c.g, c.b]) {
            *s += weight(k) / total * f64::from(v);
        }
    }
    let s = f64::from(toolbar::SATURATION);
    let (r, g, b) = (0.213 * (1.0 - s), 0.715 * (1.0 - s), 0.072 * (1.0 - s));
    let row = |m: [f64; 3]| (m[0] * sum[0] + m[1] * sum[1] + m[2] * sum[2]).clamp(0.0, 1.0) as f32;
    Color::from_rgb(row([r + s, g, b]), row([r, g + s, b]), row([r, g, b + s]))
}

#[test]
fn the_backdrop_filter_is_a_gaussian_blur_then_the_saturation_matrix() {
    let size = Size::new(200.0, 100.0);
    let (edge, clip) = (
        60.0,
        Rectangle::new(Point::new(0.0, 30.0), Size::new(150.0, 40.0)),
    );
    let mut frames = crate::ui::core::widgets::animated::testing::Frames::new(size);
    frames.frame(
        Element::<()>::new(Probe { edge, clip }),
        &[],
        Instant::now(),
    );
    // Inside the clip: the filtered backdrop, near the window's edge (where
    // the blur takes the edge column) as well as across the colors' edge.
    for x in [0, 2, 20, 45, 59, 60, 61, 80, 120, 149] {
        let drawn = frames.pixel(Point::new(x as f32, 50.0));
        let expected = filtered(x, edge as i32, size.width as i32);
        assert!(
            near(drawn, expected),
            "column {x}: {drawn:?}, not {expected:?}"
        );
    }
    // A column well away from the edge is its color saturated threefold.
    assert!(!near(frames.pixel(Point::new(2.0, 50.0)), LEFT));
    // Outside it, the backdrop as it was.
    assert_eq!(frames.pixel(Point::new(170.0, 50.0)), RIGHT);
    assert_eq!(frames.pixel(Point::new(20.0, 10.0)), LEFT);
    assert_eq!(frames.pixel(Point::new(100.0, 90.0)), RIGHT);
}

#[test]
fn the_saturation_matrix_is_cupertinos() {
    use crate::ui::core::widgets::opacity_layer::BackdropFilter;
    // `_matrixWithSaturation(3)`.
    let m = BackdropFilter::saturation_matrix(3.0);
    let expected = [
        2.574, -1.43, -0.144, 0.0, 0.0, //
        -0.426, 1.57, -0.144, 0.0, 0.0, //
        -0.426, -1.43, 2.856, 0.0, 0.0, //
        0.0, 0.0, 0.0, 1.0, 0.0,
    ];
    for (a, b) in m.iter().zip(expected) {
        assert!((a - b).abs() < 1e-5, "{m:?}");
    }
}

/// The macOS system UI font Flutter set the labels in, on macOS, where the
/// font system loads `/System/Library/Fonts`: its face is there, under a
/// family name (a hidden one, `.SF NS`) that a query by that name finds.
#[cfg(target_os = "macos")]
#[test]
fn the_system_ui_font_is_reachable_by_its_family_name() {
    use iced::advanced::graphics::text::cosmic_text::fontdb::{Family, Query, Source};
    use iced::advanced::graphics::text::font_system;
    let mut fonts = font_system().write().expect("the font system");
    let db = fonts.raw().db();
    let path = |source: &Source| match source {
        Source::File(path) | Source::SharedFile(path, _) => Some(path.clone()),
        Source::Binary(_) => None,
    };
    let sf = db
        .faces()
        .find(|face| {
            path(&face.source).is_some_and(|p| p.ends_with("System/Library/Fonts/SFNS.ttf"))
        })
        .expect("SFNS.ttf, the system UI font, loaded from /System/Library/Fonts");
    let family = sf.families[0].0.clone();
    let found = db
        .query(&Query {
            families: &[Family::Name(&family)],
            ..Query::default()
        })
        .and_then(|id| db.face(id))
        .expect("a face of the family");
    assert_eq!(path(&found.source), path(&sf.source), "{family}");
}

// Selecting by a drag took the pointer's place in the window for its place in
// the field: in a view scrolled sideways, the selection ended elsewhere.
#[test]
fn a_drag_in_a_scrolled_field_selects_to_the_pointer() {
    use crate::ui::core::widgets::gesture::testing::{hand_in, scrolled};
    let text = "one two three";
    fn drag(view: Element<'_, Msg>, scroll: [f32; 2]) -> iced_test::Simulator<'_, Msg> {
        let (mut ui, origin) = scrolled(Size::new(280.0, 60.0), view, scroll.into());
        let at = |x: f32| origin + iced::Vector::new(TEXT_X + x, MIDDLE);
        let to = |x: f32| Event::Mouse(mouse::Event::CursorMoved { position: at(x) });
        let end = width("one two") + 1.0;
        let (press, release) = (press(mouse::Button::Left), release(mouse::Button::Left));
        let _ = hand_in(&mut ui, [to(0.0), press, to(10.0), to(end), release]);
        ui
    }
    for scroll in [[0.0, 0.0], [150.0, 90.0]] {
        let mut ui = drag(field(text), scroll);
        let _ = ui.typewrite("X");
        let sent: Vec<_> = ui.into_messages().collect();
        assert_eq!(sent, [Msg::Input("X three".into())], "{scroll:?}");
        let mut content = Content::with_text(text);
        let sent: Vec<_> = drag(prose(&content, false), scroll)
            .into_messages()
            .collect();
        for message in sent {
            let Msg::Edit(action) = message else { continue };
            content.perform(action);
        }
        assert_eq!(
            content.selection().as_deref(),
            Some("one two"),
            "{scroll:?}"
        );
    }
}

// ------------------------------------------------- a drag and another button

/// Copies the selection of `view`'s field: ⌘C.
fn copied<'a>(window: &mut Window, view: impl Fn() -> Element<'a, Msg>, at: Point) -> String {
    let held = |held| Event::Keyboard(keyboard::Event::ModifiersChanged(held));
    let copy = [
        held(keyboard::Modifiers::COMMAND),
        iced_test::simulator::press_key(keyboard::Key::Character("c".into()), None),
        held(keyboard::Modifiers::default()),
    ];
    window.board = Board::default();
    window.run(view(), at, &copy, Instant::now());
    window.board.0.clone().unwrap_or_default()
}

// The right button pressed as text was being selected opened the menu, which
// selected the word there; let go of with the primary still down, or down
// before it, it did as much.
#[test]
fn another_button_leaves_a_selection_being_dragged_be() {
    use crate::ui::core::widgets::{held_modifiers, one_button};
    use mouse::Button::{Left, Right};
    let value = "alpha beta gamma";
    let from = Point::new(TEXT_X, MIDDLE);
    let to = |text: &str| Point::new(TEXT_X + width(text), MIDDLE);
    let one_line = || held_modifiers::track(field(value));
    for (first, meanwhile) in [
        (vec![press(Left)], vec![press(Right), release(Right)]),
        (vec![press(Left)], vec![press(Right)]),
        (vec![press(Right), press(Left)], vec![release(Right)]),
    ] {
        one_button::let_go();
        let case = format!("{first:?}, then {meanwhile:?}");
        let now = Instant::now();
        let mut window = self::window();
        window.run(one_line(), from, &first, now);
        window.run(one_line(), to("alpha"), &meanwhile, now);
        window.run(one_line(), to("alpha beta"), &[release(Left)], now);
        window.run(one_line(), to("alpha"), &[release(Right)], now);
        assert_eq!(copied(&mut window, one_line, from), "alpha beta", "{case}");

        one_button::let_go();
        let mut window = self::window();
        let mut content = Content::with_text(value);
        let mut run = |at: Point, events: &[Event]| {
            let view = held_modifiers::track(prose(&content, false));
            let (messages, _) = window.run(view, at, events, tick());
            for message in messages {
                if let Msg::Edit(action) = message {
                    content.perform(action);
                }
            }
            content.selection()
        };
        run(from, &first);
        run(to("alpha"), &meanwhile);
        run(to("alpha beta"), &[release(Left)]);
        let selected = run(to("alpha"), &[release(Right)]);
        assert_eq!(selected.as_deref(), Some("alpha beta"), "{case}");
    }
}

#[test]
fn a_held_item_is_picked_by_its_own_button() {
    use crate::ui::core::widgets::{held_modifiers, one_button};
    use mouse::Button::{Left, Right};
    one_button::let_go();
    let value = "alpha beta gamma";
    let view = || held_modifiers::track(field(value));
    let mut window = window();
    let anchor = Point::new(TEXT_X + width("alpha be"), MIDDLE);
    window.run(view(), anchor, &right_click(), Instant::now());
    let copy = item_point(anchor, 2, 1, window.size);
    let click = [press(Left), press(Right), release(Right), release(Left)];
    window.run(view(), copy, &click, Instant::now());
    assert_eq!(window.board.0.as_deref(), Some("beta"));
}
