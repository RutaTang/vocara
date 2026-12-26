//! The app's button: iced's, which the keyboard can press too.
//!
//! iced's button takes the pointer alone. This one is it, wrapped in a stop
//! of the keyboard's (`focus_ring`): Tab reaches it, Space and Return press
//! what has the ring. Every button in the app is made from it, so none can be
//! left out ([`tests`] looks through the sources for iced's own), and it is
//! built the same way, so `use …::widgets::button` stands for
//! `use iced::widget::button`.

use std::rc::Rc;

use iced::{Element, Length, Padding, Renderer, Theme};

pub use iced::widget::button::{Status, Style};

use iced::advanced::widget::Id;
use iced::keyboard::key::Named;

use super::focus_ring::stop;

/// How a button looks (see [`Button::style`]).
type StyleFn<'a> = Rc<dyn Fn(&Theme, Status) -> Style + 'a>;

/// What a press of it sends.
type OnPress<'a, M> = Rc<dyn Fn() -> M + 'a>;

/// See [`button`].
pub struct Button<'a, M> {
    button: iced::widget::Button<'a, M, Theme, Renderer>,
    on_press: Option<OnPress<'a, M>>,
    style: Option<StyleFn<'a>>,
    radius: Option<f32>,
    card: Option<Id>,
    keys: Vec<(Vec<Named>, M)>,
    current: bool,
}

/// A button that shows `content` and is disabled until it is told what a
/// press sends, as iced's is.
pub fn button<'a, M>(content: impl Into<Element<'a, M>>) -> Button<'a, M> {
    Button {
        button: iced::widget::button(content),
        on_press: None,
        style: None,
        radius: None,
        card: None,
        keys: Vec::new(),
        current: false,
    }
}

impl<'a, M: Clone + 'a> Button<'a, M> {
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.button = self.button.width(width);
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.button = self.button.height(height);
        self
    }

    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.button = self.button.padding(padding);
        self
    }

    /// Whether its content is cut off at its edges.
    pub fn clip(mut self, clip: bool) -> Self {
        self.button = self.button.clip(clip);
        self
    }

    pub fn on_press(self, message: M) -> Self {
        self.on_press_maybe(Some(message))
    }

    /// What a press sends; `None`, and it is disabled.
    pub fn on_press_maybe(mut self, message: Option<M>) -> Self {
        self.on_press = message.map(|message| Rc::new(move || message.clone()) as OnPress<'a, M>);
        self
    }

    /// A press sends what `message` makes then.
    pub fn on_press_with(mut self, message: impl Fn() -> M + 'a) -> Self {
        self.on_press = Some(Rc::new(message));
        self
    }

    pub fn style(mut self, style: impl Fn(&Theme, Status) -> Style + 'a) -> Self {
        self.style = Some(Rc::new(style));
        self
    }

    /// The corner radius of what it shows, which the ring goes round: its
    /// style's own, unless it is said here (a button whose content draws its
    /// face).
    pub fn ring_radius(mut self, radius: f32) -> Self {
        self.radius = Some(radius);
        self
    }

    /// It is the one chosen of several (a segmented control's), if `current`:
    /// a press does nothing, and it looks disabled to the pointer, but the
    /// keyboard stops on it as on the others. The ring stays where a key chose
    /// it, and a second press of that key is not the page's.
    pub fn current(mut self, current: bool) -> Self {
        self.current = current;
        self
    }

    /// It is one of a grid of cards, `id`, which the arrow keys move between
    /// (`focus_traversal::card_grid`).
    pub fn card(mut self, id: impl Into<Id>) -> Self {
        self.card = Some(id.into());
        self
    }

    /// Any of `keys`, pressed while it has the ring, sends `message`.
    pub fn key(mut self, keys: impl Into<Vec<Named>>, message: M) -> Self {
        self.keys.push((keys.into(), message));
        self
    }
}

impl<'a, M: Clone + 'a> From<Button<'a, M>> for Element<'a, M> {
    fn from(it: Button<'a, M>) -> Self {
        let Button {
            mut button,
            on_press,
            style,
            radius,
            card,
            keys,
            current,
        } = it;
        let radius = radius.or_else(|| {
            let style = style.as_ref()?;
            let radius = style(&Theme::Dark, Status::Active).border.radius.top_left;
            (radius > 0.0).then_some(radius)
        });
        if let Some(style) = style {
            button = button.style(move |theme, status| style(theme, status));
        }
        if let Some(on_press) = &on_press {
            let on_press = on_press.clone();
            button = button.on_press_with(move || on_press());
        }
        let mut stop = stop(button);
        if let Some(on_press) = on_press {
            stop = stop.press_with(move |shell| shell.publish(on_press()));
        } else if current {
            stop = stop.press_with(|_| {});
        }
        if let Some(radius) = radius {
            stop = stop.radius(radius);
        }
        if let Some(card) = card {
            stop = stop.card(card);
        }
        for (keys, message) in keys {
            stop = stop.key(keys, message);
        }
        stop.into()
    }
}
