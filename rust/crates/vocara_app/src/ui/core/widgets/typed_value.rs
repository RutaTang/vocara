//! A value one can type: the number a slider or a fader reads turns into a
//! small field on a double click, or on Return while the control has the
//! keyboard's ring (`focus_ring`).
//!
//! The field comes up over the number with what it read selected, so that
//! typing replaces it. Return sets what was typed, as does leaving the field
//! with a click elsewhere or Tab (an `NSTextField` ends its editing so);
//! Escape leaves the value alone, and so does the reading as it was: a level
//! at −8.73 dB that reads −8.7 stays there. The ring is back on the control if
//! that is where the field came from.
//!
//! A text that is no number has a red outline, and Return leaves it there,
//! selected, to be typed over: gone with its field and the value as it was,
//! nothing said that it had not been understood. One that may become a number
//! (nothing yet, or its sign) has it from that Return to the next key. Left
//! with a click or Tab, it goes with the field.
//!
//! A control with no number beside it (the pan knob, a take's fader in its
//! header) has the field over itself, on Return alone ([`typed_over`]).
//!
//! A click on the number stays what it was (a mixer's strip selects its
//! take); only the second press of a double click is the field's. A double
//! click on the slider or the fader itself still puts it back at its reset.

use std::cell::Cell;
use std::rc::Rc;

use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse::click::Kind;
use iced::advanced::widget::operation::TextInput as _;
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{renderer, Clipboard, Renderer as _, Shell, Widget};
use iced::border::Radius;
use iced::keyboard::{self, key::Named};
use iced::{
    mouse, Background, Border, Element, Event, Length, Padding, Pixels, Point, Rectangle, Renderer,
    Size, Theme,
};

use super::focus_ring::{self, Held};
use super::focus_traversal::Traversable;
use super::gesture::Click;
use super::material_tooltip::material_tooltip;
use super::text_field::{input, text_input};
use crate::ui::core::theme::{self, radius, type_scale, Studio};

#[cfg(test)]
mod tests;

/// Which control's Return asks for the field (`focus_ring::Stop::types`): the
/// one beside the number, another widget. The two share it for one view, each
/// with its own, and the ring keeps what was asked from one to the next.
#[derive(Debug, Clone, Default)]
pub struct Ask(Rc<Cell<Option<u64>>>);

impl Ask {
    /// It is the stop of this number's.
    pub(super) fn is_of(&self, stop: u64) {
        self.0.set(Some(stop));
    }

    fn take(&self) -> bool {
        self.0.get().is_some_and(focus_ring::takes_asked)
    }
}

/// The number's tooltip.
pub const TYPE_TIP: &str = "Double-click to type a value";

/// The field's height, and the least it is wide: as an effect's value's
/// column.
const HEIGHT: f32 = 20.0;
const LEAST_WIDTH: f32 = 54.0;

/// Over a knob, which has others close by on either side: as "L100" needs.
const LEAST_OVER_CONTROL: f32 = 44.0;

/// `face`, which shows `reading`, as a number that can be typed over (see the
/// module docs). `read` makes of a typed text the value to set, inside its
/// ends, if it is one; `set` says what setting it sends, its save with it.
pub fn typed_value<'a, M: 'a>(
    face: impl Into<Element<'a, M>>,
    reading: String,
    read: impl Fn(&str) -> Option<f64> + 'a,
    set: impl Fn(f64) -> Vec<M> + 'a,
    ask: Ask,
) -> Element<'a, M> {
    Element::new(TypedValue {
        face: material_tooltip(face, TYPE_TIP, 6.0).into(),
        over: Over::Number,
        field: None,
        reading,
        read: Box::new(read),
        set: Box::new(set),
        ask,
    })
}

/// `control`, whose value reads `reading` where it is read (its tooltip), as
/// one whose Return asks for a field over it, to type that in. A double click
/// on it is its own.
pub fn typed_over<'a, M: 'a>(
    control: impl Into<Element<'a, M>>,
    reading: String,
    read: impl Fn(&str) -> Option<f64> + 'a,
    set: impl Fn(f64) -> Vec<M> + 'a,
    ask: Ask,
) -> Element<'a, M> {
    Element::new(TypedValue {
        face: control.into(),
        over: Over::Control,
        field: None,
        reading,
        read: Box::new(read),
        set: Box::new(set),
        ask,
    })
}

/// What the field comes up over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Over {
    /// A number, which a double click opens too: from its right edge.
    Number,
    /// A control: about its middle.
    Control,
}

/// The value a typed text is, if it is one.
type Read<'a> = Box<dyn Fn(&str) -> Option<f64> + 'a>;

struct TypedValue<'a, M> {
    face: Element<'a, M>,
    over: Over,
    /// The field over it, while it is up: made of [`State`]'s text as it is
    /// laid out, which is after each view and each edit.
    field: Option<Element<'a, Edit>>,
    reading: String,
    read: Read<'a>,
    set: Box<dyn Fn(f64) -> Vec<M> + 'a>,
    ask: Ask,
}

/// What the field says of itself.
#[derive(Debug, Clone)]
enum Edit {
    Input(String),
    Set,
}

#[derive(Debug, Default)]
struct State {
    /// What is in the field, while it is up.
    text: Option<String>,
    /// Return has not set that: it is no number.
    refused: bool,
    /// The control that had the ring as it came up.
    held: Option<Held>,
    last: Option<Click>,
}

/// The field with `text` in it, which is `read` or is not (yet) a number.
fn field<'a>(text: &str, read: bool) -> Element<'a, Edit> {
    text_input("", text)
        .on_input(Edit::Input)
        .on_submit(Edit::Set)
        .size(type_scale::LABEL)
        .line_height(Pixels(type_scale::LINE))
        .padding(Padding::from([(HEIGHT - type_scale::LINE) / 2.0, 4.0]))
        .caret_color(Studio::ACCENT)
        .style(move |theme, status| input::Style {
            background: Background::Color(Studio::WELL),
            border: Border {
                color: match read {
                    true => theme::FIELD_FOCUS,
                    false => Studio::RECORD,
                },
                width: 1.0,
                radius: Radius::from(radius::SMALL),
            },
            ..theme::studio_input(theme, status)
        })
        .into()
}

impl<M> TypedValue<'_, M> {
    /// Whether `text` sets something, or leaves the value as it is.
    fn reads(&self, text: &str) -> bool {
        text == self.reading || (self.read)(text).is_some()
    }

    fn open(&self, tree: &mut Tree, shell: &mut Shell<'_, M>) {
        let state = tree.state.downcast_mut::<State>();
        if state.text.is_none() {
            state.text = Some(self.reading.clone());
            state.refused = false;
            state.held = focus_ring::held();
            state.last = None;
            // The field is made as it is laid out.
            shell.invalidate_layout();
            shell.request_redraw();
        }
    }

    /// Takes the field away, setting what is in it if `set`.
    fn close(&mut self, tree: &mut Tree, set: bool, shell: &mut Shell<'_, M>) {
        self.field = None;
        // (With it goes the keyboard's focus.)
        tree.children.truncate(1);
        let state = tree.state.downcast_mut::<State>();
        let text = state
            .text
            .take()
            .filter(|text| set && *text != self.reading);
        if let Some(value) = text.and_then(|text| (self.read)(&text)) {
            for message in (self.set)(value) {
                shell.publish(message);
            }
        }
        if let Some(held) = state.held.take() {
            held.again();
        }
        shell.invalidate_layout();
        shell.request_redraw();
    }
}

/// Whether the field of `tree` has the keyboard.
fn typing(tree: &Tree) -> bool {
    let state = tree.children.get(1).map(|field| &field.state);
    state.is_some_and(|state| state.downcast_ref::<input::State>().is_focused())
}

impl<M> Widget<M, Theme, Renderer> for TypedValue<'_, M> {
    fn size(&self) -> Size<Length> {
        self.face.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.face.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.face)]
    }

    fn diff(&self, tree: &mut Tree) {
        // The field, after it, is this widget's own.
        tree.children[0].diff(&self.face);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let face = self
            .face
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        let size = face.size();
        let mut nodes = vec![face];
        self.field = None;
        let state = tree.state.downcast_ref::<State>();
        if let Some(text) = &state.text {
            let read = self.reads(text) || begins_a_number(text) && !state.refused;
            let mut field = field(text, read);
            let new = tree.children.len() == 1;
            if new {
                tree.children.push(Tree::new(&field));
            } else {
                tree.children[1].diff(&field);
            }
            let (width, across) = match self.over {
                Over::Number => {
                    let width = size.width.max(LEAST_WIDTH);
                    (width, size.width - width)
                }
                Over::Control => {
                    let width = size.width.max(LEAST_OVER_CONTROL);
                    (width, (size.width - width) / 2.0)
                }
            };
            let room = layout::Limits::new(Size::ZERO, Size::new(width, HEIGHT));
            let node = field
                .as_widget_mut()
                .layout(&mut tree.children[1], renderer, &room);
            let height = node.size().height;
            nodes.push(node.move_to(Point::new(across, (size.height - height) / 2.0)));
            if new {
                let state = tree.children[1].state.downcast_mut::<input::State>();
                state.focus_by_traversal();
            }
            self.field = Some(field);
        }
        layout::Node::with_children(size, nodes)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        match &self.field {
            // Over what is beside it too, whichever is drawn first.
            Some(field) => renderer.with_layer(*viewport, |renderer| {
                field.as_widget().draw(
                    &tree.children[1],
                    renderer,
                    theme,
                    style,
                    layout.child(1),
                    cursor,
                    viewport,
                );
            }),
            None => self.face.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout.child(0),
                cursor,
                viewport,
            ),
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        match &mut self.field {
            Some(field) => field.as_widget_mut().operate(
                &mut tree.children[1],
                layout.child(1),
                renderer,
                operation,
            ),
            None => self.face.as_widget_mut().operate(
                &mut tree.children[0],
                layout.child(0),
                renderer,
                operation,
            ),
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        if self.ask.take() {
            self.open(tree, shell);
            return;
        }
        let Some(field) = &mut self.field else {
            self.face.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout.child(0),
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            // By this key: the next may come before a frame, and is the
            // field's.
            if self.ask.take() {
                self.open(tree, shell);
                return;
            }
            let press = matches!(
                event,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            );
            if press && self.over == Over::Number {
                let state = tree.state.downcast_mut::<State>();
                let over = cursor.position_over(layout.bounds());
                state.last = over
                    .filter(|_| !shell.is_event_captured())
                    .map(|at| Click::new(at, state.last));
                if state.last.is_some_and(|click| click.kind() == Kind::Double) {
                    self.open(tree, shell);
                    shell.capture_event();
                }
            }
            return;
        };
        let kept = match event {
            // The Return that opened it, held down, would set it again.
            Event::Keyboard(keyboard::Event::KeyPressed { key, repeat, .. }) => {
                *repeat && *key == keyboard::Key::Named(Named::Enter)
            }
            // It has no menu of its own, and a strip's would come up over it.
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                cursor.is_over(layout.child(1).bounds())
            }
            _ => false,
        };
        if kept {
            shell.capture_event();
            return;
        }
        let mut edits = Vec::new();
        let mut its = Shell::new(&mut edits);
        field.as_widget_mut().update(
            &mut tree.children[1],
            event,
            layout.child(1),
            cursor,
            renderer,
            clipboard,
            &mut its,
            viewport,
        );
        shell.request_redraw_at(its.redraw_request());
        shell.request_input_method(its.input_method());
        if its.is_layout_invalid() {
            shell.invalidate_layout();
        }
        if its.is_event_captured() {
            shell.capture_event();
        }
        let mut set = false;
        for edit in edits {
            match edit {
                Edit::Input(text) => {
                    let state = tree.state.downcast_mut::<State>();
                    state.text = Some(text);
                    state.refused = false;
                    shell.invalidate_layout();
                    // The page has no message of it, for which it would be
                    // drawn anew.
                    shell.request_redraw();
                }
                Edit::Set => set = true,
            }
        }
        let escape = matches!(
            event,
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(Named::Escape),
                ..
            })
        );
        let text = tree.state.downcast_ref::<State>().text.as_deref();
        if set && !text.is_some_and(|text| self.reads(text)) {
            let state = tree.children[1].state.downcast_mut::<input::State>();
            state.select_all();
            tree.state.downcast_mut::<State>().refused = true;
            shell.invalidate_layout();
            shell.request_redraw();
        } else if set || !typing(tree) {
            self.close(tree, !escape, shell);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        match &self.field {
            Some(field) => field.as_widget().mouse_interaction(
                &tree.children[1],
                layout.child(1),
                cursor,
                viewport,
                renderer,
            ),
            None => mouse::Interaction::default(),
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, M, Theme, Renderer>> {
        if self.field.is_some() {
            return None;
        }
        self.face.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.child(0),
            renderer,
            viewport,
            translation,
        )
    }
}

// --------------------------------------------------------- what can be typed

/// The number `text` says, in the unit it is followed by: `units` has each
/// one's name and what it is a multiple of, "" being none. Read as people
/// write them: with a hyphen or a true minus, a point or a comma ("0,5"; the
/// comma of "1,200" is the thousands'), with spaces or without.
pub fn number(text: &str, units: &[(&str, f64)]) -> Option<f64> {
    let text = plain(text);
    let text = match in_thousands(&text) {
        true => text.replace(',', ""),
        false => text.replace(',', "."),
    };
    let end = text
        .find(|c: char| !(c.is_ascii_digit() || "+-.".contains(c)))
        .unwrap_or(text.len());
    let (figures, unit) = text.split_at(end);
    let (_, times) = units.iter().find(|(name, _)| *name == unit)?;
    let number: f64 = figures.parse().ok()?;
    Some(number * times)
}

/// A level in dB: a [`number`], or "−∞" as it reads when off.
pub fn decibels(text: &str) -> Option<f64> {
    match plain(text).trim_end_matches("db") {
        "-∞" | "∞" | "-inf" | "off" => Some(f64::NEG_INFINITY),
        _ => number(text, &[("", 1.0), ("db", 1.0)]),
    }
}

/// A pan from −1 (left) to 1, as it reads or as a number to 100: "L20", "20 R",
/// "-20", "C". What is beyond an end is that end.
pub fn pan(text: &str) -> Option<f64> {
    let text = plain(text);
    if ["c", "center"].contains(&text.as_str()) {
        return Some(0.0);
    }
    let side = |name: char| text.strip_prefix(name).or(text.strip_suffix(name));
    let (times, figures) = match (side('l'), side('r')) {
        (Some(figures), _) => (-1.0, figures),
        (_, Some(figures)) => (1.0, figures),
        _ => (1.0, text.as_str()),
    };
    let to = times * number(figures, &[("", 0.01), ("%", 0.01)])?;
    Some(to.clamp(-1.0, 1.0))
}

/// Whether `text` is what comes before a number's first figure (a pan's side
/// with them).
fn begins_a_number(text: &str) -> bool {
    plain(text).chars().all(|c| "+-.,lr".contains(c))
}

/// Whether the commas of `text` part its thousands: one to three figures, not
/// a lone 0, before the first and three after each.
fn in_thousands(text: &str) -> bool {
    let figures = text.trim_start_matches(['+', '-']);
    let end = figures.find(|c: char| !(c.is_ascii_digit() || c == ','));
    let mut groups = figures[..end.unwrap_or(figures.len())].split(',');
    let first = groups.next().unwrap_or_default();
    let mut rest = groups.peekable();
    first != "0"
        && (1..=3).contains(&first.len())
        && rest.peek().is_some()
        && rest.all(|group| group.len() == 3)
}

/// `text` with one kind of minus, in lower case and without its spaces.
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            '\u{2212}' | '\u{2013}' | '\u{2014}' => '-',
            c => c,
        })
        .collect()
}
