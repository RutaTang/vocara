//! The single-line field: iced_widget 0.14.2's `text_input` (MIT), forked
//! for Flutter's macOS caret and right-click menu (see [the module
//! docs](super)). Its keyboard, mouse, clipboard and input-method handling,
//! its layout and its scrolling are iced's, cut down to what the app uses
//! (no icon, no secure mode, no paste hook, left-aligned).
//!
//! Besides the caret and the menu, it differs from iced's field where
//! Flutter's did: a press of any button outside it, not the primary one
//! alone, takes its focus away (`TextFieldTapRegion` unfocused the field on
//! every pointer down outside it), and the window losing focus closes its
//! menu as it hides its caret.
//!
//! Its text scrolls as Flutter's did, not as iced's (which kept the caret
//! 5 px in from the right edge as it moved), but goes back to its start
//! when the field loses the focus, as iced's and AppKit's did: see
//! [`scroll`].

mod cursor;
mod editor;
pub mod scroll;

use std::rc::Rc;

use iced::advanced::clipboard::{self, Clipboard};
use iced::advanced::graphics::text::cosmic_text::{self, Affinity, Drawn, LayoutRun};
use iced::advanced::graphics::text::letters;
use iced::advanced::input_method::{self, InputMethod};
use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse::{self, click};
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::text::paragraph::{self, Paragraph as _};
use iced::advanced::text::{self, Renderer as _, Text};
use iced::advanced::widget::operation::{self, Operation};
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::widget::{self, Widget};
use iced::advanced::{overlay, Shell};
use iced::keyboard::{self, key};
use iced::time::{Duration, Instant};
use iced::touch;
use iced::widget::text_input::{default, StyleFn};
pub use iced::widget::text_input::{Status, Style, Value};
use iced::window;
use iced::{
    alignment, Color, Element, Event, Font, Length, Padding, Pixels, Point, Rectangle, Renderer,
    Size, Theme, Vector,
};
use unicode_segmentation::UnicodeSegmentation;
use vocara_model::util::name::{is_line_break, without_breaks};

pub use cursor::Cursor;
use editor::Editor;
use scroll::{Geometry, Reveal, Scroll};

use super::super::focus_ring::{typing, Typing};
use super::super::gesture::{pointer, Click};
use super::super::held_modifiers;
use super::super::keyboard_back::LetGo;
use super::super::pan_zoom::{self, Scroll as Wheel, TOUCH_SLOP};
use super::super::scroll_fling::{self, MacOsVelocityTracker};
use super::editor::control_held;
use super::show_on_screen::{self, Request};
use super::toolbar::{self, Item};
use super::undo::{self, History, Kind, Snapshot};
use super::{caret, DEFAULT_CARET};

type Paragraph = <Renderer as text::Renderer>::Paragraph;

/// A single-line field showing `value`, with `placeholder` while empty.
pub fn text_input<'a, Message: Clone>(placeholder: &str, value: &str) -> TextInput<'a, Message> {
    TextInput::new(placeholder, value)
}

/// A field that displays some text and lets the user edit it, one line.
pub struct TextInput<'a, Message> {
    id: Option<widget::Id>,
    placeholder: String,
    value: Value,
    font: Option<Font>,
    width: Length,
    padding: Padding,
    size: Option<Pixels>,
    line_height: text::LineHeight,
    on_input: Option<Box<dyn Fn(String) -> Message + 'a>>,
    on_submit: Option<Message>,
    on_escape: Option<Message>,
    leaves_down: bool,
    caret_color: Color,
    style: StyleFn<'a, Theme>,
    last_status: Option<Status>,
}

/// iced's default padding.
pub const DEFAULT_PADDING: Padding = Padding::new(5.0);

impl<'a, Message: Clone> TextInput<'a, Message> {
    /// A field showing `value`, with `placeholder` while empty.
    pub fn new(placeholder: &str, value: &str) -> Self {
        TextInput {
            id: None,
            placeholder: String::from(placeholder),
            value: Value::new(value),
            font: None,
            width: Length::Fill,
            padding: DEFAULT_PADDING,
            size: None,
            line_height: text::LineHeight::default(),
            on_input: None,
            on_submit: None,
            on_escape: None,
            leaves_down: false,
            caret_color: DEFAULT_CARET,
            style: Box::new(default),
            last_status: None,
        }
    }

    /// Its id, to focus it and find it.
    pub fn id(mut self, id: impl Into<widget::Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Its edits, as the whole new text; without, it cannot be edited.
    pub fn on_input(mut self, on_input: impl Fn(String) -> Message + 'a) -> Self {
        self.on_input = Some(Box::new(on_input));
        self
    }

    /// The message Return sends.
    pub fn on_submit(mut self, message: Message) -> Self {
        self.on_submit = Some(message);
        self
    }

    /// The message Escape sends while the field holds some text (a search
    /// field's clear, as an `NSSearchField`'s Escape): the field keeps the
    /// focus. Empty, or without one, Escape takes the focus away.
    pub fn on_escape(mut self, message: Message) -> Self {
        self.on_escape = Some(message);
        self
    }

    /// ↓ is not its own: what lies round it goes from it to what it has found (a
    /// search field's, `focus_traversal::card_grid`).
    pub fn leaves_down(mut self) -> Self {
        self.leaves_down = true;
        self
    }

    /// Its font (the renderer's default otherwise).
    pub fn font(mut self, font: Font) -> Self {
        self.font = Some(font);
        self
    }

    /// Its width.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Its padding: where its text sits inside it.
    pub fn padding<P: Into<Padding>>(mut self, padding: P) -> Self {
        self.padding = padding.into();
        self
    }

    /// Its text size.
    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.size = Some(size.into());
        self
    }

    /// Its line height.
    pub fn line_height(mut self, line_height: impl Into<text::LineHeight>) -> Self {
        self.line_height = line_height.into();
        self
    }

    /// Its caret's color (`TextField.cursorColor`).
    pub fn caret_color(mut self, color: Color) -> Self {
        self.caret_color = color;
        self
    }

    /// Its style.
    #[must_use]
    pub fn style(mut self, style: impl Fn(&Theme, Status) -> Style + 'a) -> Self {
        self.style = Box::new(style);
        self
    }

    fn input_method<'b>(&self, state: &'b State, layout: Layout<'_>) -> InputMethod<&'b str> {
        let Some(Focus {
            is_window_focused: true,
            ..
        }) = &state.is_focused
        else {
            return InputMethod::Disabled;
        };

        let text_bounds = layout.children().next().unwrap().bounds();

        let cursor_x = match state.cursor.state(&self.value) {
            cursor::State::Index(position) => caret_x(state, position, state.cursor.drawn()),
            cursor::State::Selection { start, end } => glyph_x(state, start.min(end)),
        };

        let x = (text_bounds.x + cursor_x).floor() - state.scroll.pixels();

        InputMethod::Enabled {
            cursor: Rectangle::new(
                Point::new(x, text_bounds.y),
                Size::new(1.0, text_bounds.height),
            ),
            purpose: input_method::Purpose::Normal,
            preedit: state.preedit.as_ref().map(input_method::Preedit::as_ref),
        }
    }

    fn draw_field(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        layout: Layout<'_>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let value = &self.value;
        let is_disabled = self.on_input.is_none();

        let bounds = layout.bounds();
        let text_bounds = layout.children().next().unwrap().bounds();

        let style = (self.style)(theme, self.last_status.unwrap_or(Status::Disabled));

        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: style.border,
                ..renderer::Quad::default()
            },
            style.background,
        );

        let text = value.to_string();

        // The text's scroll, which stays where it was put while the field
        // is not focused (see `scroll`).
        let offset = state.scroll.pixels();

        // The caret to draw over the text, and the selection to draw under
        // it.
        let (caret, selection) = if let Some(focus) = state
            .is_focused
            .as_ref()
            .filter(|focus| focus.is_window_focused)
        {
            match state.cursor.state(value) {
                cursor::State::Index(position) => {
                    let x = caret_x(state, position, state.cursor.drawn());

                    // A frame drawn at a time before its key was handled
                    // (two clocks) shows the caret, as the blink starts.
                    let is_caret_visible = !is_disabled
                        && (focus
                            .now
                            .saturating_duration_since(focus.updated_at)
                            .as_millis()
                            / CURSOR_BLINK_INTERVAL_MILLIS)
                            .is_multiple_of(2);

                    let caret = is_caret_visible.then(|| {
                        let width = state.value.raw().min_width();
                        let max_x = width.max(text_bounds.width - caret::MARGIN);
                        caret::rect(x, width, 0.0, text_bounds.height, max_x)
                    });

                    (caret, Vec::new())
                }
                cursor::State::Selection { start, end } => {
                    let selected = selected(state, start.min(end), end.max(start));
                    let boxes = selected.into_iter().map(|(left, right)| Rectangle {
                        x: text_bounds.x + left,
                        y: text_bounds.y,
                        width: right - left,
                        height: text_bounds.height,
                    });

                    (None, boxes.collect())
                }
            }
        } else {
            (None, Vec::new())
        };

        let draw = |renderer: &mut Renderer, viewport| {
            let paragraph = if text.is_empty()
                && state
                    .preedit
                    .as_ref()
                    .map(|preedit| preedit.content.is_empty())
                    .unwrap_or(true)
            {
                state.placeholder.raw()
            } else {
                state.value.raw()
            };

            for bounds in selection.iter().copied() {
                renderer.with_translation(Vector::new(-offset, 0.0), |renderer| {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds,
                            ..renderer::Quad::default()
                        },
                        style.selection,
                    );
                });
            }

            renderer.fill_paragraph(
                paragraph,
                text_bounds.anchor(
                    paragraph.min_bounds(),
                    alignment::Horizontal::Left,
                    alignment::Vertical::Center,
                ) + Vector::new(-offset, 0.0),
                if text.is_empty() {
                    style.placeholder
                } else {
                    style.value
                },
                viewport,
            );
        };

        if !selection.is_empty() {
            renderer.with_layer(text_bounds, |renderer| draw(renderer, *viewport));
        } else {
            draw(renderer, text_bounds);
        }

        // Over the text (`paintCursorAboveText`). `RenderEditable` clips
        // what it paints to its box only while the text overflows it or is
        // scrolled (`_hasVisualOverflow`): otherwise the caret's pixel above
        // and below the line shows.
        if let Some(rect) = caret {
            let overflows =
                state.value.raw().min_width() + caret::MARGIN > text_bounds.width || offset != 0.0;
            caret::draw(
                renderer,
                rect + Vector::new(text_bounds.x - offset, text_bounds.y),
                self.caret_color,
                if overflows {
                    caret::clip(text_bounds)
                } else {
                    *viewport
                },
            );
        }
    }

    /// The text position under `x` (in the field's coordinates) and
    /// whether it lies after the glyph left of it (Flutter's upstream
    /// affinity): `getPositionForOffset`. Past the text, where a selection
    /// of the word `marked` grows to there ([`Buffer::grown`]).
    ///
    /// [`Buffer::grown`]: cosmic_text::Buffer::grown
    fn position_at(
        &self,
        state: &State,
        text_bounds: Rectangle,
        x: f32,
        marked: Option<(usize, usize)>,
    ) -> (usize, bool) {
        let at = text_point(state, text_bounds, x - text_bounds.x);
        let buffer = state.value.raw().buffer();
        let content = self.value.to_string();
        let hit = buffer.hit(at.x, at.y).and_then(|hit| match marked {
            Some((start, end)) if hit.drawn == Drawn::RowEnd => {
                let end_of = |index| cosmic_text::Cursor::new(0, byte_of(&content, index));
                buffer.grown((end_of(start), end_of(end)), at.x, at.y)
            }
            _ => Some(hit),
        });
        let Some(hit) = hit else {
            return (0, false);
        };
        let index = index_of(&content, hit.index);
        (index, hit.affinity == Affinity::Before && index > 0)
    }

    /// A right-click came up at `position`, pressed there:
    /// `TextSelectionGestureDetectorBuilder.onSecondaryTap` on macOS.
    fn secondary_tap(
        &mut self,
        state: &mut State,
        layout: Layout<'_>,
        position: Point,
        clipboard: &mut dyn Clipboard,
    ) {
        let text_bounds = layout.children().next().unwrap().bounds();
        let (index, upstream) = self.position_at(state, text_bounds, position.x, None);
        let on_selection = match state.cursor.state(&self.value) {
            cursor::State::Index(caret) => caret == index,
            cursor::State::Selection { start, end } => {
                start.min(end) <= index && index <= start.max(end)
            }
        };
        if !on_selection || !state.is_focused() {
            let (start, end) = word_at(&self.value, index, upstream);
            let (before, was_focused) = (state.cursor, state.is_focused());
            state.cursor.select_range(start, end);
            focus(state);
            if before != state.cursor || !was_focused {
                state.scroll.schedule(Reveal::Animate);
            }
        }
        state.toolbar = Some(toolbar::State::new(
            position,
            toolbar::clipboard_has_text(clipboard),
        ));
    }
}

/// `RenderEditable.getWordAtOffset` on macOS: past the end of the text, the
/// caret at the end; otherwise the word (UAX #29, as ICU's word boundaries)
/// holding the character at `index`, or before it when `upstream`.
pub(super) fn word_at(value: &Value, index: usize, upstream: bool) -> (usize, usize) {
    if index >= value.len() {
        return (value.len(), value.len());
    }
    let character = if upstream { index - 1 } else { index };
    let content = value.to_string();
    let byte = content
        .grapheme_indices(true)
        .nth(character)
        .map_or(content.len(), |(byte, _)| byte);
    let word = super::word_around(&content, byte);
    let graphemes = |s: &str| s.graphemes(true).count();
    let first = graphemes(&content[..word.start]);
    (first, first + graphemes(&content[word]))
}

/// The word a double click at `index` selects: the word holding the
/// character there, or the one before it when `upstream`
/// ([`word_at`]), so a click at a word's start selects that word alone
/// (iced's took the word before the position as well). Past the end of
/// the text, the last word, as before.
fn double_click_word(value: &Value, index: usize, upstream: bool) -> (usize, usize) {
    if index >= value.len() {
        return (
            value.previous_start_of_word(index),
            value.next_end_of_word(index),
        );
    }
    word_at(value, index, upstream)
}

/// Focuses the field's `state` (a click, a right-click, a focus
/// operation), the caret shown afresh.
fn focus(state: &mut State) {
    let now = caret::blink_from();
    state.is_focused = Some(Focus {
        updated_at: now,
        now,
        is_window_focused: true,
        _typing: typing(),
    });
}

/// The field's menu, for the overlay: its text, cursor and edits.
struct Menu<'b, Message> {
    value: &'b mut Value,
    state: &'b mut State,
    on_input: Option<&'b dyn Fn(String) -> Message>,
    /// The field's layout, for the scroll.
    geometry: Geometry,
}

impl<Message> toolbar::Field<Message> for Menu<'_, Message> {
    fn menu(&self) -> Option<&toolbar::State> {
        self.state.toolbar.as_ref()
    }

    fn menu_mut(&mut self) -> Option<&mut toolbar::State> {
        self.state.toolbar.as_mut()
    }

    fn items(&self) -> Vec<Item> {
        let Some(menu) = &self.state.toolbar else {
            return Vec::new();
        };
        toolbar::items(
            self.on_input.is_some(),
            self.state.cursor.selection(self.value).is_some(),
            menu.can_paste(),
        )
    }

    fn perform(
        &mut self,
        item: Item,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        let state = &mut *self.state;
        state.toolbar = None;
        match item {
            Item::Copy => {
                if let Some((start, end)) = state.cursor.selection(self.value) {
                    clipboard.write(
                        clipboard::Kind::Standard,
                        self.value.select(start, end).to_string(),
                    );
                    // `copySelection(toolbar)`'s `bringIntoView`.
                    let x = extent_x(state, self.value);
                    bring_into_view(state, &self.geometry, x);
                }
            }
            Item::Cut => {
                let Some(on_input) = self.on_input else {
                    return;
                };
                if let Some((start, end)) = state.cursor.selection(self.value) {
                    clipboard.write(
                        clipboard::Kind::Standard,
                        self.value.select(start, end).to_string(),
                    );
                    let before = snapshot(self.value, state.cursor);
                    let mut editor = Editor::new(self.value, &mut state.cursor);
                    editor.delete();
                    shell.publish(on_input(editor.contents()));
                    edited(
                        &mut state.history,
                        before,
                        self.value,
                        state.cursor,
                        Kind::Other,
                    );
                    // The edit's reveal, then a `bringIntoView` after the
                    // frame, which stops it.
                    state.scroll.schedule(Reveal::Jump);
                }
            }
            Item::Paste => {
                let Some(on_input) = self.on_input else {
                    return;
                };
                let Some(content) = clipboard.read(clipboard::Kind::Standard) else {
                    return;
                };
                let content = pasted(&content);
                let before = snapshot(self.value, state.cursor);
                let mut editor = Editor::new(self.value, &mut state.cursor);
                editor.paste(Value::new(&content));
                shell.publish(on_input(editor.contents()));
                edited(
                    &mut state.history,
                    before,
                    self.value,
                    state.cursor,
                    Kind::Other,
                );
                state.scroll.schedule(Reveal::Jump);
            }
        }
        if let Some(focus) = &mut state.is_focused {
            focus.updated_at = caret::blink_from();
        }
        shell.request_redraw();
    }

    fn close(&mut self) {
        self.state.toolbar = None;
    }
}

impl<'a, Message: Clone + 'a> Widget<Message, Theme, Renderer> for TextInput<'a, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            disabled: self.on_input.is_none(),
            ..State::default()
        })
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        state.disabled = self.on_input.is_none();

        // Stop pasting if input becomes disabled
        if self.on_input.is_none() {
            state.is_pasting = None;
            // A disabled field takes no pointer: its menu goes.
            state.toolbar = None;
        }
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: Length::Shrink,
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let value = &self.value;

        let font = self.font.unwrap_or_else(|| renderer.default_font());
        let text_size = self.size.unwrap_or_else(|| renderer.default_size());
        let padding = self.padding.fit(Size::ZERO, limits.max());
        // One line, as SkParagraph laid it out (a whole pixel tall:
        // `RenderEditable` took a single-line field's text's height), where
        // iced's is the line height unrounded.
        let height =
            Pixels(crate::ui::core::text::line_box(font, text_size.0, self.line_height).height);

        let limits = limits.width(self.width).shrink(padding);
        let text_bounds = limits.resolve(self.width, height, Size::ZERO);

        let placeholder_text = Text {
            font,
            line_height: self.line_height,
            content: self.placeholder.as_str(),
            bounds: Size::new(f32::INFINITY, text_bounds.height),
            size: text_size,
            align_x: text::Alignment::Default,
            align_y: alignment::Vertical::Center,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::default(),
        };

        let _ = state.placeholder.update(placeholder_text);

        let _ = state.value.update(Text {
            content: &value.to_string(),
            ..placeholder_text
        });

        let text = layout::Node::new(text_bounds).move_to(Point::new(padding.left, padding.top));

        layout::Node::with_children(text_bounds.expand(padding), vec![text])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<State>();

        operation.text_input(self.id.as_ref(), layout.bounds(), state);
        operation.focusable(self.id.as_ref(), layout.bounds(), state);
        // Its own state ([`State`]) and its text box, for the keyboard's
        // traversal (`focus_traversal`).
        operation.custom(self.id.as_ref(), text_bounds(layout), state);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let update_cache = |state, value| {
            replace_paragraph(
                renderer,
                state,
                layout,
                value,
                self.font,
                self.size,
                self.line_height,
            );
        };

        // The modifiers the window holds, not those of the last change the
        // field saw: a dialog over it took the change when ⇧ was let go
        // under it, and a click here afterwards grew the selection.
        held_modifiers::saw(event);
        state(tree).keyboard_modifiers = held_modifiers::held();

        if !matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            // A reveal whose frame has been drawn ran at that frame's end,
            // before this.
            let state = state(tree);
            // What the views around took is gone; what they did not, stale.
            state.requests.clear();
            flush_reveal(state, layout, &self.value);
        }

        match &event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let state = state(tree);
                let cursor_before = state.cursor;
                let was_focused = state.is_focused();

                let click_position = cursor.position_over(layout.bounds());

                // The press closes the menu (`onTapDown` on macOS), in the
                // field or out of it, and the right button down before it
                // opens none in the selection it begins.
                state.toolbar = None;
                state.secondary_press = None;

                if click_position.is_some() {
                    focus(state);
                } else if was_focused {
                    state.unfocus();
                    shell.request_redraw();
                }

                if let Some(cursor_position) = click_position {
                    let text_layout = layout.children().next().unwrap();

                    let target = cursor_position.x - text_layout.bounds().x;

                    // Counted on the pointer events' clock: a test's double
                    // click came apart on a busy machine.
                    let click = Click::new(cursor_position, state.last_click);

                    match click.kind() {
                        click::Kind::Single => {
                            // Left of the text too, which is where a name
                            // read from the right ends.
                            let at = text_point(state, text_layout.bounds(), target);
                            let pressed = if state.keyboard_modifiers.shift() {
                                let pressed = caret_of(state, &self.value);
                                drag_to(state, &self.value, pressed, at);
                                pressed
                            } else {
                                let hit = state.value.raw().buffer().hit(at.x, at.y);
                                let hit = hit.unwrap_or_default();
                                let position = index_of(&self.value.to_string(), hit.index);
                                state.cursor.put(position, hit.drawn);
                                Some(hit)
                            };

                            state.is_dragging = Some(Drag::Select {
                                pressed,
                                left: state.cursor,
                            });
                        }
                        click::Kind::Double => {
                            let text = text_layout.bounds();
                            let (index, upstream) =
                                self.position_at(state, text, cursor_position.x, None);
                            let word = double_click_word(&self.value, index, upstream);

                            state.cursor.select_range(word.0, word.1);

                            state.is_dragging = Some(Drag::SelectWords { anchor: word });
                        }
                        click::Kind::Triple => {
                            state.cursor.select_all(&self.value);
                            state.is_dragging = None;
                        }
                    }

                    state.last_click = Some(click);

                    // A click that moved the selection or brought the focus
                    // reveals the caret (`userUpdateTextEditingValue`,
                    // `_handleFocusChanged`).
                    if cursor_before != state.cursor || !was_focused {
                        state.scroll.schedule(Reveal::Animate);
                    }

                    if cursor_before != state.cursor {
                        shell.request_redraw();
                    }

                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                let state = state(tree);
                if cursor.is_over(layout.bounds()) {
                    if *button == mouse::Button::Right && self.on_input.is_some() {
                        // `onSecondaryTapDown`: the place the menu opens.
                        state.secondary_press = cursor.position();
                        shell.capture_event();
                    }
                } else if state.is_focused.is_some() {
                    // Any pointer down outside the field unfocuses it
                    // (`TextFieldTapRegion`'s tap outside).
                    state.unfocus();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Right)) => {
                let state = state(tree);
                if let (Some(pressed), Some(released)) =
                    (state.secondary_press.take(), cursor.position())
                {
                    if pressed.distance(released) <= toolbar::TAP_SLOP {
                        self.secondary_tap(state, layout, pressed, clipboard);
                        shell.capture_event();
                        shell.request_redraw();
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. })
            | Event::Touch(touch::Event::FingerLost { .. }) => {
                state(tree).is_dragging = None;
            }
            Event::Mouse(mouse::Event::CursorMoved { .. })
            | Event::Touch(touch::Event::FingerMoved { .. }) => {
                let state = state(tree);

                if let Some((is_dragging, position)) = state.is_dragging.zip(pointer(cursor)) {
                    let text_layout = layout.children().next().unwrap();

                    let position_x = position.x;
                    let target = position.x - text_layout.bounds().x;

                    let value = self.value.clone();
                    let at = text_point(state, text_layout.bounds(), target);

                    let selection_before = state.cursor.selection(&value);
                    let cursor_before = state.cursor;

                    match is_dragging {
                        Drag::Select { pressed, left } => {
                            // A key moved the caret since: from there.
                            let pressed = if left == state.cursor {
                                pressed
                            } else {
                                caret_of(state, &value)
                            };
                            drag_to(state, &value, pressed, at);
                            state.is_dragging = Some(Drag::Select {
                                pressed,
                                left: state.cursor,
                            });
                        }
                        Drag::SelectWords { anchor } => {
                            let text = text_layout.bounds();
                            let (index, upstream) =
                                self.position_at(state, text, position_x, Some(anchor));
                            let word = double_click_word(&value, index, upstream);
                            if word.0 < anchor.0 {
                                state.cursor.select_range(word.0, anchor.1);
                            } else {
                                state.cursor.select_range(anchor.0, word.1.max(anchor.1));
                            }
                        }
                    }

                    if let Some(focus) = &mut state.is_focused {
                        focus.updated_at = caret::blink_from();
                    }

                    // A drag shows the selection's moving end at once, on
                    // the side the pointer is of a word it marks whole.
                    if cursor_before != state.cursor {
                        let geometry = geometry(state, layout);
                        let x = match is_dragging {
                            Drag::Select { .. } => pointed_x(state, &value, at),
                            Drag::SelectWords { .. } => extent_x(state, &value),
                        };
                        bring_into_view(state, &geometry, x);
                        shell.request_redraw();
                    }

                    if selection_before != state.cursor.selection(&value) {
                        shell.request_redraw();
                    }

                    shell.capture_event();
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                text,
                modified_key,
                physical_key,
                ..
            }) => {
                let state = state(tree);

                if let Some(focus) = &mut state.is_focused {
                    let modifiers = state.keyboard_modifiers;

                    // ⌘Z and ⇧⌘Z: the field's own history (`undo`).
                    if let Some(redo) = undo::undo_key(key.to_latin(*physical_key), modifiers) {
                        if let Some(on_input) = &self.on_input {
                            let current = snapshot(&self.value, state.cursor);
                            let step = if redo {
                                state.history.redo(current)
                            } else {
                                state.history.undo(current)
                            };
                            if let Some(step) = step {
                                self.value = Value::new(&step.text);
                                state.cursor = step.cursor;
                                shell.publish(on_input(step.text));

                                focus.updated_at = caret::blink_from();
                                state.toolbar = None;
                                state.is_pasting = None;
                                state.scroll.schedule(Reveal::Animate);
                                update_cache(state, &self.value);
                            }
                        }
                        shell.capture_event();
                        return;
                    }

                    match key.to_latin(*physical_key) {
                        Some('c') if state.keyboard_modifiers.command() => {
                            if let Some((start, end)) = state.cursor.selection(&self.value) {
                                clipboard.write(
                                    clipboard::Kind::Standard,
                                    self.value.select(start, end).to_string(),
                                );
                            }

                            shell.capture_event();
                            return;
                        }
                        Some('x') if state.keyboard_modifiers.command() => {
                            let Some(on_input) = &self.on_input else {
                                return;
                            };

                            // Nothing to cut without a selection
                            // (`CopySelectionTextIntent.cut` does nothing
                            // with a collapsed one).
                            let Some((start, end)) = state.cursor.selection(&self.value) else {
                                shell.capture_event();
                                return;
                            };
                            clipboard.write(
                                clipboard::Kind::Standard,
                                self.value.select(start, end).to_string(),
                            );

                            let before = snapshot(&self.value, state.cursor);
                            let mut editor = Editor::new(&mut self.value, &mut state.cursor);
                            editor.delete();

                            let message = (on_input)(editor.contents());
                            shell.publish(message);
                            shell.capture_event();
                            edited(
                                &mut state.history,
                                before,
                                &self.value,
                                state.cursor,
                                Kind::Other,
                            );

                            focus.updated_at = caret::blink_from();
                            state.toolbar = None;
                            state.scroll.schedule(Reveal::Animate);
                            update_cache(state, &self.value);
                            return;
                        }
                        Some('v')
                            if state.keyboard_modifiers.command()
                                && !state.keyboard_modifiers.alt() =>
                        {
                            let Some(on_input) = &self.on_input else {
                                return;
                            };

                            let content = match state.is_pasting.take() {
                                Some(content) => content,
                                None => Value::new(&pasted(
                                    &clipboard
                                        .read(clipboard::Kind::Standard)
                                        .unwrap_or_default(),
                                )),
                            };

                            let before = (self.value.to_string(), state.cursor);
                            let mut editor = Editor::new(&mut self.value, &mut state.cursor);
                            editor.paste(content.clone());

                            shell.publish((on_input)(editor.contents()));
                            shell.capture_event();
                            edited(
                                &mut state.history,
                                snapshot_of(&before),
                                &self.value,
                                state.cursor,
                                Kind::Other,
                            );

                            state.is_pasting = Some(content);
                            focus.updated_at = caret::blink_from();
                            state.toolbar = None;
                            if before != (self.value.to_string(), state.cursor) {
                                state.scroll.schedule(Reveal::Animate);
                            }
                            update_cache(state, &self.value);
                            return;
                        }
                        Some('a') if state.keyboard_modifiers.command() => {
                            let cursor_before = state.cursor;

                            state.cursor.select_all(&self.value);

                            if cursor_before != state.cursor {
                                focus.updated_at = caret::blink_from();

                                shell.request_redraw();
                            }

                            // `_updateSelection`'s `bringIntoView`.
                            let geometry = geometry(state, layout);
                            let x = extent_x(state, &self.value);
                            bring_into_view(state, &geometry, x);

                            shell.capture_event();
                            return;
                        }
                        _ => {}
                    }

                    if let Some(text) = text {
                        let Some(on_input) = &self.on_input else {
                            return;
                        };

                        state.is_pasting = None;

                        // A U+2028 or a U+2029 (no control character) goes
                        // in as the space a paste puts for it (`pasted`).
                        if let Some(c) = text.chars().next().filter(|c| !c.is_control()).map(|c| {
                            if is_line_break(c) {
                                ' '
                            } else {
                                c
                            }
                        }) {
                            let before = snapshot(&self.value, state.cursor);
                            let mut editor = Editor::new(&mut self.value, &mut state.cursor);

                            editor.insert(c);

                            let message = (on_input)(editor.contents());
                            shell.publish(message);
                            shell.capture_event();
                            edited(
                                &mut state.history,
                                before,
                                &self.value,
                                state.cursor,
                                Kind::Typing,
                            );

                            focus.updated_at = caret::blink_from();
                            state.toolbar = None;
                            state.scroll.schedule(Reveal::Animate);
                            update_cache(state, &self.value);
                            return;
                        }
                    }

                    let from_the_right = {
                        let mut runs = state.value.raw().buffer().layout_runs();
                        runs.next().is_some_and(|run| run.rtl)
                    };
                    let mirrored = mirrored(modified_key).filter(|_| from_the_right);
                    let modified_key = mirrored.as_ref().unwrap_or(modified_key);

                    // ⌃B and ⌃F go by the text, whichever way it reads.
                    let macos_shortcut = convert_macos_shortcut(key, modifiers)
                        .filter(|_| cfg!(target_os = "macos"));
                    let modified_key = macos_shortcut.as_ref().unwrap_or(modified_key);
                    // Home and End only scroll on macOS, but ⌃A and ⌃E (the
                    // Emacs keys, converted to them above) move the caret.
                    let scroll_only = SCROLL_KEYS_ONLY_SCROLL && macos_shortcut.is_none();

                    match modified_key.as_ref() {
                        keyboard::Key::Named(key::Named::Enter) => {
                            if let Some(on_submit) = self.on_submit.clone() {
                                shell.publish(on_submit);
                                shell.capture_event();
                            }
                        }
                        keyboard::Key::Named(key::Named::Backspace) => {
                            let Some(on_input) = &self.on_input else {
                                return;
                            };

                            if state.cursor.selection(&self.value).is_none() {
                                if modifiers.macos_command() {
                                    state
                                        .cursor
                                        .select_range(state.cursor.start(&self.value), 0);
                                } else if modifiers.jump() {
                                    state.cursor.select_left_by_words(&self.value);
                                }
                            }

                            let before = (self.value.to_string(), state.cursor);
                            let mut editor = Editor::new(&mut self.value, &mut state.cursor);
                            editor.backspace();

                            let message = (on_input)(editor.contents());
                            shell.publish(message);
                            shell.capture_event();
                            edited(
                                &mut state.history,
                                snapshot_of(&before),
                                &self.value,
                                state.cursor,
                                Kind::Deleting,
                            );

                            focus.updated_at = caret::blink_from();
                            state.toolbar = None;
                            if before != (self.value.to_string(), state.cursor) {
                                state.scroll.schedule(Reveal::Animate);
                            }
                            update_cache(state, &self.value);
                        }
                        keyboard::Key::Named(key::Named::Delete) => {
                            let Some(on_input) = &self.on_input else {
                                return;
                            };

                            if state.cursor.selection(&self.value).is_none() {
                                if modifiers.macos_command() {
                                    state.cursor.select_range(
                                        state.cursor.start(&self.value),
                                        self.value.len(),
                                    );
                                } else if modifiers.jump() {
                                    state.cursor.select_right_by_words(&self.value);
                                }
                            }

                            let before = (self.value.to_string(), state.cursor);
                            let mut editor = Editor::new(&mut self.value, &mut state.cursor);
                            editor.delete();

                            let message = (on_input)(editor.contents());
                            shell.publish(message);
                            shell.capture_event();
                            edited(
                                &mut state.history,
                                snapshot_of(&before),
                                &self.value,
                                state.cursor,
                                Kind::Deleting,
                            );

                            focus.updated_at = caret::blink_from();
                            state.toolbar = None;
                            if before != (self.value.to_string(), state.cursor) {
                                state.scroll.schedule(Reveal::Animate);
                            }
                            update_cache(state, &self.value);
                        }
                        keyboard::Key::Named(key::Named::Home)
                            if scroll_only && !modifiers.shift() =>
                        {
                            // `scrollToBeginningOfDocument:`: the text
                            // scrolls to its start; the caret stays.
                            let geometry = geometry(state, layout);
                            bring_into_view(state, &geometry, glyph_x(state, 0));
                            shell.request_redraw();
                            shell.capture_event();
                        }
                        keyboard::Key::Named(key::Named::End)
                            if scroll_only && !modifiers.shift() =>
                        {
                            // `scrollToEndOfDocument:`.
                            let geometry = geometry(state, layout);
                            let end = glyph_x(state, self.value.len());
                            bring_into_view(state, &geometry, end);
                            shell.request_redraw();
                            shell.capture_event();
                        }
                        keyboard::Key::Named(key::Named::Home) => {
                            let cursor_before = state.cursor;

                            if modifiers.shift() {
                                state
                                    .cursor
                                    .select_range(state.cursor.start(&self.value), 0);
                            } else {
                                state.cursor.put(0, drawn_at_an_end(&state.value));
                            }

                            if cursor_before != state.cursor {
                                focus.updated_at = caret::blink_from();

                                shell.request_redraw();
                            }

                            let geometry = geometry(state, layout);
                            let x = extent_x(state, &self.value);
                            bring_into_view(state, &geometry, x);

                            shell.capture_event();
                        }
                        keyboard::Key::Named(key::Named::End) => {
                            let cursor_before = state.cursor;

                            if modifiers.shift() {
                                state.cursor.select_range(
                                    state.cursor.start(&self.value),
                                    self.value.len(),
                                );
                            } else {
                                state
                                    .cursor
                                    .put(self.value.len(), drawn_at_an_end(&state.value));
                            }

                            if cursor_before != state.cursor {
                                focus.updated_at = caret::blink_from();

                                shell.request_redraw();
                            }

                            let geometry = geometry(state, layout);
                            let x = extent_x(state, &self.value);
                            bring_into_view(state, &geometry, x);

                            shell.capture_event();
                        }
                        keyboard::Key::Named(key::Named::ArrowLeft) => {
                            let cursor_before = state.cursor;

                            if modifiers.macos_command() {
                                if modifiers.shift() {
                                    state
                                        .cursor
                                        .select_range(state.cursor.start(&self.value), 0);
                                } else {
                                    state.cursor.put(0, drawn_at_an_end(&state.value));
                                }
                            } else if modifiers.jump() {
                                if modifiers.shift() {
                                    state.cursor.select_left_by_words(&self.value);
                                } else {
                                    state.cursor.move_left_by_words(&self.value);
                                }
                            } else if modifiers.shift() {
                                state.cursor.select_left(&self.value);
                            } else {
                                state.cursor.move_left(&self.value);
                            }

                            if cursor_before != state.cursor {
                                focus.updated_at = caret::blink_from();

                                shell.request_redraw();
                            }

                            let geometry = geometry(state, layout);
                            let x = extent_x(state, &self.value);
                            bring_into_view(state, &geometry, x);

                            shell.capture_event();
                        }
                        keyboard::Key::Named(key::Named::ArrowRight) => {
                            let cursor_before = state.cursor;

                            if modifiers.macos_command() {
                                if modifiers.shift() {
                                    state.cursor.select_range(
                                        state.cursor.start(&self.value),
                                        self.value.len(),
                                    );
                                } else {
                                    state
                                        .cursor
                                        .put(self.value.len(), drawn_at_an_end(&state.value));
                                }
                            } else if modifiers.jump() {
                                if modifiers.shift() {
                                    state.cursor.select_right_by_words(&self.value);
                                } else {
                                    state.cursor.move_right_by_words(&self.value);
                                }
                            } else if modifiers.shift() {
                                state.cursor.select_right(&self.value);
                            } else {
                                state.cursor.move_right(&self.value);
                            }

                            if cursor_before != state.cursor {
                                focus.updated_at = caret::blink_from();

                                shell.request_redraw();
                            }

                            let geometry = geometry(state, layout);
                            let x = extent_x(state, &self.value);
                            bring_into_view(state, &geometry, x);

                            shell.capture_event();
                        }
                        // One line has no line above or below it: ↑ moves the
                        // caret to the start and ↓ to the end (⇧ selecting),
                        // as a macOS field does, and the field keeps the key.
                        // Passed on, it reached a video's controls on a
                        // technique page, which turned its volume.
                        keyboard::Key::Named(
                            named @ (key::Named::ArrowUp | key::Named::ArrowDown),
                        ) if !(self.leaves_down
                            && named == key::Named::ArrowDown
                            && modifiers.is_empty()) =>
                        {
                            let cursor_before = state.cursor;
                            let to = if named == key::Named::ArrowUp {
                                0
                            } else {
                                self.value.len()
                            };

                            if modifiers.shift() {
                                state
                                    .cursor
                                    .select_range(state.cursor.start(&self.value), to);
                            } else {
                                state.cursor.put(to, drawn_at_an_end(&state.value));
                            }

                            if cursor_before != state.cursor {
                                focus.updated_at = caret::blink_from();

                                shell.request_redraw();
                            }

                            let geometry = geometry(state, layout);
                            let x = extent_x(state, &self.value);
                            bring_into_view(state, &geometry, x);

                            shell.capture_event();
                        }
                        keyboard::Key::Named(key::Named::Escape)
                            if self.on_escape.is_some() && !self.value.is_empty() =>
                        {
                            if let Some(on_escape) = self.on_escape.clone() {
                                shell.publish(on_escape);
                            }
                            state.toolbar = None;
                            shell.capture_event();
                        }
                        keyboard::Key::Named(key::Named::Escape) => {
                            state.unfocus();
                            state.is_dragging = None;
                            state.is_pasting = None;

                            state.keyboard_modifiers = keyboard::Modifiers::default();

                            shell.capture_event();
                            shell.request_redraw();
                        }
                        _ => {}
                    }
                }
            }
            Event::Keyboard(keyboard::Event::KeyReleased { key, .. }) => {
                let state = state(tree);

                if state.is_focused.is_some()
                    && matches!(key.as_ref(), keyboard::Key::Character("v"))
                {
                    state.is_pasting = None;

                    shell.capture_event();
                }

                state.is_pasting = None;
            }
            Event::InputMethod(event) => match event {
                input_method::Event::Opened | input_method::Event::Closed => {
                    let state = state(tree);

                    state.preedit = matches!(event, input_method::Event::Opened)
                        .then(input_method::Preedit::new);

                    shell.request_redraw();
                }
                input_method::Event::Preedit(content, selection) => {
                    let state = state(tree);

                    if state.is_focused.is_some() {
                        state.preedit = Some(input_method::Preedit {
                            content: content.to_owned(),
                            selection: selection.clone(),
                            text_size: self.size,
                        });

                        shell.request_redraw();
                    }
                }
                input_method::Event::Commit(text) => {
                    let state = state(tree);

                    if let Some(focus) = &mut state.is_focused {
                        let Some(on_input) = &self.on_input else {
                            return;
                        };

                        // On one line, as a paste goes in: a U+2029 the
                        // Character Viewer or an input method committed was
                        // kept, drawn as nothing and saved as a space.
                        let before = snapshot(&self.value, state.cursor);
                        let mut editor = Editor::new(&mut self.value, &mut state.cursor);
                        editor.paste(Value::new(&pasted(text)));

                        focus.updated_at = caret::blink_from();
                        state.is_pasting = None;
                        state.toolbar = None;
                        state.scroll.schedule(Reveal::Animate);

                        let message = (on_input)(editor.contents());
                        shell.publish(message);
                        shell.capture_event();
                        edited(
                            &mut state.history,
                            before,
                            &self.value,
                            state.cursor,
                            Kind::Typing,
                        );

                        update_cache(state, &self.value);
                    }
                }
            },
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let over = cursor.is_over(layout.bounds());
                let wheel = pan_zoom::current();
                let state = state(tree);
                let geometry = geometry(state, layout);
                match wheel {
                    Wheel::Signal => {
                        let dx =
                            horizontal_scroll(*delta, state.keyboard_modifiers).filter(|_| over);
                        if dx.is_some_and(|dx| state.scroll.scroll_by(&geometry, dx)) {
                            shell.capture_event();
                            shell.request_redraw();
                        }
                    }
                    // Its `Scrollable`'s horizontal drag, there while the
                    // text can scroll (`setCanDrag`): it holds the offset,
                    // and enters the gesture's arena (see `input::scroll`).
                    Wheel::Start { gesture, time }
                        if over && (geometry.max() > 0.0 || state.scroll.pixels() != 0.0) =>
                    {
                        state.scroll.hold();
                        let mut tracker = MacOsVelocityTracker::default();
                        tracker.add(time, 0.0, pan_zoom::event_time());
                        state.pan = Some(Pan {
                            gesture,
                            pan: Vector::ZERO,
                            entry: pan_zoom::enter(gesture, time),
                            won: None,
                            tracker,
                        });
                        shell.capture_event();
                        shell.request_redraw();
                    }
                    Wheel::Update {
                        gesture,
                        delta,
                        time,
                    } => {
                        if let Some(pan) = state.pan.as_mut().filter(|p| p.gesture == gesture) {
                            pan.pan += delta;
                            pan.tracker.add(time, pan.pan.x, pan_zoom::event_time());
                            // Alone in the arena it won at the start, and
                            // this move is its drag's; with others, neither
                            // drag moves until one is past its slop (the
                            // field's handed the move first), and the move
                            // that takes it past starts the drag.
                            let mut moves = true;
                            if pan.won.is_none() {
                                pan.won = pan.entry.standing();
                                if pan.won.is_none() && pan.pan.x.abs() > TOUCH_SLOP as f32 {
                                    pan.won = Some(pan.entry.accept());
                                    moves = false;
                                }
                            }
                            match pan.won {
                                None => shell.capture_event(),
                                Some(true) if moves => {
                                    // `applyUserOffset(dx)`.
                                    state.scroll.scroll_by(&geometry, -delta.x);
                                    shell.capture_event();
                                    shell.request_redraw();
                                }
                                Some(true) => shell.capture_event(),
                                Some(false) => {}
                            }
                        }
                    }
                    Wheel::End { gesture } => {
                        if let Some(pan) = state.pan.as_mut().filter(|p| p.gesture == gesture) {
                            if pan.won.is_none() {
                                // Alone, it won at the start though nothing
                                // moved since.
                                pan.won = pan.entry.standing();
                            }
                            match pan.won {
                                Some(true) => {
                                    let estimate = pan.tracker.estimate(pan_zoom::event_time());
                                    let velocity = scroll_fling::drag_end(estimate);
                                    state.scroll.fling(&geometry, velocity);
                                    shell.capture_event();
                                    shell.request_redraw();
                                }
                                // Neither won: nothing moved.
                                None => shell.capture_event(),
                                Some(false) => {}
                            }
                        }
                    }
                    // A finger on the trackpad during macOS's momentum, the
                    // pointer over the field: its `Scrollable`'s
                    // `pointerScroll(0)` (see `input::scroll`). A view
                    // around it stops too.
                    Wheel::InertiaCancel => {
                        if over && state.scroll.stop(&geometry) {
                            shell.request_redraw();
                        }
                    }
                    // The momentum after a swipe no other drag won reached
                    // nothing (in a scroll view, the view keeps it from
                    // the field).
                    Wheel::Nothing { gesture } => {
                        if state
                            .pan
                            .as_ref()
                            .is_some_and(|p| p.gesture == gesture && p.won != Some(false))
                        {
                            shell.capture_event();
                        }
                    }
                    Wheel::Start { .. } => {}
                }
            }
            Event::Window(window::Event::Unfocused) => {
                let state = state(tree);

                if let Some(focus) = &mut state.is_focused {
                    focus.is_window_focused = false;
                }
                state.toolbar = None;
                // No drag outlives the window's focus: its release may go
                // to the window that took it (alt-tab on Windows), and a
                // move anywhere in the window went on moving the selection.
                state.is_dragging = None;
            }
            Event::Window(window::Event::Focused) => {
                let state = state(tree);

                if let Some(focus) = &mut state.is_focused {
                    focus.is_window_focused = true;
                    focus.updated_at = caret::blink_from();
                    state.scroll.schedule(Reveal::Animate);

                    shell.request_redraw();
                }
            }
            Event::Window(window::Event::Rescaled(scale_factor)) => {
                caret::set_scale_factor(*scale_factor);
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                let state = state(tree);

                state.requests.clear();
                flush_reveal(state, layout, &self.value);
                let geometry = geometry(state, layout);
                let x = extent_x(state, &self.value);
                if state.scroll.frame(*now, &geometry, x) {
                    shell.request_redraw();
                }

                if let Some(focus) = state
                    .is_focused
                    .as_mut()
                    .filter(|focus| focus.is_window_focused)
                {
                    if matches!(state.cursor.state(&self.value), cursor::State::Index(_)) {
                        focus.now = *now;

                        let millis_until_redraw = CURSOR_BLINK_INTERVAL_MILLIS
                            - now.saturating_duration_since(focus.updated_at).as_millis()
                                % CURSOR_BLINK_INTERVAL_MILLIS;

                        shell.request_redraw_at(
                            *now + Duration::from_millis(millis_until_redraw as u64),
                        );
                    }

                    shell.request_input_method(&self.input_method(state, layout));
                }
            }
            _ => {}
        }

        let state = state(tree);
        let is_disabled = self.on_input.is_none();

        let status = if is_disabled {
            Status::Disabled
        } else if state.is_focused() {
            Status::Focused {
                is_hovered: cursor.is_over(layout.bounds()),
            }
        } else if cursor.is_over(layout.bounds()) {
            Status::Hovered
        } else {
            Status::Active
        };

        if let Event::Window(window::Event::RedrawRequested(_now)) = event {
            self.last_status = Some(status);
        } else if self
            .last_status
            .is_some_and(|last_status| status != last_status)
        {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.draw_field(tree, renderer, theme, layout, viewport);
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            if self.on_input.is_none() {
                mouse::Interaction::Idle
            } else {
                mouse::Interaction::Text
            }
        } else {
            mouse::Interaction::default()
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        _renderer: &Renderer,
        _viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_mut::<State>();
        let position = state.toolbar.as_mut()?.position(translation);
        let geometry = geometry(state, layout);
        Some(toolbar::overlay(
            Box::new(Menu {
                value: &mut self.value,
                state,
                on_input: self.on_input.as_deref(),
                geometry,
            }),
            position,
        ))
    }
}

impl<'a, Message: Clone + 'a> From<TextInput<'a, Message>> for Element<'a, Message> {
    fn from(text_input: TextInput<'a, Message>) -> Element<'a, Message> {
        Element::new(text_input)
    }
}

/// The state of a [`TextInput`].
#[derive(Debug, Default, Clone)]
pub struct State {
    value: paragraph::Plain<Paragraph>,
    placeholder: paragraph::Plain<Paragraph>,
    is_focused: Option<Focus>,
    /// When it last let go of the focus, if it has had it.
    let_go: Option<LetGo>,
    is_dragging: Option<Drag>,
    is_pasting: Option<Value>,
    preedit: Option<input_method::Preedit>,
    last_click: Option<Click>,
    cursor: Cursor,
    keyboard_modifiers: keyboard::Modifiers,
    /// A right-button press in the field, until it comes up.
    secondary_press: Option<Point>,
    /// The open context menu.
    toolbar: Option<toolbar::State>,
    /// The text's horizontal scroll.
    scroll: Scroll,
    /// What it asks the scroll view around it to show
    /// (`show_on_screen`).
    pub(super) requests: Vec<Request>,
    /// It cannot be edited (`enabled: false`): it takes no focus from the
    /// keyboard's traversal.
    disabled: bool,
    /// The trackpad gesture that started on it last.
    pan: Option<Pan>,
    /// Its edits, for ⌘Z and ⇧⌘Z (`undo`).
    history: History<Cursor>,
}

fn state(tree: &mut Tree) -> &mut State {
    tree.state.downcast_mut::<State>()
}

/// The field's text and caret now, for its history.
fn snapshot(value: &Value, cursor: Cursor) -> Snapshot<Cursor> {
    Snapshot {
        text: value.to_string(),
        cursor,
    }
}

/// A `(text, caret)` taken before an edit, for its history.
fn snapshot_of((text, cursor): &(String, Cursor)) -> Snapshot<Cursor> {
    Snapshot {
        text: text.clone(),
        cursor: *cursor,
    }
}

/// Takes in an edit of `kind` that left `value` and `cursor` from
/// `before`: a step of the history, unless it changed nothing.
fn edited(
    history: &mut History<Cursor>,
    before: Snapshot<Cursor>,
    value: &Value,
    cursor: Cursor,
    kind: Kind,
) {
    let after = snapshot(value, cursor);
    if after.text != before.text {
        // On the events' clock, as the caret's blink is timed: a test's
        // keys handed in a second apart are two runs of typing.
        history.record(before, kind, pan_zoom::event_time());
        history.left(after);
    }
}

/// A trackpad gesture that started on the field: its pan so far, its
/// horizontal drag's place in the gesture's arena and whether it won
/// there (`None` while undecided), and the pan's velocity tracker.
#[derive(Debug, Clone)]
struct Pan {
    gesture: u64,
    pan: Vector,
    entry: pan_zoom::Entry,
    won: Option<bool>,
    tracker: MacOsVelocityTracker,
}

#[derive(Debug, Clone)]
struct Focus {
    updated_at: Instant,
    now: Instant,
    is_window_focused: bool,
    /// Which takes the ring off whatever control had it (`focus_ring`).
    _typing: Rc<Typing>,
}

#[derive(Debug, Clone, Copy)]
enum Drag {
    /// Letters from where it was `pressed`, or from the base of what a
    /// ⇧-click grew; `left` is the cursor its last move left.
    Select {
        pressed: Option<cosmic_text::Cursor>,
        left: Cursor,
    },
    /// Words from a double click, `anchor` the word it selected first.
    SelectWords { anchor: (usize, usize) },
}

impl State {
    /// Whether the field is focused.
    pub fn is_focused(&self) -> bool {
        self.is_focused.is_some()
    }

    /// The field's cursor.
    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// Whether its context menu is open.
    pub fn has_menu(&self) -> bool {
        self.toolbar.is_some()
    }

    /// How far its text is scrolled left, as last drawn.
    pub fn scroll_offset(&self) -> f32 {
        self.scroll.pixels()
    }

    /// Focused by the app (`autofocus`, a focus request), which
    /// `EditableText` took as its own (`_flagInternalFocus`): the caret at
    /// the end, as a field with no selection yet got it, and revealed.
    fn focus(&mut self) {
        focus(self);
        self.move_cursor_to_end();
        self.scroll.schedule(Reveal::Animate);
    }

    /// Unfocused, its text back at its start (see `scroll`): a long name
    /// went on showing its last words in a field the user had left. A drag
    /// in it ends: its release may never come.
    fn unfocus(&mut self) {
        if self.is_focused.take().is_some() {
            self.let_go = Some(LetGo::now());
        }
        self.toolbar = None;
        self.is_dragging = None;
        self.scroll.to_start();
    }

    fn move_cursor_to_front(&mut self) {
        self.cursor.move_to(0);
    }

    fn move_cursor_to_end(&mut self) {
        self.cursor.move_to(usize::MAX);
    }

    fn move_cursor_to(&mut self, position: usize) {
        self.cursor.move_to(position);
    }

    fn select_all(&mut self) {
        self.cursor.select_range(0, usize::MAX);
    }

    fn select_range(&mut self, start: usize, end: usize) {
        self.cursor.select_range(start, end);
    }
}

impl crate::ui::core::widgets::focus_traversal::Traversable for State {
    fn can_focus(&self) -> bool {
        !self.disabled
    }

    fn is_focused(&self) -> bool {
        State::is_focused(self)
    }

    /// Focused from elsewhere: a single-line field selects all its text on
    /// macOS (`selectAllOnFocus`), and its end is revealed.
    fn focus_by_traversal(&mut self) {
        focus(self);
        self.select_all();
        self.scroll.schedule(Reveal::Animate);
    }

    fn unfocus_by_traversal(&mut self) {
        State::unfocus(self);
    }

    fn let_go(&self) -> Option<LetGo> {
        self.let_go
    }

    fn focus_again(&mut self) {
        focus(self);
        self.scroll.schedule(Reveal::Animate);
    }
}

impl operation::Focusable for State {
    fn is_focused(&self) -> bool {
        State::is_focused(self)
    }

    fn focus(&mut self) {
        State::focus(self);
    }

    fn unfocus(&mut self) {
        State::unfocus(self);
    }
}

impl operation::TextInput for State {
    fn text(&self) -> &str {
        if self.value.content().is_empty() {
            self.placeholder.content()
        } else {
            self.value.content()
        }
    }

    fn move_cursor_to_front(&mut self) {
        State::move_cursor_to_front(self);
    }

    fn move_cursor_to_end(&mut self) {
        State::move_cursor_to_end(self);
    }

    fn move_cursor_to(&mut self, position: usize) {
        State::move_cursor_to(self, position);
    }

    fn select_all(&mut self) {
        State::select_all(self);
    }

    fn select_range(&mut self, start: usize, end: usize) {
        State::select_range(self, start, end);
    }
}

/// The glyph edge of the text position `index`, in the line's
/// coordinates: where the letter before it ends, or where the first starts.
fn glyph_x(state: &State, index: usize) -> f32 {
    let text = state.value.raw();
    let Some(run) = text.buffer().layout_runs().next().filter(turns) else {
        return text
            .grapheme_position(0, index)
            .map_or(0.0, |position| position.x);
    };
    letters::edge(run.text, run.glyphs, byte_of(run.text, index))
}

/// Where a caret at the text position `index`, drawn there as `drawn` has
/// it, stands ([`glyph_x`]).
fn caret_x(state: &State, index: usize, drawn: Drawn) -> f32 {
    let run = state.value.raw().buffer().layout_runs().next();
    let Some(run) = run.filter(|_| drawn != Drawn::LetterBefore) else {
        return glyph_x(state, index);
    };
    let mut cursor = cosmic_text::Cursor::new(run.line_i, byte_of(run.text, index));
    cursor.drawn = drawn;
    letters::caret(run.text, run.glyphs, run.rtl, cursor)
}

/// The edge between two letters nearest to `at`, a point of the text: where a
/// click there puts the caret.
fn pointed_x(state: &State, value: &Value, at: Point) -> f32 {
    let hit = state.value.raw().buffer().hit(at.x, at.y);
    let hit = hit.unwrap_or_default();
    caret_x(state, index_of(&value.to_string(), hit.index), hit.drawn)
}

/// The caret as the text's layout has it; `None` while letters are marked.
fn caret_of(state: &State, value: &Value) -> Option<cosmic_text::Cursor> {
    let cursor::State::Index(index) = state.cursor.state(value) else {
        return None;
    };
    let mut caret = cosmic_text::Cursor::new(0, byte_of(&value.to_string(), index));
    caret.drawn = state.cursor.drawn();
    Some(caret)
}

/// Where a key that goes to an end of the text, laid out as `line`, has the
/// caret drawn: at that end of the line, which the side of the letter there
/// may not be ([`letters::row_end_drawn`]).
fn drawn_at_an_end(line: &paragraph::Plain<Paragraph>) -> Drawn {
    let run = line.raw().buffer().layout_runs().next();
    run.map_or(Drawn::LetterBefore, |run| {
        letters::row_end_drawn(run.rtl, run.glyphs)
    })
}

/// Marks what a drag to `at`, a point of the text, does that was `pressed`
/// there, or that grows what is marked from its base.
fn drag_to(state: &mut State, value: &Value, pressed: Option<cosmic_text::Cursor>, at: Point) {
    let content = value.to_string();
    let buffer = state.value.raw().buffer();
    let marked = match pressed {
        Some(from) => buffer.dragged(from, at.x, at.y),
        None => {
            let base = byte_of(&content, state.cursor.start(value));
            let base = cosmic_text::Cursor::new(0, base);
            buffer.grown((base, base), at.x, at.y).map(|to| (base, to))
        }
    };
    let Some((from, to)) = marked else { return };
    let (start, end) = (index_of(&content, from.index), index_of(&content, to.index));
    if start == end {
        state.cursor.put(end, to.drawn);
    } else {
        state.cursor.select_range(start, end);
    }
}

/// The stretches of the line, left and right edge, that the letters from
/// `start` up to `end` take: one, or several where words of both directions
/// stand between the two.
fn selected(state: &State, start: usize, end: usize) -> Vec<(f32, f32)> {
    let Some(run) = state.value.raw().buffer().layout_runs().next() else {
        return Vec::new();
    };
    if !turns(&run) {
        return vec![(glyph_x(state, start), glyph_x(state, end))];
    }
    let bytes = byte_of(run.text, start)..byte_of(run.text, end);
    letters::selected(run.text, run.glyphs, bytes)
}

/// Whether the line, or some of it, reads from the right (Arabic, Hebrew). iced's
/// `grapheme_position` has every letter start at its left edge, and the
/// letters follow each other as they are drawn: a caret stood on the wrong
/// side of its letter, and a selection's end left of its start, which drew
/// nothing.
fn turns(run: &LayoutRun<'_>) -> bool {
    letters::turns(run.rtl, run.glyphs)
}

/// The byte of `text` its letter (grapheme) `index` starts at; past the
/// last, its length.
fn byte_of(text: &str, index: usize) -> usize {
    text.grapheme_indices(true)
        .nth(index)
        .map_or(text.len(), |(byte, _)| byte)
}

/// How many letters (graphemes) of `text` start before its byte `byte`, which
/// may be one of the text it was a frame ago.
fn index_of(text: &str, byte: usize) -> usize {
    text.grapheme_indices(true)
        .take_while(|(at, _)| *at < byte)
        .count()
}

/// The point of the text at `x` across its box `bounds`, where its line is.
fn text_point(state: &State, bounds: Rectangle, x: f32) -> Point {
    Point::new(x + state.scroll.pixels(), bounds.height / 2.0)
}

/// The arrow key the other way: ← in a name read from the right goes
/// forward, as it points, in every field of the Mac and in this app's
/// fields of several lines.
fn mirrored(key: &keyboard::Key) -> Option<keyboard::Key> {
    let other = match key.as_ref() {
        keyboard::Key::Named(key::Named::ArrowLeft) => key::Named::ArrowRight,
        keyboard::Key::Named(key::Named::ArrowRight) => key::Named::ArrowLeft,
        _ => return None,
    };
    Some(keyboard::Key::Named(other))
}

/// The text's box.
fn text_bounds(layout: Layout<'_>) -> Rectangle {
    layout
        .children()
        .next()
        .map_or_else(|| layout.bounds(), |text| text.bounds())
}

/// What the field's scroll needs of its layout.
fn geometry(state: &State, layout: Layout<'_>) -> Geometry {
    Geometry {
        bounds: text_bounds(layout),
        text_width: state.value.raw().min_width(),
    }
}

/// `bringIntoView`: the text scrolls at once to show the caret at the
/// glyph edge `x`, and asks the view around it to show the bare caret at
/// once (`renderEditable.showOnScreen(rect: targetOffset.rect)`).
fn bring_into_view(state: &mut State, geometry: &Geometry, x: f32) {
    state.scroll.bring_into_view(geometry, x);
    let rect = caret_box(geometry.bounds, true);
    ask(state, rect, false);
}

/// A reveal whose frame has been drawn runs (`_scheduleShowCaretOnScreen`
/// after its frame): the text scrolls to the caret, and the view around it
/// is asked to show the caret (or the selection's line) with the field's
/// scroll padding over the animation; after a post-frame `bringIntoView`
/// (the menu's Cut and Paste), the bare caret at once as well.
fn flush_reveal(state: &mut State, layout: Layout<'_>, value: &Value) {
    let geometry = geometry(state, layout);
    let x = extent_x(state, value);
    let Some(reveal) = state.scroll.flush(&geometry, x) else {
        return;
    };
    let collapsed = state.cursor.selection(value).is_none();
    let line = caret_box(geometry.bounds, collapsed);
    ask(state, line.expand(show_on_screen::CARET_PADDING), true);
    if reveal == Reveal::Jump {
        ask(state, caret_box(geometry.bounds, true), false);
    }
}

/// The caret's rectangle down the text box `bounds` (a pixel above and
/// below the line), or the selection's line box; across, the box.
fn caret_box(bounds: Rectangle, caret: bool) -> Rectangle {
    if caret {
        bounds.expand(Padding {
            top: caret::OVERHANG,
            bottom: caret::OVERHANG,
            ..Padding::ZERO
        })
    } else {
        bounds
    }
}

/// Leaves `rect` for the scroll view around the field to show.
fn ask(state: &mut State, rect: Rectangle, animate: bool) {
    state.requests.push(Request { rect, animate });
    show_on_screen::ask();
}

/// The glyph edge of the selection's moving end (`selection.extent`).
fn extent_x(state: &State, value: &Value) -> f32 {
    caret_x(state, state.cursor.end(value), state.cursor.drawn())
}

fn replace_paragraph(
    renderer: &Renderer,
    state: &mut State,
    layout: Layout<'_>,
    value: &Value,
    font: Option<Font>,
    text_size: Option<Pixels>,
    line_height: text::LineHeight,
) {
    let font = font.unwrap_or_else(|| renderer.default_font());
    let text_size = text_size.unwrap_or_else(|| renderer.default_size());

    let text_bounds = layout.children().next().unwrap().bounds();

    state.value = paragraph::Plain::new(Text {
        font,
        line_height,
        content: value.to_string(),
        bounds: Size::new(f32::INFINITY, text_bounds.height),
        size: text_size,
        align_x: text::Alignment::Default,
        align_y: alignment::Vertical::Center,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::default(),
    });
}

/// What a paste puts in the field: the clipboard's text on one line, each
/// line or paragraph break in it a space, as the name it becomes is saved
/// (`name::without_breaks`), a tab a space too, and any other control
/// character dropped, as iced's field drops them. A pasted U+2029, no
/// control character, was kept and drawn as nothing: "Long name\u{2029}copy"
/// read "Long namecopy" in the field and was saved "Long name copy"; a
/// pasted line feed was dropped, "Long namecopy" saved as shown. A pasted
/// tab was dropped with the control characters, so "Lead\tvox" was saved
/// as "Leadvox", the two words joined.
fn pasted(content: &str) -> String {
    without_breaks(content)
        .chars()
        .filter_map(|c| match c {
            // Every other whitespace control character is a line break,
            // already a space.
            '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// `_kCursorBlinkHalfPeriod`, iced's `CURSOR_BLINK_INTERVAL_MILLIS`.
const CURSOR_BLINK_INTERVAL_MILLIS: u128 = 500;

/// Whether Home and End only scroll the text, the caret left where it is:
/// macOS bound them to `scrollToBeginningOfDocument:` and
/// `scrollToEndOfDocument:`, which `EditableText` took as
/// `ScrollToDocumentBoundaryIntent` (`bringIntoView` of the text's start or
/// end). Elsewhere Flutter moved the caret, as iced's field does.
const SCROLL_KEYS_ONLY_SCROLL: bool = cfg!(target_os = "macos");

/// What a scroll signal's `delta` scrolls the text by, if it is the
/// field's (`_pointerSignalEventDelta`): Flutter's scroll delta
/// (`pan_zoom::scroll_delta`: a line 40 px, a precise device's point a
/// pixel, macOS's swap under Shift undone) across, or down with Shift
/// (`pointerAxisModifiers`, a signal being a mouse's).
fn horizontal_scroll(delta: mouse::ScrollDelta, modifiers: keyboard::Modifiers) -> Option<f32> {
    let shift = modifiers.shift();
    let delta = pan_zoom::scroll_delta(delta, shift);
    let across = if shift { delta.y } else { delta.x };
    (across != 0.0).then_some(across)
}

/// The key a letter with ⌃ held (macOS's Emacs keys) does the work of, in
/// a field of one line: iced's `text_editor::convert_macos_shortcut`
/// (crate-private there), and ⌃P and ⌃N. ⇧ held with those that move the
/// caret marks the text, as with the key itself.
pub(super) fn convert_macos_shortcut(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
) -> Option<keyboard::Key> {
    let mark = control_held(modifiers)?;
    let key = match key.as_ref() {
        keyboard::Key::Character("b") => key::Named::ArrowLeft,
        keyboard::Key::Character("f") => key::Named::ArrowRight,
        keyboard::Key::Character("a") => key::Named::Home,
        keyboard::Key::Character("e") => key::Named::End,
        keyboard::Key::Character("p") => key::Named::ArrowUp,
        keyboard::Key::Character("n") => key::Named::ArrowDown,
        keyboard::Key::Character("h") if !mark => key::Named::Backspace,
        keyboard::Key::Character("d") if !mark => key::Named::Delete,
        _ => return None,
    };

    Some(keyboard::Key::Named(key))
}
