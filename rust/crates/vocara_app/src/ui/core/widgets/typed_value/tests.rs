use std::cell::RefCell;
use std::time::Duration;

use iced::widget::{column, container, mouse_area, Space};

use super::*;
use crate::ui::core::widgets::focus_ring::testing::{key, repeat, typed};
use crate::ui::core::widgets::focus_ring::{stop, Steps};
use crate::ui::core::widgets::focus_traversal::page_scope;
use crate::ui::core::widgets::focus_traversal::testing::Window;
use crate::ui::core::widgets::studio_text::studio_text;

#[derive(Debug, Clone, PartialEq)]
enum Msg {
    Level(f64),
    Save,
    Strip,
}

/// A strip with a level, −6 at first, which its keys and what is typed over
/// its number set. Its fader is over the number, or under it.
#[derive(Clone)]
struct Strip(Rc<RefCell<f64>>, bool);

/// Where its number is, and where nothing is.
const NUMBER: Point = Point::new(45.0, 30.0);
const NOWHERE: Point = Point::new(300.0, 200.0);

impl Strip {
    fn view(&self) -> Element<'static, Msg> {
        let level = *self.0.borrow();
        let ask = Ask::default();
        let steps = Steps::even(level, (-60.0, 0.0), (1.0, 3.0), Msg::Level).on_end(Msg::Save);
        let fader = stop(Space::new().width(50).height(20))
            .steps(steps)
            .types(ask.clone());
        let label = format!("{level} dB");
        let number = typed_value(
            container(studio_text(label.clone()))
                .center_x(60)
                .height(20),
            label,
            |text| decibels(text).map(|db| db.clamp(-60.0, 0.0)),
            |db| vec![Msg::Level(db), Msg::Save],
            ask,
        );
        let parts = if self.1 {
            column![fader, number]
        } else {
            column![number, fader]
        };
        let strip = mouse_area(parts).on_release(Msg::Strip);
        page_scope(container(strip).width(Length::Fill).height(Length::Fill))
    }
}

fn mouse(event: mouse::Event) -> Event {
    Event::Mouse(event)
}

/// A strip's window; what it publishes sets its level.
struct App<F> {
    window: Window<F>,
    strip: Strip,
}

fn app() -> App<impl Fn() -> Element<'static, Msg>> {
    app_of(true)
}

fn app_of(fader_first: bool) -> App<impl Fn() -> Element<'static, Msg>> {
    let strip = Strip(Rc::new(RefCell::new(-6.0)), fader_first);
    let shown = strip.clone();
    let window = Window::new(Size::new(400.0, 300.0), move || shown.view());
    App { window, strip }
}

impl<F: Fn() -> Element<'static, Msg>> App<F> {
    fn does(&mut self, event: Event) -> Vec<Msg> {
        let messages = self.window.does(event);
        for message in &messages {
            if let Msg::Level(level) = message {
                self.strip.0.replace(*level);
            }
        }
        // A frame, as the app draws one after each message.
        let after = self.window.wait(Duration::ZERO);
        [messages, after].concat()
    }

    /// The keys of `text`.
    fn keys(&mut self, text: &str) -> Vec<Msg> {
        typed(text)
            .into_iter()
            .flat_map(|key| self.does(key))
            .collect()
    }

    fn click(&mut self, at: Point) -> Vec<Msg> {
        self.window.frames.point_at(at);
        let press = self.does(mouse(mouse::Event::ButtonPressed(mouse::Button::Left)));
        let release = self.does(mouse(mouse::Event::ButtonReleased(mouse::Button::Left)));
        [press, release].concat()
    }

    /// Opens the number's field and types `text` in it.
    fn types(&mut self, text: &str) {
        self.click(NUMBER);
        self.click(NUMBER);
        assert_eq!(self.keys(text), []);
        // The next double click is another.
        assert_eq!(self.window.wait(Duration::from_secs(5)), []);
    }
}

#[test]
fn a_double_click_on_the_number_types_over_it_and_return_sets_it_once() {
    let mut app = app();
    assert_eq!(app.click(NUMBER), [Msg::Strip], "one click is the strip's");
    assert_eq!(app.keys("9"), [], "and no field comes of it");
    app.window.wait::<Msg>(Duration::from_secs(5));
    app.types("-12");
    assert_eq!(app.does(key(Named::Enter)), [Msg::Level(-12.0), Msg::Save]);
    // The field is gone: Return is the page's again.
    assert_eq!(app.does(key(Named::Enter)), []);
    // Past its end, it is set there.
    app.types("+9 dB");
    assert_eq!(app.does(key(Named::Enter)), [Msg::Level(0.0), Msg::Save]);
}

/// The first key takes the place of the marked value, which has no blinking
/// caret to draw a frame for: the old value stayed there, whatever was typed,
/// until an arrow key was pressed.
#[test]
fn each_key_typed_is_drawn_at_once() {
    let mut app = app();
    app.click(NUMBER);
    app.click(NUMBER);
    let mut keys = typed("-12");
    keys.push(key(Named::Backspace));
    for key in keys {
        app.window.wait::<Msg>(Duration::from_secs(1));
        assert!(!app.window.redraws(&[]), "nothing moves");
        assert!(app.window.redraws(std::slice::from_ref(&key)), "{key:?}");
    }
}

#[test]
fn escape_and_the_reading_as_it_was_leave_the_value() {
    let mut app = app();
    app.types("-12");
    assert_eq!(app.does(key(Named::Escape)), []);
    assert_eq!(app.does(key(Named::Enter)), [], "it is gone");
    // Nor is the number set to what it read, which may be rounded.
    app.types("-6 dB");
    assert_eq!(app.does(key(Named::Enter)), []);
    assert_eq!(app.does(key(Named::Enter)), [], "it is gone");
    assert_eq!(*app.strip.0.borrow(), -6.0);
}

impl<F: Fn() -> Element<'static, Msg>> App<F> {
    /// Whether the field is outlined in red.
    fn red(&mut self) -> bool {
        red(&mut self.window)
    }
}

/// Whether something in `window` is red.
fn red<F: Fn() -> Element<'static, Msg>>(window: &mut Window<F>) -> bool {
    window.wait::<Msg>(Duration::ZERO);
    let red = |rgba: &[u8; 4]| rgba[0] > 200 && rgba[1] < 110 && rgba[2] < 100;
    window.frames.pixels().as_chunks::<4>().0.iter().any(red)
}

/// The field went with Return whatever was in it, and the value stayed as it
/// was without a word.
#[test]
fn what_is_no_number_is_marked_and_stays_to_be_typed_over() {
    let mut app = app();
    // What a number begins with is none yet, and no mistake.
    for text in ["-", "+", "-.", "-12", "-12 dB", "\u{2212}\u{221E}"] {
        app.types(text);
        assert!(!app.red(), "{text}");
        app.does(key(Named::Escape));
    }
    app.types("loud");
    assert!(app.red());
    assert_eq!(app.does(key(Named::Enter)), []);
    assert!(app.red(), "it is there still");
    // Selected: a figure takes its place.
    app.keys("-9");
    assert!(!app.red());
    assert_eq!(app.does(key(Named::Enter)), [Msg::Level(-9.0), Msg::Save]);
    // Nor is what one begins with, or nothing at all, as Return is to set it:
    // the field stayed, and did not say why. The next key may make it one.
    app.types("-");
    assert_eq!(app.does(key(Named::Enter)), []);
    assert!(app.red(), "a sign alone");
    app.keys("-");
    assert!(!app.red());
    app.does(key(Named::Backspace));
    assert!(!app.red(), "emptied");
    assert_eq!(app.does(key(Named::Enter)), []);
    assert!(app.red(), "nothing at all");
    // A click elsewhere takes it away.
    assert_eq!(app.keys("loud"), []);
    assert_eq!(app.click(NOWHERE), []);
    assert_eq!(app.does(key(Named::Enter)), [], "it is gone");
    assert_eq!(*app.strip.0.borrow(), -9.0);
}

#[test]
fn leaving_the_field_sets_what_is_in_it() {
    let mut app = app();
    app.types("-12");
    assert_eq!(app.click(NOWHERE), [Msg::Level(-12.0), Msg::Save]);
    app.types("-3");
    assert_eq!(app.does(key(Named::Tab)), [Msg::Level(-3.0), Msg::Save]);
}

#[test]
fn return_types_a_value_that_has_the_ring_and_gives_the_ring_back() {
    let mut app = app();
    let ring = app.window.to(key(Named::Tab));
    assert!(ring.is_some_and(|ring| ring.contains(Point::new(25.0, 10.0))));
    assert_eq!(app.does(key(Named::Enter)), []);
    assert_eq!(app.window.ring(), None, "it types");
    // Held down, the key neither sets it nor asks again.
    assert_eq!(app.does(repeat(Named::Enter)), []);
    assert_eq!(app.keys("-20"), []);
    assert_eq!(app.does(key(Named::Enter)), [Msg::Level(-20.0), Msg::Save]);
    assert_eq!(app.window.ring(), ring);
    assert_eq!(app.does(key(Named::ArrowUp)), [Msg::Level(-19.0)]);
    // Escape first leaves the field, then takes the ring away.
    assert_eq!(app.does(key(Named::Enter)), [Msg::Save]);
    app.keys("-30");
    assert_eq!(app.does(key(Named::Escape)), []);
    assert_eq!(app.window.ring(), ring);
    app.does(key(Named::Escape));
    assert_eq!(app.window.ring(), None);
    // The pointer's double click brings no ring up.
    app.types("-9");
    app.does(key(Named::Enter));
    assert_eq!(app.window.ring(), None);
}

/// Return ends the run of the arrow keys, which saves it: by the time a number
/// that comes before its fader (a send's level) hears of it, the view is another.
#[test]
fn return_soon_after_an_arrow_key_types_over_the_number_whichever_comes_first() {
    for fader_first in [true, false] {
        let mut app = app_of(fader_first);
        app.does(key(Named::Tab));
        assert_eq!(app.does(key(Named::ArrowUp)), [Msg::Level(-5.0)]);
        assert_eq!(app.does(key(Named::Enter)), [Msg::Save]);
        app.keys("-30");
        assert_eq!(
            app.does(key(Named::Enter)),
            [Msg::Level(-30.0), Msg::Save],
            "{fader_first}"
        );
    }
}

/// A side is what a pan begins with, and no pan by itself: Return set nothing,
/// and nothing said so.
#[test]
fn a_side_alone_is_no_pan_and_is_marked() {
    use crate::ui::core::widgets::studio_controls::studio_pan_knob;
    for side in ["L", "r"] {
        let mut window = Window::new(Size::new(400.0, 300.0), || {
            let knob = studio_pan_knob(0.3, Msg::Level, Msg::Save);
            page_scope(container(knob).padding(60))
        });
        window.does::<Msg>(key(Named::Tab));
        window.does::<Msg>(key(Named::Enter));
        for key in typed(side) {
            assert_eq!(window.does(key), []);
        }
        assert!(!red(&mut window), "{side}: it may go on");
        assert_eq!(window.does(key(Named::Enter)), []);
        assert!(red(&mut window), "{side}");
        // The next key types over it.
        for key in typed("20") {
            window.does::<Msg>(key);
        }
        assert!(!red(&mut window));
        assert_eq!(window.does(key(Named::Enter)), [Msg::Level(0.2), Msg::Save]);
    }
}

#[test]
fn a_pan_is_read_as_it_reads_and_as_a_number() {
    for (text, to) in [
        ("L20", -0.2),
        ("20 r", 0.2),
        ("-20", -0.2),
        ("\u{2212}20%", -0.2),
        ("C", 0.0),
        ("0", 0.0),
        ("R250", 1.0),
        ("l250", -1.0),
    ] {
        assert_eq!(pan(text), Some(to), "{text}");
    }
    for text in ["", "L", "left", "20 dB", "LR20"] {
        assert_eq!(pan(text), None, "{text}");
    }
}

#[test]
fn a_number_is_read_as_people_write_it() {
    for (text, value) in [
        ("-6", -6.0),
        ("\u{2212}6 dB", -6.0),
        (" \u{2013}6.5dB ", -6.5),
        ("0,5", 0.5),
        ("+3 db", 3.0),
        (".5", 0.5),
        ("-\u{221E}", f64::NEG_INFINITY),
        ("\u{2212}\u{221E} dB", f64::NEG_INFINITY),
    ] {
        assert_eq!(decibels(text), Some(value), "{text}");
    }
    for text in ["", "dB", "-", "6 Hz", "1-2", "1.2.3", "1,2,3", "six"] {
        assert_eq!(decibels(text), None, "{text}");
    }
    let hertz = |text| number(text, &[("", 1.0), ("hz", 1.0), ("khz", 1e3)]);
    assert_eq!(hertz("1.2 kHz"), Some(1200.0));
    assert_eq!(hertz("1,2 kHz"), Some(1200.0));
    assert_eq!(hertz("1,200"), Some(1200.0));
    assert_eq!(hertz("12,500.5 Hz"), Some(12500.5));
    assert_eq!(hertz("0,125"), Some(0.125));
}
