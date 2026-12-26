//! The multi-line field: iced_widget 0.14.2's `text_editor` (MIT), forked
//! for Flutter's macOS caret and right-click menu and for `SelectableText`
//! (see [the module docs](super)). Its keyboard, mouse, clipboard and
//! input-method handling, its key bindings, its layout and its scrolling
//! are iced's, for plain text (no highlighter, no custom key bindings).
//!
//! As iced's, it publishes what the user does as [`Action`]s, which the
//! owner performs on its [`Content`]. What it changes on the content
//! itself, as the cursor moves iced's own field does not report: the word a
//! right-click or a double click selects, the selection a ⇧-click grows
//! (macOS's `_expandSelection`), and the focus.
//!
//! Besides the caret and the menu, it differs from iced's editor where
//! Flutter's `TextField` did:
//! - its text wraps [`caret::MARGIN`] short of its width (`RenderEditable`
//!   kept that room for the caret), and breaks a word longer than a line
//!   inside it;
//! - a press of any button outside it takes its focus away
//!   (`TextFieldTapRegion`), not the primary button's only;
//! - a wheel event is its own only while its text overflows, and a
//!   trackpad's swipe drags the text with the fingers (in lines), first
//!   winning the gesture's arena from a scroll view around it; the
//!   momentum after reaches nothing (`pan_zoom`, see `TextEditor::wheel`);
//! - a drag held past the top or the bottom of its text keeps scrolling it,
//!   faster further out (`Autoscroll`), and a double or a triple click's
//!   drag goes on by words or lines, as a macOS text view's.
//!
//! [`TextEditor::read_only`] makes it `SelectableText`: the text can be
//! selected (click, drag, double and triple click, the keyboard) and copied,
//! not changed, and it shows no caret (`showCursor: false`). With no
//! [`on_action`](TextEditor::on_action) it moves its own cursor, as
//! `SelectableText` kept its own controller: it publishes nothing.

use std::cell::RefCell;
use std::fmt;
use std::ops;
use std::rc::Rc;
use std::sync::Arc;

use iced::advanced::clipboard::{self, Clipboard};
use iced::advanced::graphics::text::cosmic_text::{
    self, Affinity, Buffer, Drawn, LayoutLine, LineBox,
};
use iced::advanced::input_method::{self, InputMethod};
use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse;
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::text::editor::Editor as _;
use iced::advanced::text::highlighter::PlainText;
use iced::advanced::text::{self, LineHeight, Renderer as _, Text, Wrapping};
use iced::advanced::widget::{self, operation, Widget};
use iced::advanced::{overlay, Shell};
use iced::alignment;
use iced::keyboard;
use iced::time::{Duration, Instant};
use iced::widget::text_editor::{default, Binding, KeyPress, StyleFn};
pub use iced::widget::text_editor::{Status, Style};
use iced::window;
use iced::{
    Color, Element, Event, Font, Length, Padding, Pixels, Point, Rectangle, Renderer, Size, Theme,
    Vector,
};
use unicode_segmentation::UnicodeSegmentation;
use vocara_model::util::name::with_line_feeds;

pub use iced::widget::text_editor::{
    Action, Cursor, Edit, Line, LineEnding, Motion, Position, Selection,
};

use super::super::focus_ring::{typing, Typing};
use super::super::gesture::{pointer, Click};
use super::super::held_modifiers;
use super::super::keyboard_back::LetGo;
use super::super::pan_zoom::{self, Scroll, TOUCH_SLOP};
use super::show_on_screen::{self, Request};
use super::toolbar::{self, Item};
use super::undo::{self, History, Kind, Snapshot};
use super::{caret, DEFAULT_CARET};

/// `RendererEditor` of the app's renderer.
type RendererEditor = <Renderer as text::Renderer>::Editor;

/// A multi-line field over `content`.
pub fn text_editor<Message>(content: &Content) -> TextEditor<'_, Message> {
    TextEditor::new(content)
}

/// A multi-line text field (or, read-only, selectable text).
pub struct TextEditor<'a, Message> {
    id: Option<widget::Id>,
    content: &'a Content,
    placeholder: Option<text::Fragment<'a>>,
    font: Option<Font>,
    text_size: Option<Pixels>,
    line_height: LineHeight,
    width: Length,
    height: Length,
    min_height: f32,
    max_height: f32,
    padding: Padding,
    wrapping: Wrapping,
    style: StyleFn<'a, Theme>,
    on_edit: Option<Box<dyn Fn(Action) -> Message + 'a>>,
    read_only: bool,
    caret_color: Color,
    last_status: Option<Status>,
}

impl<'a, Message> TextEditor<'a, Message> {
    /// A field over `content`.
    pub fn new(content: &'a Content) -> Self {
        Self {
            id: None,
            content,
            placeholder: None,
            font: None,
            text_size: None,
            line_height: LineHeight::default(),
            width: Length::Fill,
            height: Length::Shrink,
            min_height: 0.0,
            max_height: f32::INFINITY,
            padding: Padding::new(5.0),
            // At words, and a word longer than the line inside it, as
            // `RenderEditable` broke one: iced's wraps at words only, and
            // a pasted URL ran on past the field and the dialog round it.
            wrapping: Wrapping::WordOrGlyph,
            style: Box::new(default),
            on_edit: None,
            read_only: false,
            caret_color: DEFAULT_CARET,
            last_status: None,
        }
    }

    /// Its id, to focus it and find it.
    pub fn id(mut self, id: impl Into<widget::Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// The text shown while it is empty.
    pub fn placeholder(mut self, placeholder: impl text::IntoFragment<'a>) -> Self {
        self.placeholder = Some(placeholder.into_fragment());
        self
    }

    /// Its width.
    pub fn width(mut self, width: impl Into<Pixels>) -> Self {
        self.width = Length::from(width.into());
        self
    }

    /// Its height.
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// The least height of its text, when it shrinks to it.
    pub fn min_height(mut self, min_height: impl Into<Pixels>) -> Self {
        self.min_height = min_height.into().0;
        self
    }

    /// The most height of its text, when it shrinks to it (iced lays the
    /// text out in this less the padding).
    pub fn max_height(mut self, max_height: impl Into<Pixels>) -> Self {
        self.max_height = max_height.into().0;
        self
    }

    /// What the user does in it, to perform on its content; without, it
    /// takes no input at all, unless it is read-only.
    pub fn on_action(mut self, on_edit: impl Fn(Action) -> Message + 'a) -> Self {
        self.on_edit = Some(Box::new(on_edit));
        self
    }

    /// Its font (the renderer's default otherwise).
    pub fn font(mut self, font: impl Into<Font>) -> Self {
        self.font = Some(font.into());
        self
    }

    /// Its text size.
    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.text_size = Some(size.into());
        self
    }

    /// Its line height.
    pub fn line_height(mut self, line_height: impl Into<LineHeight>) -> Self {
        self.line_height = line_height.into();
        self
    }

    /// Its padding: where its text sits inside it.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// How its text wraps.
    pub fn wrapping(mut self, wrapping: Wrapping) -> Self {
        self.wrapping = wrapping;
        self
    }

    /// Selectable but not editable, with no caret (`SelectableText`): it
    /// publishes the actions that move the cursor or select (or, with no
    /// `on_action`, performs them on its content itself), and copies.
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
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

    /// Whether it takes no input: not editable, not selectable.
    fn is_disabled(&self) -> bool {
        self.on_edit.is_none() && !self.read_only
    }

    /// The caret's rectangle down the text (a pixel above and below its
    /// line), or the line box of the selection's moving end; across, the
    /// text box: in layout coordinates, what the view around is asked to
    /// show.
    /// `None` while the caret's line is not laid out ([`selection`]).
    fn caret_line(&self, layout: Layout<'_>, renderer: &Renderer) -> Option<Rectangle> {
        let text_bounds = layout.bounds().shrink(self.padding);
        let line = self.line_height_px(renderer);
        let internal = self.content.0.borrow();
        let (top, height) = match selection(&internal.editor)? {
            Selection::Caret(position) => {
                (position.y - caret::OVERHANG, line + 2.0 * caret::OVERHANG)
            }
            // The moving end's own line, not the highlight's: iced's leaves
            // out a line the selection covers none of, so a selection
            // ending at a line's start was shown by the line above, and
            // one of line breaks alone by the field's first line.
            Selection::Range(_) => caret_box(&internal.editor).unwrap_or((0.0, line)),
        };
        Some(Rectangle {
            y: text_bounds.y + top,
            height,
            ..text_bounds
        })
    }

    /// Scrolls a short field's text (one that grows to a few lines, then
    /// scrolls: a form's Summary, a note) as its focus changed: back to
    /// its start once it lost the focus, as a one-line field's goes back
    /// (and an AppKit text field no longer edited shows its text from the
    /// top); to its caret once it took the focus from elsewhere, so the
    /// caret it kept shows. Left where it was, a two-line Summary typed to
    /// its end went on showing its last lines in a form the user had left.
    /// A field as tall as its place (the lyrics' editor) keeps its scroll,
    /// as a text view does. Whether it scrolled.
    fn refit(&self, refit: Refit, focused: bool, layout: Layout<'_>, renderer: &Renderer) -> bool {
        if !self.max_height.is_finite() {
            return false;
        }
        let line = self.line_height_px(renderer);
        let lines = match refit {
            Refit::Start if !focused => {
                let internal = self.content.0.borrow();
                let editor = &internal.editor;
                if starts_in_view(editor) {
                    return false;
                }
                let buffer = editor.buffer();
                let scroll = buffer.scroll();
                let above = height_of(
                    buffer,
                    &buffer.lines[..scroll.line.min(buffer.lines.len())],
                    line,
                ) + scroll.vertical;
                // A line more than the way up: cosmic-text stops at the top.
                -((above / buffer.metrics().line_height).ceil() as i32 + 1)
            }
            Refit::Caret if focused => {
                let text_bounds = layout.bounds().shrink(self.padding);
                let Some(caret) = self.caret_line(layout, renderer) else {
                    return false;
                };
                let pitch = self
                    .content
                    .0
                    .borrow()
                    .editor
                    .buffer()
                    .metrics()
                    .line_height;
                // The caret's line, less the pixel `caret_line` takes
                // round it.
                let top = caret.y - text_bounds.y + caret::OVERHANG;
                let bottom = caret.y + caret.height - text_bounds.y - caret::OVERHANG;
                if top < -0.5 {
                    (top / pitch).floor() as i32
                } else if bottom > text_bounds.height + 0.5 {
                    ((bottom - text_bounds.height) / pitch).ceil() as i32
                } else {
                    0
                }
            }
            _ => 0,
        };
        if lines == 0 {
            return false;
        }
        self.content
            .0
            .borrow_mut()
            .editor
            .perform(Action::Scroll { lines });
        true
    }

    /// Lays `content`'s text out to its caret as the field lays out its
    /// own (its text box, face, size, line height and wrapping), as
    /// cosmic-text lays out a cursor an action moved at the next layout
    /// (the caret's line shaped, the text scrolled to show it): for a caret
    /// moved on the field's content between layouts, or for a copy of its
    /// text to act on as the field would.
    fn lay_out_to_caret(&self, content: &Content, renderer: &Renderer) {
        let bounds = self.content.0.borrow().editor.bounds();
        let mut internal = content.0.borrow_mut();
        internal.editor.update(
            bounds,
            self.font.unwrap_or_else(|| renderer.default_font()),
            self.text_size.unwrap_or_else(|| renderer.default_size()),
            self.line_height,
            self.wrapping,
            &mut PlainText,
        );
    }

    /// A line's height: SkParagraph's, a whole pixel
    /// (`crate::ui::core::text::line_box`; `preferredLineHeight`, which
    /// `RenderEditable` sized its lines and caret by).
    fn line_height_px(&self, renderer: &Renderer) -> f32 {
        crate::ui::core::text::line_box(
            self.font.unwrap_or_else(|| renderer.default_font()),
            self.text_size.unwrap_or_else(|| renderer.default_size()).0,
            self.line_height,
        )
        .height
    }

    /// A wheel event as Flutter's multi-line field took it (`pan_zoom`),
    /// its `Scrollable` a vertical one that could drag, and take a
    /// scroll signal, only while its text overflowed (`setCanDrag`,
    /// `shouldAcceptUserOffset`); whether it is done with the event (iced's
    /// handling below takes the rest: a signal, scrolled by as far as the
    /// app's scroll views go, in whole lines). `over`: the pointer is over it.
    ///
    /// - A swipe that starts on it enters the gesture's arena, as a
    ///   single-line field's does (`input::scroll`); won, each move scrolls
    ///   the text by the pan, in the whole lines iced's editor scrolls by
    ///   (the rest carried to the next). It does not fling when the
    ///   fingers lift, where Flutter's did: iced's editor scrolls by lines.
    /// - The momentum after reaches nothing.
    /// - An inertia cancel (a finger touching the trackpad during macOS's
    ///   momentum) has nothing to stop here, the text never moving on its
    ///   own; a view around it stops.
    /// - With nothing to scroll it takes no wheel event: the view around
    ///   it, if any, has them. At its text's end the way a signal goes, or a
    ///   swipe starts out, it has nothing to scroll: a wheel over a field
    ///   whose text overflowed stopped the page there for good.
    fn wheel(
        &self,
        delta: mouse::ScrollDelta,
        over: bool,
        state: &mut State,
        renderer: &Renderer,
        sink: Sink<'_, Message>,
        shell: &mut Shell<'_, Message>,
    ) -> bool {
        // Whether it has lines out of view: the editor's measure counts
        // only the lines in view, so a field scrolled to its top read as
        // fitting and the wheel scrolled the page instead.
        let line = self.line_height_px(renderer);
        let (overflows, up, down) = {
            let internal = self.content.0.borrow();
            let editor = &internal.editor;
            let laid = editor.bounds().height;
            (
                laid < i32::MAX as f32 && overflows(editor, line, laid),
                !starts_in_view(editor),
                !ends_in_view(editor, line, laid),
            )
        };
        // Whether the text scrolls `by` pixels down, or up under 0.
        let scrolls = |by: f32| by > 0.0 && down || by < 0.0 && up;
        match pan_zoom::current() {
            Scroll::Signal => !(overflows && scrolls(pan_zoom::scroll_delta(delta, false).y)),
            Scroll::Start { gesture, time } => {
                if overflows && over {
                    state.pan = Some(Pan {
                        gesture,
                        pan: 0.0,
                        entry: pan_zoom::enter(gesture, time),
                        won: None,
                    });
                    shell.capture_event();
                }
                true
            }
            Scroll::Update { gesture, delta, .. } => {
                let Some(pan) = state.pan.as_mut().filter(|pan| pan.gesture == gesture) else {
                    return true;
                };
                pan.pan += delta.y;
                let mut moves = true;
                if pan.won.is_none() {
                    pan.won = pan.entry.standing();
                    if pan.won.is_none() && pan.pan.abs() > TOUCH_SLOP as f32 && scrolls(-delta.y) {
                        pan.won = Some(pan.entry.accept());
                        moves = false;
                    }
                }
                match pan.won {
                    Some(false) => {}
                    Some(true) if moves => {
                        // `applyUserOffset(dy)`, in lines.
                        let lines = -delta.y / line + state.partial_scroll;
                        state.partial_scroll = lines.fract();
                        if lines.trunc() != 0.0 {
                            sink.act(
                                Action::Scroll {
                                    lines: lines as i32,
                                },
                                shell,
                            );
                        }
                        shell.capture_event();
                    }
                    _ => shell.capture_event(),
                }
                true
            }
            Scroll::End { gesture } => {
                if state
                    .pan
                    .take_if(|pan| pan.gesture == gesture)
                    .is_some_and(|pan| pan.won != Some(false))
                {
                    shell.capture_event();
                }
                true
            }
            Scroll::Nothing { .. } => true,
            // An inertia cancel stopped what moved its `Scrollable`: here
            // nothing does (no fling, no animated scroll). A view around it
            // stops its own.
            Scroll::InertiaCancel => true,
        }
    }

    fn input_method<'b>(
        &self,
        state: &'b State,
        renderer: &Renderer,
        layout: Layout<'_>,
    ) -> InputMethod<&'b str> {
        let Some(Focus {
            is_window_focused: true,
            ..
        }) = &state.focus
        else {
            return InputMethod::Disabled;
        };
        if self.read_only {
            return InputMethod::Disabled;
        }

        let bounds = layout.bounds();
        let internal = self.content.0.borrow_mut();

        let text_bounds = bounds.shrink(self.padding);
        let translation = text_bounds.position() - Point::ORIGIN;

        let cursor = match selection(&internal.editor) {
            Some(Selection::Caret(position)) => position,
            Some(Selection::Range(ranges)) => {
                ranges.first().cloned().unwrap_or_default().position()
            }
            None => Point::ORIGIN,
        };

        let position = cursor + translation;

        InputMethod::Enabled {
            cursor: Rectangle::new(position, Size::new(1.0, self.line_height_px(renderer))),
            purpose: input_method::Purpose::Normal,
            preedit: state.preedit.as_ref().map(input_method::Preedit::as_ref),
        }
    }

    /// Selects the word of the text at `text_position` (a point in the
    /// text's box) on the content itself ([`word_at`]): whether there was
    /// one, not past the end of the text.
    fn select_word(&self, text_position: Point) -> bool {
        let mut internal = self.content.0.borrow_mut();
        let hit = internal
            .editor
            .buffer()
            .hit(text_position.x, text_position.y);
        let Some((start, end)) = hit.and_then(|hit| word_at_hit(&internal.editor, hit)) else {
            return false;
        };
        internal.editor.move_to(Cursor {
            position: end,
            selection: Some(start),
        });
        true
    }

    /// A ⇧-click (or a ⇧-drag's move) at `text_position` (a point in the
    /// text's box) on the content itself, as macOS's `_expandSelection`
    /// took it: the end of the selection (or the caret) nearer the click
    /// goes there, so the selection only grows, never turning round; an
    /// unfocused field's grows from the start of the text. It grows `by`
    /// the click that made the selection: a word's or a line's way at a
    /// time after a double or a triple click, the end going to the far
    /// edge of the word or line clicked. `pivot`, a ⇧-drag's, is the
    /// selection its ⇧-click grew, as the drag goes on growing it.
    /// Past the edge of a word that reads the other way than its row, it
    /// goes where a drag from the caret, or from in the selection, does
    /// ([`Buffer::dragged`], [`Buffer::grown`]).
    /// The selection it grew (its ends, in text order), when there is
    /// one: a click on the caret is a click.
    fn expand_selection(
        &self,
        text_position: Point,
        focused: bool,
        by: Granularity,
        pivot: Option<(Position, Position)>,
    ) -> Option<(Position, Position)> {
        let mut internal = self.content.0.borrow_mut();
        let pivot = pivot.unwrap_or_else(|| {
            if focused {
                // The selection's ends as drawn: after a triple click the
                // cursor is where the line was clicked, and a ⇧-click
                // dropped the start of the line.
                selection_bounds(&internal.editor).unwrap_or_else(|| {
                    let caret = internal.editor.cursor().position;
                    (caret, caret)
                })
            } else {
                let start = Position { line: 0, column: 0 };
                (start, start)
            }
        });
        let buffer = internal.editor.buffer();
        let Point { x, y } = text_position;
        let position = |at: cosmic_text::Cursor| Position {
            line: at.line,
            column: at.index,
        };
        let at = |end: Position| cosmic_text::Cursor::new(end.line, end.column);
        if pivot.0 == pivot.1 && by == Granularity::Character {
            let caret = if focused {
                internal.editor.caret()
            } else {
                at(pivot.0)
            };
            let (base, tapped) = buffer.dragged(caret, x, y)?;
            let (base, tapped) = (position(base), position(tapped));
            if base == tapped {
                return None;
            }
            internal.editor.move_to(Cursor {
                position: tapped,
                selection: Some(base),
            });
            internal.editor.press(caret);
            return Some(pivot);
        }
        let hit = buffer.hit(x, y)?;
        let hit = if hit.drawn == Drawn::RowEnd || by == Granularity::Character {
            buffer.grown((at(pivot.0), at(pivot.1)), x, y)?
        } else {
            hit
        };
        // By words, a place after a letter in a row with words that read the
        // other way is that letter's: the next one may be far from it.
        let upstream = hit.affinity.before() && buffer.is_mixed_at(hit);
        let tapped = position(hit);
        let (base, extent) = pivot;
        // Offsets into the text, each line break one.
        let offset = |position: Position| -> usize {
            (0..position.line)
                .map(|i| internal.editor.line(i).map_or(0, |line| line.text.len()) + 1)
                .sum::<usize>()
                + position.column
        };
        let to = offset(tapped);
        let base = if to.abs_diff(offset(base)) < to.abs_diff(offset(extent)) {
            extent
        } else {
            base
        };
        // The edge of the word or line clicked away from the base.
        let forward = to >= offset(base);
        let text = |line: usize| {
            internal
                .editor
                .line(line)
                .map_or_else(String::new, |line| line.text.into_owned())
        };
        let tapped = match by {
            Granularity::Character => tapped,
            Granularity::Word => {
                let lines: Vec<String> = (0..internal.editor.line_count()).map(text).collect();
                match word_at(&lines, hit.line, hit.index, upstream) {
                    Some((start, end)) => {
                        if forward {
                            end
                        } else {
                            start
                        }
                    }
                    // Past the end of the text: its end.
                    None => tapped,
                }
            }
            Granularity::Line => Position {
                line: tapped.line,
                column: if forward { text(tapped.line).len() } else { 0 },
            },
        };
        if base == tapped {
            return None;
        }
        internal.editor.move_to(Cursor {
            position: tapped,
            selection: Some(base),
        });
        Some(pivot)
    }

    /// The line of the text at `text_position` (a point in the text's
    /// box), whole, as a triple click there selects it (iced's
    /// `SelectLine`, the cursor's line).
    fn line_at(&self, text_position: Point) -> Option<(Position, Position)> {
        let internal = self.content.0.borrow();
        let hit = internal
            .editor
            .buffer()
            .hit(text_position.x, text_position.y)?;
        let end = internal
            .editor
            .line(hit.line)
            .map_or(0, |line| line.text.len());
        Some((
            Position {
                line: hit.line,
                column: 0,
            },
            Position {
                line: hit.line,
                column: end,
            },
        ))
    }

    /// A drag's move to `position` (a point in the text box, `height`
    /// tall, or past it), onto the nearest line wholly in view as a click
    /// is ([`onto_lines_in_view`]), or past the start or the end of the
    /// text in view to that end: the selection's end goes there, by
    /// characters, or by words or lines from the selection a ⇧-click grew
    /// or a double or a triple click made. Past the top, cosmic-text put
    /// it at the start of the first line's paragraph, out of view.
    fn drag(
        &self,
        state: &mut State,
        position: Point,
        height: f32,
        renderer: &Renderer,
        sink: Sink<'_, Message>,
        shell: &mut Shell<'_, Message>,
    ) {
        let position = onto_lines_in_view(
            &self.content.0.borrow().editor,
            position,
            height,
            self.line_height_px(renderer),
            true,
        );
        match state.pivot {
            Some(pivot) if state.granularity != Granularity::Character => {
                let _ = self.expand_selection(position, true, state.granularity, Some(pivot));
                // Laid out again, so the field scrolls to the end it
                // moved, as a character drag's does through its owner: it
                // stayed put until some later layout scrolled it on its
                // own.
                shell.invalidate_layout();
                shell.request_redraw();
            }
            _ => state.act(self.content, Action::Drag(position), sink, shell),
        }
    }

    /// A frame at `now` while a drag is held past the top or the bottom of
    /// the text ([`Autoscroll`]): when it is due, the text scrolls by the
    /// lines the pointer lies past the edge (what is short of a line
    /// carried on, a page less a line at most, as a wheel's notch), and
    /// the selection's end goes to the line at the edge, under the
    /// pointer. Scrolled here, on the content, and laid out at once, so
    /// the end lands on the lines now in view: an owner performed a
    /// published scroll only with the drag, which hit the lines in view
    /// before it. Then the next is asked for.
    ///
    /// Held past the end of the text it would scroll toward (its start in
    /// view, above; its end, below), it stops until the pointer moves
    /// again: it went on scrolling by nothing, with a drag and a layout
    /// every 50 ms, until the release.
    fn autoscroll(
        &self,
        state: &mut State,
        layout: Layout<'_>,
        renderer: &Renderer,
        now: Instant,
        sink: Sink<'_, Message>,
        shell: &mut Shell<'_, Message>,
    ) {
        if state.drag_click.is_none() {
            state.autoscroll = None;
        }
        let Some(mut held) = state.autoscroll else {
            return;
        };
        if now >= held.due {
            let height = layout.bounds().shrink(self.padding).height;
            let line = self.line_height_px(renderer);
            let past = Autoscroll::past(held.at.y, height).unwrap_or(0.0);
            let at_the_end = {
                let editor = &self.content.0.borrow().editor;
                if past < 0.0 {
                    starts_in_view(editor)
                } else {
                    ends_in_view(editor, line, height)
                }
            };
            if at_the_end {
                state.autoscroll = None;
                return;
            }
            let most = ((height / line).floor() - 1.0).max(1.0);
            let lines = (past / line + held.partial).clamp(-most, most);
            held.partial = lines.fract();
            if lines.trunc() != 0.0 {
                self.content.0.borrow_mut().editor.perform(Action::Scroll {
                    lines: lines as i32,
                });
                self.lay_out_to_caret(self.content, renderer);
                self.drag(state, held.at, height, renderer, sink, shell);
                shell.invalidate_layout();
            }
            held.due = now + Autoscroll::PERIOD;
        }
        state.autoscroll = Some(held);
        shell.request_redraw_at(held.due);
    }

    /// A right-click came up at `position`, pressed there:
    /// `TextSelectionGestureDetectorBuilder.onSecondaryTap` on macOS.
    fn secondary_tap(
        &self,
        state: &mut State,
        bounds: Rectangle,
        position: Point,
        clipboard: &mut dyn Clipboard,
    ) {
        let text_position = position
            - (bounds.position() - Point::ORIGIN)
            - Vector::new(self.padding.left, self.padding.top);
        let mut internal = self.content.0.borrow_mut();
        let hit = internal
            .editor
            .buffer()
            .hit(text_position.x, text_position.y);
        if let Some(hit) = hit {
            let cursor = internal.editor.cursor();
            let at = (hit.line, hit.index);
            let caret = (cursor.position.line, cursor.position.column);
            // `_lastSecondaryTapWasOnSelection`: the position within the
            // selection, its ends included. A word or line selection (a
            // double or triple click) reports where it was clicked, not its
            // ends, so the selection as drawn counts too.
            let on_selection = match cursor.selection {
                None => at == caret,
                Some(base) => {
                    let base = (base.line, base.column);
                    base.min(caret) <= at && at <= base.max(caret)
                }
            } || match selection(&internal.editor) {
                Some(Selection::Range(ranges)) => {
                    ranges.iter().any(|range| range.contains(text_position))
                }
                Some(Selection::Caret(_)) | None => false,
            };
            if !on_selection || state.focus.is_none() {
                match word_at_hit(&internal.editor, hit) {
                    // Past the end of the text: the caret at the end, no
                    // selection left.
                    None => internal.editor.perform(Action::Move(Motion::DocumentEnd)),
                    Some((start, end)) => internal.editor.move_to(Cursor {
                        position: end,
                        selection: Some(start),
                    }),
                }
            }
        }
        drop(internal);
        if state.focus.is_none() {
            state.focus = Some(Focus::now());
        }
        state.toolbar = Some(toolbar::State::new(
            position,
            !self.read_only && toolbar::clipboard_has_text(clipboard),
        ));
    }
}

/// How a selection made with the pointer grows (macOS's selection
/// granularity): by characters after a click, by words after a double
/// click, by lines after a triple click.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Granularity {
    #[default]
    Character,
    Word,
    Line,
}

/// A click at `position` in the text box (`height` tall, its lines `line`
/// tall) of `editor`, moved off the box's padding onto the nearest line
/// wholly in view, at its x, as a macOS text view takes a click there:
/// cosmic-text put a click above the first line in view at the start of
/// that line's paragraph, out of view above, and one below the last on the
/// line under it, out of view too.
///
/// Below the text, only in a field with text out of view below
/// ([`ends_in_view`]): in one that shows the end of its text (all of it,
/// or scrolled to its end), a click below it goes to the end of the text
/// wherever it lands, in the box or in its padding. Moved onto the last
/// line, a click in the padding of a short note's tall box went near that
/// line's start, and one just above it to the end of the text; and a drag
/// held below a long note never reached the end of its last line, where a
/// short note's did.
/// Above the text, in any field: one in the top padding of a field that
/// shows all of its text went to the start of the text. A drag (`dragged`)
/// is the exception, as macOS's fields take one: past the top of a field
/// scrolled to its top, it goes to the start of the text, so a drag held
/// above one selects up to there.
fn onto_lines_in_view(
    editor: &RendererEditor,
    position: Point,
    height: f32,
    line: f32,
    dragged: bool,
) -> Point {
    let (above, below) = (position.y < 0.0, position.y >= height);
    if !(above || below)
        || (below && ends_in_view(editor, line, height))
        || (above && dragged && starts_in_view(editor))
    {
        return position;
    }
    let in_view: Vec<(f32, f32)> = editor
        .buffer()
        .layout_runs()
        .map(|run| (run.line_top, run.line_height))
        .filter(|&(top, tall)| top >= -0.5 && top + tall <= height + 0.5)
        .collect();
    let line = if position.y < 0.0 {
        in_view.first()
    } else {
        in_view.last()
    };
    match line {
        Some(&(top, tall)) => Point::new(position.x, top + tall / 2.0),
        None => position,
    }
}

/// The word of `editor` a press on its text at `hit` takes ([`word_at`]):
/// `None` past the end of the text.
fn word_at_hit(editor: &RendererEditor, hit: cosmic_text::Cursor) -> Option<(Position, Position)> {
    let lines: Vec<String> = (0..editor.line_count())
        .map(|i| {
            editor
                .line(i)
                .map(|l| l.text.into_owned())
                .unwrap_or_default()
        })
        .collect();
    word_at(
        &lines,
        hit.line,
        hit.index,
        hit.affinity == Affinity::Before,
    )
}

/// `RenderEditable.getWordAtOffset` on macOS over `lines`, for the text
/// position `index` (a byte) on `line`, `upstream` when it lies after the
/// glyph left of it: past the end of the text, `None` (the caret at the
/// end); otherwise the word (UAX #29, as ICU's word boundaries) holding the
/// character at the position (before it, when upstream), a line break
/// being one.
pub(super) fn word_at(
    lines: &[String],
    line: usize,
    index: usize,
    upstream: bool,
) -> Option<(Position, Position)> {
    let at = |line, column| Position { line, column };
    let last = lines.len().saturating_sub(1);
    let text = lines.get(line)?;
    let index = index.min(text.len());
    if line >= last && index >= text.len() {
        return None;
    }
    // The character the position stands for.
    let (line, character) = if upstream {
        match text[..index].grapheme_indices(true).next_back() {
            Some((byte, _)) => (line, Some(byte)),
            // Upstream of a line's start: the line break before it.
            None if line > 0 => (line - 1, None),
            None => (line, Some(0)),
        }
    } else if index >= text.len() {
        (line, None)
    } else {
        (line, Some(index))
    };
    let text = &lines[line];
    Some(match character {
        // A line break: one word of its own.
        None => (at(line, text.len()), at(line + 1, 0)),
        Some(byte) => {
            let word = super::word_around(text, byte);
            (at(line, word.start), at(line, word.end))
        }
    })
}

/// The box of the visual line `line` of `buffer`: SkParagraph's, as the
/// buffer laid it out and draws it (`crate::ui::core::text`).
fn line_box(buffer: &Buffer, line: &LayoutLine) -> LineBox {
    line.line_box(buffer.metrics().line_height, buffer.is_empty_paragraph())
}

/// The right end of the letters of the visual line of `editor` its caret
/// lies on: its width, or, on a line read from the right, the right end of
/// what the text wraps in. 0 where the line is not laid out, and has no
/// caret.
fn caret_line_end(editor: &RendererEditor) -> f32 {
    editor
        .buffer()
        .lines
        .get(editor.cursor().position.line)
        .and_then(cosmic_text::BufferLine::layout_opt)
        .and_then(|layout| layout.get(editor.caret_row()))
        .map_or(0.0, |line| {
            let ends = line.glyphs.iter().map(|glyph| glyph.x + glyph.w);
            ends.fold(line.w, f32::max)
        })
}

/// The top (from the text box's) and the height of the visual line of
/// `editor` that its caret, or its selection's moving end, lies on, where
/// the buffer lays it out, as [`selection`] puts iced's lines: `None` when
/// its line is not laid out.
fn caret_box(editor: &RendererEditor) -> Option<(f32, f32)> {
    let buffer = editor.buffer();
    let line = editor.cursor().position.line;
    let layout = buffer.lines.get(line)?.layout_opt()?;
    let visual = editor.caret_row();
    let at = layout.get(visual)?;
    let tall =
        |lines: &[LayoutLine]| -> f32 { lines.iter().map(|v| line_box(buffer, v).height).sum() };
    // The lines from the scroll's line to it (back to it, above the
    // scroll), a line not laid out counting none, as iced counts it.
    let laid_out = |lines: &[cosmic_text::BufferLine]| -> f32 {
        lines
            .iter()
            .filter_map(cosmic_text::BufferLine::layout_opt)
            .map(|layout| tall(layout))
            .sum()
    };
    let scroll = buffer.scroll();
    let from = scroll.line.min(buffer.lines.len());
    let above = if line >= from {
        laid_out(&buffer.lines[from..line])
    } else {
        -laid_out(&buffer.lines[line..from])
    };
    Some((
        above + tall(&layout[..visual]) - scroll.vertical,
        line_box(buffer, at).height,
    ))
}

/// The ends of `editor`'s selection in text order, as cosmic-text's
/// `selection_bounds` has them; `None` with none. iced's cursor gives a
/// line or a word selection (a triple click's, iced's `SelectWord`) by
/// where it was made, not by the lines or the words it covers, and iced's
/// editor does not hand out cosmic-text's own: the kind is told by the
/// text the selection copies.
fn selection_bounds(editor: &RendererEditor) -> Option<(Position, Position)> {
    let cursor = editor.cursor();
    let base = cursor.selection?;
    let key = |p: Position| (p.line, p.column);
    let (start, end) = if key(base) <= key(cursor.position) {
        (base, cursor.position)
    } else {
        (cursor.position, base)
    };
    let text = |line: usize| -> String {
        editor
            .line(line)
            .map(|l| l.text.into_owned())
            .unwrap_or_default()
    };
    let (first, last) = (text(start.line), text(end.line));
    // What cosmic-text copies between `from` and `to`.
    let copied = |from: Position, to: Position| -> String {
        if from.line == to.line {
            return first
                .get(from.column..to.column)
                .unwrap_or_default()
                .to_string();
        }
        let mut copied = first.get(from.column..).unwrap_or_default().to_string();
        for line in from.line + 1..to.line {
            copied.push('\n');
            copied.push_str(&text(line));
        }
        copied.push('\n');
        copied.push_str(last.get(..to.column).unwrap_or_default());
        copied
    };
    let at = |line, column| Position { line, column };
    // A line selection covers its lines whole; a word selection, the words
    // its ends are in.
    let lines = (at(start.line, 0), at(end.line, last.len()));
    let words = (
        at(
            start.line,
            first
                .unicode_word_indices()
                .rev()
                .map(|(i, _)| i)
                .find(|&i| i < start.column)
                .unwrap_or(0),
        ),
        at(
            end.line,
            last.unicode_word_indices()
                .map(|(i, word)| i + word.len())
                .find(|&i| i > end.column)
                .unwrap_or(last.len()),
        ),
    );
    let selected = editor.copy().unwrap_or_default();
    [(start, end), lines, words]
        .into_iter()
        .find(|&(from, to)| copied(from, to) == selected)
        .or(Some((start, end)))
}

/// Whether `editor` has text out of a box `height` tall: scrolled, or its
/// lines (a line not laid out counting `line` tall) taller than the box
/// (`_hasVisualOverflow`).
fn overflows(editor: &RendererEditor, line: f32, height: f32) -> bool {
    let buffer = editor.buffer();
    let scroll = buffer.scroll();
    let laid_out = height_of(buffer, &buffer.lines, line);
    scroll.line > 0 || scroll.vertical != 0.0 || laid_out > height + 0.01
}

/// How tall `lines` of `buffer` are laid out, a line not laid out
/// counting `line` tall.
fn height_of(buffer: &Buffer, lines: &[cosmic_text::BufferLine], line: f32) -> f32 {
    lines
        .iter()
        .map(|text_line| {
            text_line.layout_opt().map_or(line, |layout| {
                layout
                    .iter()
                    .map(|visual| line_box(buffer, visual).height)
                    .sum()
            })
        })
        .sum()
}

/// Whether the start of `editor`'s text is in view: it is scrolled to its
/// top.
fn starts_in_view(editor: &RendererEditor) -> bool {
    let scroll = editor.buffer().scroll();
    scroll.line == 0 && scroll.vertical <= 0.0
}

/// Whether the end of `editor`'s text is in view in a box `height` tall:
/// its last line ends at the box's bottom or above it (a line not laid out
/// counting `line` tall), scrolled to its end or showing all of it.
fn ends_in_view(editor: &RendererEditor, line: f32, height: f32) -> bool {
    let buffer = editor.buffer();
    let scroll = buffer.scroll();
    let from = scroll.line.min(buffer.lines.len());
    height_of(buffer, &buffer.lines[from..], line) - scroll.vertical <= height + 0.5
}

/// `editor`'s selection (or caret) with its lines where the buffer lays
/// them out. iced puts the `k`th visual line from the scroll `k` line
/// heights down, unrounded, and makes it a line height tall; the buffer
/// puts it below the whole-pixel heights of the lines above it, as tall as
/// its own (SkParagraph's lines: `crate::ui::core::text`).
///
/// `None` for a caret on a line not laid out: cosmic-text lays out the
/// lines in view and the line a cursor moves to, at the field's next
/// layout, and iced's editor panics asked for a caret on a line it has not
/// ("Line layout should be cached"). The field does without the caret
/// until then. A range it draws whatever is laid out (a line not laid out
/// has no part of it): held to the same rule, a selection whose moving end
/// was scrolled out of view lost its whole highlight once the lines were
/// shaped afresh (a face loaded), though copy and cut still took it.
fn selection(editor: &RendererEditor) -> Option<Selection> {
    let buffer = editor.buffer();
    let cursor = editor.cursor();
    // iced draws a range whenever cosmic-text holds a selection, even an
    // empty one, and a caret only when it holds none.
    if cursor.selection.is_none() {
        buffer.lines.get(cursor.position.line)?.layout_opt()?;
    }
    let pitch = buffer.metrics().line_height;
    let selection = editor.selection();
    if pitch <= 0.0 {
        return Some(selection);
    }
    let scroll = buffer.scroll();
    // The heights of the visual lines laid out from the scroll's line on,
    // and of those before it (a line not laid out has none, as iced counts
    // it).
    let heights = |lines: &[cosmic_text::BufferLine]| -> Vec<f32> {
        lines
            .iter()
            .flat_map(|text_line| {
                text_line
                    .layout_opt()
                    .map(Vec::as_slice)
                    .unwrap_or_default()
            })
            .map(|visual| line_box(buffer, visual).height)
            .collect()
    };
    let split = scroll.line.min(buffer.lines.len());
    let (above, below) = (
        heights(&buffer.lines[..split]),
        heights(&buffer.lines[split..]),
    );
    // The top (from the scroll) and height of the visual line iced put
    // at `y`.
    let visual = |y: f32| -> Option<(f32, f32)> {
        let k = ((y + scroll.vertical) / pitch).round() as i64;
        let (top, height) = if k >= 0 {
            let k = usize::try_from(k).ok()?;
            (
                below[..k.min(below.len())].iter().sum::<f32>(),
                *below.get(k)?,
            )
        } else {
            let index = above.len().checked_sub(usize::try_from(-k).ok()?)?;
            (-above[index..].iter().sum::<f32>(), above[index])
        };
        Some((top - scroll.vertical, height))
    };
    Some(match selection {
        Selection::Caret(position) => match visual(position.y) {
            Some((top, _)) => Selection::Caret(Point::new(position.x, top)),
            None => Selection::Caret(position),
        },
        Selection::Range(ranges) => Selection::Range(
            ranges
                .into_iter()
                .map(|range| match visual(range.y) {
                    Some((top, height)) => Rectangle {
                        y: top,
                        height,
                        ..range
                    },
                    None => range,
                })
                .collect(),
        ),
    })
}

/// The text of a [`TextEditor`]: iced's `text_editor::Content`, over the
/// app's renderer.
pub struct Content(RefCell<Internal>);

struct Internal {
    editor: RendererEditor,
}

impl Content {
    /// An empty content.
    pub fn new() -> Self {
        Self::with_text("")
    }

    /// A content holding `text`.
    pub fn with_text(text: &str) -> Self {
        Self(RefCell::new(Internal {
            editor: RendererEditor::with_text(text),
        }))
    }

    /// Performs `action` on it.
    pub fn perform(&mut self, action: Action) {
        let internal = self.0.get_mut();

        internal.editor.perform(action);
    }

    /// Moves its cursor (and selection) to `cursor`.
    pub fn move_to(&mut self, cursor: Cursor) {
        let internal = self.0.get_mut();

        internal.editor.move_to(cursor);
    }

    /// Its cursor.
    pub fn cursor(&self) -> Cursor {
        self.0.borrow().editor.cursor()
    }

    /// How many lines it has.
    pub fn line_count(&self) -> usize {
        self.0.borrow().editor.line_count()
    }

    /// Its line at `index`.
    pub fn line(&self, index: usize) -> Option<Line<'_>> {
        let internal = self.0.borrow();
        let line = internal.editor.line(index)?;

        Some(Line {
            text: std::borrow::Cow::Owned(line.text.into_owned()),
            ending: line.ending,
        })
    }

    /// Its lines.
    pub fn lines(&self) -> impl Iterator<Item = Line<'_>> {
        (0..)
            .map(|i| self.line(i))
            .take_while(Option::is_some)
            .flatten()
    }

    /// Its whole text.
    pub fn text(&self) -> String {
        let mut contents = String::new();
        let mut lines = self.lines().peekable();

        while let Some(line) = lines.next() {
            contents.push_str(&line.text);

            if lines.peek().is_some() {
                contents.push_str(if line.ending == LineEnding::None {
                    LineEnding::default().as_str()
                } else {
                    line.ending.as_str()
                });
            }
        }

        contents
    }

    /// The selected text, if any.
    pub fn selection(&self) -> Option<String> {
        self.0.borrow().editor.copy()
    }

    /// Whether its caret is on a line read from the right (Arabic,
    /// Hebrew).
    fn reads_from_the_right(&self) -> bool {
        let internal = self.0.borrow();
        let line = internal.editor.cursor().position.line;
        let line = internal.editor.buffer().lines.get(line);
        line.and_then(cosmic_text::BufferLine::shape_opt)
            .is_some_and(|shape| shape.rtl)
    }

    /// Its first line's ending.
    pub fn line_ending(&self) -> Option<LineEnding> {
        Some(self.line(0)?.ending)
    }

    /// Whether it is empty.
    pub fn is_empty(&self) -> bool {
        self.0.borrow().editor.is_empty()
    }

    /// Where its view starts, as last laid out: the line and how far into
    /// it.
    #[cfg(test)]
    pub(super) fn scroll(&self) -> (usize, f32) {
        let scroll = self.0.borrow().editor.buffer().scroll();
        (scroll.line, scroll.vertical)
    }
}

impl Clone for Content {
    fn clone(&self) -> Self {
        Self::with_text(&self.text())
    }
}

impl Default for Content {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Content {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let internal = self.0.borrow();

        f.debug_struct("Content")
            .field("editor", &internal.editor)
            .finish()
    }
}

/// The state of a [`TextEditor`].
#[derive(Debug, Default)]
pub struct State {
    focus: Option<Focus>,
    /// When it last let go of the focus, if it has had it.
    let_go: Option<LetGo>,
    preedit: Option<input_method::Preedit>,
    last_click: Option<Click>,
    drag_click: Option<mouse::click::Kind>,
    partial_scroll: f32,
    /// A right-button press in the field, until it comes up.
    secondary_press: Option<Point>,
    /// The open context menu.
    toolbar: Option<toolbar::State>,
    /// It can be neither edited nor selected from: it takes no focus from
    /// the keyboard's traversal.
    disabled: bool,
    /// The keyboard's traversal focused it, or a key moved its caret or
    /// changed its text: after the frame that shows it, the view around
    /// it is asked to show its caret.
    reveal: Option<Reveal>,
    /// What it asks the scroll view around it to show
    /// (`show_on_screen`).
    pub(super) requests: Vec<Request>,
    /// The trackpad gesture its `Scrollable`'s drag took last.
    pan: Option<Pan>,
    /// Its edits, for ⌘Z and ⇧⌘Z (`undo`). The owner performs each edit
    /// after the update that publishes it, so what one left is taken in
    /// once the text has changed ([`State::sync`]).
    history: History<Cursor>,
    /// The text before the edits published since the field last saw its
    /// text change, while it waits for its owner to perform them.
    pending: Option<String>,
    /// An undo's or a redo's caret, put back once the owner has its text in,
    /// and which of its places it is drawn at.
    restore: Option<(Snapshot<Cursor>, Drawn)>,
    /// What it published that its owner has yet to perform, and the text
    /// and caret the owner held when it published the first
    /// ([`State::ahead`]); forgotten at each frame, which comes once the
    /// owner has had them.
    unperformed: Option<(Snapshot<Cursor>, Vec<Action>)>,
    /// How the last selection made with the pointer grows: by characters
    /// until a double or a triple click, and again after a key.
    granularity: Granularity,
    /// The selection a ⇧-click grew, or the word or the line a double or
    /// a triple click selected, while its drag goes on.
    pivot: Option<(Position, Position)>,
    /// A drag held past the top or the bottom of the text, which scrolls
    /// it until the pointer comes back or the button is let go.
    autoscroll: Option<Autoscroll>,
    /// Where its text scrolls at its next event, which has the text at
    /// hand: it lost or took the focus ([`TextEditor::refit`]).
    refit: Option<Refit>,
}

/// Where a field's text scrolls once its focus has changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refit {
    /// Back to its start: it lost the focus.
    Start,
    /// To its caret: it took the focus from elsewhere (the keyboard's
    /// traversal, the app), not by a click that put the caret in view.
    Caret,
}

/// A drag held past the top or the bottom of the text box (`autoscroll:`,
/// which an `NSTextView` sends its clip view while a drag is held out of
/// it): every [`Autoscroll::PERIOD`] the text scrolls as far as the
/// pointer lies past the edge, so the further out, the faster, and the
/// selection's end follows to the line at the edge.
#[derive(Debug, Clone, Copy)]
struct Autoscroll {
    /// The pointer, in the text box's coordinates.
    at: Point,
    /// When the text next scrolls, on the events' clock.
    due: Instant,
    /// Lines of scroll short of a whole one, carried to the next.
    partial: f32,
}

impl Autoscroll {
    const PERIOD: Duration = Duration::from_millis(50);

    /// How far `y`, down a text box `height` tall, lies past its top (less
    /// than 0) or its bottom (more than 0); `None` inside it.
    fn past(y: f32, height: f32) -> Option<f32> {
        if y < 0.0 {
            Some(y)
        } else if y > height {
            Some(y - height)
        } else {
            None
        }
    }
}

impl State {
    /// Ends a drag whose release it may never see: the window lost its
    /// focus (alt-tab on Windows, or a compositor's switch on Wayland,
    /// sends the release to the other window), or the field lost its own.
    /// Left held, its autoscroll went on scrolling and laying out every
    /// 50 ms for good, unfocused too, a move anywhere in the window moved
    /// the selection, and the next press scrolled toward the old edge.
    fn end_drag(&mut self) {
        self.drag_click = None;
        self.pivot = None;
        self.autoscroll = None;
    }

    /// Loses the focus: its menu and its drag go, and its text goes back
    /// to its start ([`TextEditor::refit`]).
    fn blur(&mut self) {
        if self.focus.take().is_some() {
            self.let_go = Some(LetGo::now());
        }
        self.toolbar = None;
        self.end_drag();
        self.refit = Some(Refit::Start);
    }

    /// Takes in what became of the edits it published: once the text has
    /// changed from before them, what they left (and an undo's caret put
    /// back); with none waiting, a text changed from outside the field
    /// forgets the history. Whether it put an undo's caret back.
    fn sync(&mut self, content: &Content) -> bool {
        let text = content.text();
        let mut restored = false;
        if let Some((restore, drawn)) = self.restore.take() {
            if restore.text == text {
                let editor = &mut content.0.borrow_mut().editor;
                editor.move_to(restore.cursor);
                editor.draw_caret(drawn);
                restored = true;
            } else if self.pending.is_some() {
                self.restore = Some((restore, drawn));
            }
        }
        match self.pending.take() {
            // In hand still: its owner performs them after these events.
            Some(before)
                if before == text && (self.unperformed.is_some() || self.restore.is_some()) =>
            {
                self.pending = Some(before)
            }
            // Performed; or, the text as it was past the frame after them
            // (which forgets what was in hand), they changed nothing or the
            // owner took none of them (a form while it saves), and what
            // they would have left is not what it holds.
            Some(_) => self.history.performed(Snapshot {
                text,
                cursor: content.cursor(),
            }),
            None => self.history.follow(&text),
        }
        restored
    }

    /// The text and caret `content` holds once its owner has put in the
    /// undo or redo published last, while it waits for that; else once it
    /// has performed what was published ([`State::ahead`]). The owner
    /// performs edits only after the update that publishes them: a second
    /// ⌘Z of a key repeating faster than the frames went from the text
    /// before the first, which the history took for a text put in from
    /// outside, so it forgot every step.
    fn current(&self, content: &Content, lay_out: &dyn Fn(&Content)) -> Snapshot<Cursor> {
        match &self.restore {
            Some((waiting, _)) => waiting.clone(),
            None => self.ahead(content, lay_out),
        }
    }

    /// The text and caret `content` holds once its owner has performed
    /// what it published and has yet to: those made on a copy of what it
    /// held then, laid out as the field lays out its own (`lay_out`) for
    /// the moves that go by its lines. The owner performs them only after
    /// the events in hand, which hold more than one key when the frames
    /// are slower than the keys: read from `content`, a key typed after
    /// ⌘↓ in the same events took the caret from before the move, its undo
    /// step joined the typing before it, or put the caret back away from
    /// the change, the view with it. (The copy is scrolled to the top of
    /// its text: in a field scrolled down, a click or a drag in the same
    /// events lands elsewhere on it. Only the history reads the copy, and
    /// the owner performs the click where it was.)
    fn ahead(&self, content: &Content, lay_out: &dyn Fn(&Content)) -> Snapshot<Cursor> {
        let held = Snapshot {
            text: content.text(),
            cursor: content.cursor(),
        };
        // Once the owner has performed them, what it holds is no longer
        // what it held then (or they changed nothing).
        let Some((_, actions)) = self.unperformed.as_ref().filter(|(at, _)| *at == held) else {
            return held;
        };
        let mut copy = Content::with_text(&held.text);
        let to = &content.0.borrow().editor;
        copy.0.get_mut().editor.stand_as(to);
        for action in actions {
            if !matches!(action, Action::Edit(_)) {
                lay_out(&copy);
            }
            copy.perform(action.clone());
        }
        Snapshot {
            text: copy.text(),
            cursor: copy.cursor(),
        }
    }

    /// Publishes `action` through `sink` (performed by its owner after the
    /// events in hand, [`State::ahead`]). A move of the caret ends the run
    /// of edits before it ([`History::end_run`]).
    fn act<Message>(
        &mut self,
        content: &Content,
        action: Action,
        sink: Sink<'_, Message>,
        shell: &mut Shell<'_, Message>,
    ) {
        if !matches!(action, Action::Edit(_) | Action::Scroll { .. }) {
            self.history.end_run();
        }
        // A scroll moves no caret, and the copy `ahead` makes is scrolled
        // nowhere.
        if matches!(sink, Sink::Publish(_)) && !matches!(action, Action::Scroll { .. }) {
            let held = Snapshot {
                text: content.text(),
                cursor: content.cursor(),
            };
            match &mut self.unperformed {
                Some((at, actions)) if *at == held => actions.push(action.clone()),
                _ => self.unperformed = Some((held, vec![action.clone()])),
            }
        }
        sink.act(action, shell);
    }

    /// The text and caret an undo or a redo puts back, while its owner has
    /// yet to put them in ([`State::current`]), as a content to act on.
    fn waiting(&self) -> Option<Content> {
        self.restore.as_ref().map(|(waiting, drawn)| {
            let mut scratch = Content::with_text(&waiting.text);
            scratch.move_to(waiting.cursor);
            scratch.0.get_mut().editor.draw_caret(*drawn);
            scratch
        })
    }

    /// The text selected: `content`'s, or, while an undo's or a redo's
    /// text waits, the selection it puts back. Read from `content` in the
    /// frame of a ⌘Z, ⌘X cut what the undo took away, and its delete, made
    /// where the undo puts the caret back with nothing selected, took the
    /// character after it; ⌘C copied what the undo took away.
    fn selection(&self, content: &Content) -> Option<String> {
        match self.waiting() {
            Some(scratch) => scratch.selection(),
            None => content.selection(),
        }
    }

    /// Moves the caret or the selection by `action`: `content`'s, through
    /// `sink`; or, while an undo's or a redo's text waits, the caret it
    /// puts back. Published, a
    /// ⌘A or a ⌥← in the frame of a ⌘Z moved the owner's caret before the
    /// undo's was put back over it, and was lost.
    ///
    /// The text waiting is laid out first as the field lays out its own
    /// (`lay_out`), so ↑ and ↓, the ends of a line, and ↑ or ↓ past the
    /// first or the last line go by the lines the field shows: laid out
    /// nowhere, a paragraph was one line.
    fn select<Message>(
        &mut self,
        content: &Content,
        lay_out: &dyn Fn(&Content),
        action: Action,
        sink: Sink<'_, Message>,
        shell: &mut Shell<'_, Message>,
    ) {
        let Some(mut scratch) = self.waiting() else {
            self.act(content, action, sink, shell);
            return;
        };
        lay_out(&scratch);
        scratch.perform(action);
        if let Some((waiting, drawn)) = &mut self.restore {
            waiting.cursor = scratch.cursor();
            *drawn = scratch.0.get_mut().editor.caret().drawn;
        }
        self.history.end_run();
        shell.request_redraw();
    }

    /// Publishes `edit` through `sink`: as it is, or, while the owner has
    /// yet to put in an undo's or a redo's text (a key typed in the frame
    /// of its ⌘Z), made on that text at the caret it puts back, and the
    /// whole text published again with its caret to put back. Published
    /// as it was, it went where the owner's caret was once it had pasted
    /// that text: at its end.
    ///
    /// What the edit leaves, once the owner has performed it, is what the
    /// history takes the field's last edit to have left (`lay_out` as for
    /// [`State::ahead`]): the next edit joins its run from there, and a
    /// redo puts the caret back there.
    fn publish<Message>(
        &mut self,
        content: &Content,
        edit: Edit,
        sink: Sink<'_, Message>,
        shell: &mut Shell<'_, Message>,
        lay_out: &dyn Fn(&Content),
    ) {
        let Some(mut scratch) = self.waiting() else {
            self.act(content, Action::Edit(edit), sink, shell);
            let after = self.ahead(content, lay_out);
            self.history.left(after);
            return;
        };
        scratch.perform(Action::Edit(edit));
        let after = Snapshot {
            text: scratch.text(),
            cursor: scratch.cursor(),
        };
        sink.act(Action::SelectAll, shell);
        sink.act(
            Action::Edit(Edit::Paste(Arc::new(after.text.clone()))),
            shell,
        );
        self.restore = Some((after, scratch.0.get_mut().editor.caret().drawn));
        // What was in hand before is in the text put back.
        self.unperformed = None;
    }

    /// Takes in that an edit of `kind` is published, the text and caret
    /// `content`'s once its owner has performed what is in hand (an undo's
    /// waiting, [`State::current`]); the view around shows the caret after
    /// it.
    fn record(&mut self, content: &Content, kind: Kind, lay_out: &dyn Fn(&Content)) {
        let before = self.current(content, lay_out);
        self.pending.get_or_insert_with(|| content.text());
        // On the events' clock, as the caret's blink is timed: a test's
        // keys handed in a second apart are two runs of typing.
        self.history.record(before, kind, pan_zoom::event_time());
        self.schedule(true);
    }

    /// Asks the view around it to show the caret after the next frame,
    /// over the caret's animation (`_scheduleShowCaretOnScreen`, an edit's
    /// and the focus's) or at once (`bringIntoView`, a keyboard move's).
    /// Its text and its caret are its owner's: they are where the frame
    /// lays them out, the field grown with its text, only then.
    fn schedule(&mut self, animate: bool) {
        let pending = self.reveal.take().unwrap_or_default();
        self.reveal = Some(Reveal {
            // One that waits past a drawn frame goes on waiting for the
            // next alone, which lays this out too: put back to waiting for
            // a frame, a key repeating faster than the frames held it off
            // until the key was let go.
            drawn: pending.drawn,
            animate: pending.animate || animate,
            jump: pending.jump || !animate,
        });
    }
}

/// A reveal of the caret asked of the view around the field, to run after
/// the next frame: with the field's scroll padding over the caret's
/// animation, the bare caret at once, or both (the jump stopping the
/// animation), as asked since the last.
#[derive(Debug, Clone, Copy, Default)]
struct Reveal {
    /// The frame it waits for has been drawn.
    drawn: bool,
    animate: bool,
    jump: bool,
}

/// A trackpad gesture that started on the field while its text could
/// scroll: its pan down so far, its vertical drag's place in the
/// gesture's arena and whether it won there (`None` while undecided).
#[derive(Debug, Clone, Copy)]
struct Pan {
    gesture: u64,
    pan: f32,
    entry: pan_zoom::Entry,
    won: Option<bool>,
}

#[derive(Debug, Clone)]
struct Focus {
    updated_at: Instant,
    now: Instant,
    is_window_focused: bool,
    /// Which takes the ring off whatever control had it (`focus_ring`).
    _typing: Rc<Typing>,
}

impl Focus {
    const CURSOR_BLINK_INTERVAL_MILLIS: u128 = 500;

    fn now() -> Self {
        let now = caret::blink_from();

        Self {
            updated_at: now,
            now,
            is_window_focused: true,
            _typing: typing(),
        }
    }

    /// A frame drawn at a time before its key was handled (two clocks)
    /// shows the caret, as the blink starts.
    fn is_cursor_visible(&self) -> bool {
        self.is_window_focused
            && (self
                .now
                .saturating_duration_since(self.updated_at)
                .as_millis()
                / Self::CURSOR_BLINK_INTERVAL_MILLIS)
                .is_multiple_of(2)
    }
}

impl State {
    /// Whether the field is focused.
    pub fn is_focused(&self) -> bool {
        self.focus.is_some()
    }

    /// Whether its context menu is open.
    pub fn has_menu(&self) -> bool {
        self.toolbar.is_some()
    }
}

impl crate::ui::core::widgets::focus_traversal::Traversable for State {
    fn can_focus(&self) -> bool {
        !self.disabled
    }

    fn is_focused(&self) -> bool {
        self.focus.is_some()
    }

    /// Focused from elsewhere: a multi-line field keeps its selection,
    /// and the view around it shows its caret after the frame
    /// (`_handleFocusChanged`'s `_scheduleShowCaretOnScreen`).
    fn focus_by_traversal(&mut self) {
        self.focus = Some(Focus::now());
        self.refit = Some(Refit::Caret);
        self.schedule(true);
    }

    fn unfocus_by_traversal(&mut self) {
        self.blur();
    }

    fn let_go(&self) -> Option<LetGo> {
        self.let_go
    }

    fn focus_again(&mut self) {
        operation::Focusable::focus(self);
    }
}

impl operation::Focusable for State {
    fn is_focused(&self) -> bool {
        self.focus.is_some()
    }

    fn focus(&mut self) {
        self.focus = Some(Focus::now());
        self.refit = Some(Refit::Caret);
    }

    fn unfocus(&mut self) {
        self.blur();
    }
}

/// Where what the user does goes: to the owner, or, for a read-only
/// field with none, straight onto its content.
enum Sink<'s, Message> {
    Publish(&'s dyn Fn(Action) -> Message),
    Perform(&'s Content),
}

impl<Message> Clone for Sink<'_, Message> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Message> Copy for Sink<'_, Message> {}

impl<Message> Sink<'_, Message> {
    fn act(self, action: Action, shell: &mut Shell<'_, Message>) {
        match self {
            Sink::Publish(on_edit) => shell.publish(on_edit(action)),
            Sink::Perform(content) => {
                content.0.borrow_mut().editor.perform(action);
                // Laid out again before it is drawn, as an owner's
                // perform is: the lines a move or a scroll reaches are
                // laid out only then.
                shell.invalidate_layout();
                shell.request_redraw();
            }
        }
    }
}

/// The field's menu, for the overlay: its content, edits and focus.
struct Menu<'b, Message> {
    content: &'b Content,
    state: &'b mut State,
    sink: Sink<'b, Message>,
    read_only: bool,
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
        let has_selection = self.content.selection().is_some_and(|s| !s.is_empty());
        toolbar::items(!self.read_only, has_selection, menu.can_paste())
    }

    fn perform(
        &mut self,
        item: Item,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        self.state.toolbar = None;
        match item {
            Item::Copy => {
                if let Some(selection) = self.content.selection() {
                    clipboard.write(clipboard::Kind::Standard, selection);
                }
            }
            // A menu's item is a press of its own, after a frame: nothing
            // it published is in hand that a copy of the text would have
            // to be laid out for (`State::ahead`).
            Item::Cut if !self.read_only => {
                if let Some(selection) = self.content.selection() {
                    clipboard.write(clipboard::Kind::Standard, selection);
                    self.state.record(self.content, Kind::Other, &|_| {});
                    self.state
                        .publish(self.content, Edit::Delete, self.sink, shell, &|_| {});
                }
            }
            Item::Paste if !self.read_only => {
                if let Some(contents) = clipboard.read(clipboard::Kind::Standard) {
                    self.state.record(self.content, Kind::Other, &|_| {});
                    self.state
                        .publish(self.content, pasted(&contents), self.sink, shell, &|_| {});
                }
            }
            Item::Cut | Item::Paste => {}
        }
        if let Some(focus) = &mut self.state.focus {
            focus.updated_at = caret::blink_from();
        }
        shell.request_redraw();
    }

    fn close(&mut self) {
        self.state.toolbar = None;
    }
}

impl<Message> Widget<Message, Theme, Renderer> for TextEditor<'_, Message> {
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State {
            disabled: self.is_disabled(),
            ..State::default()
        })
    }

    fn diff(&self, tree: &mut widget::Tree) {
        tree.state.downcast_mut::<State>().disabled = self.is_disabled();
        if self.is_disabled() {
            // A disabled field takes no pointer: its menu and its drag go.
            let state = tree.state.downcast_mut::<State>();
            state.toolbar = None;
            state.end_drag();
        }
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: self.height,
        }
    }

    fn layout(
        &mut self,
        _tree: &mut widget::Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let mut internal = self.content.0.borrow_mut();

        let limits = limits
            .width(self.width)
            .height(self.height)
            .min_height(self.min_height)
            .max_height(self.max_height);

        // The text is laid out short of the width by the caret's room
        // (`RenderEditable._adjustConstraints`).
        let text_box = limits.shrink(self.padding).max();
        internal.editor.update(
            Size::new((text_box.width - caret::MARGIN).max(0.0), text_box.height),
            self.font.unwrap_or_else(|| renderer.default_font()),
            self.text_size.unwrap_or_else(|| renderer.default_size()),
            self.line_height,
            self.wrapping,
            &mut PlainText,
        );

        match self.height {
            Length::Fill | Length::FillPortion(_) | Length::Fixed(_) => {
                layout::Node::new(limits.max())
            }
            Length::Shrink => {
                // The text's height, no taller than the box it is laid out
                // and scrolled in. The editor's measure counts each line in
                // view whole, and a line scrolled out above counts too when
                // its descent still reaches the top (SkParagraph's
                // baselines lie on whole pixels). Held only to
                // `max_height`, which takes the padding as well, a field
                // scrolled to its end grew by up to its padding past its
                // most lines: an empty band under its last line. Text
                // that overflows the box fills it, wherever it is
                // scrolled: measured by the lines in view, a field
                // scrolled to show fewer lines than it holds shrank to
                // them, and the page or dialog around it jumped.
                let text_height = if text_box.height < i32::MAX as f32
                    && overflows(
                        &internal.editor,
                        self.line_height_px(renderer),
                        text_box.height,
                    ) {
                    text_box.height
                } else {
                    internal.editor.min_bounds().height.min(text_box.height)
                };

                layout::Node::new(
                    limits
                        .height(text_height)
                        .max()
                        .expand(Size::new(0.0, self.padding.y())),
                )
            }
        }
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let sink = match self.on_edit.as_deref() {
            Some(on_edit) => Sink::Publish(on_edit),
            None if self.read_only => Sink::Perform(self.content),
            None => return,
        };

        let state = tree.state.downcast_mut::<State>();
        let is_redraw = matches!(event, Event::Window(window::Event::RedrawRequested(_now)),);
        if let Some(refit) = state.refit.take() {
            if self.refit(refit, state.focus.is_some(), layout, renderer) {
                shell.invalidate_layout();
                shell.request_redraw();
            }
        }
        if state.focus.is_some()
            && !self.read_only
            && (is_redraw || matches!(event, Event::Keyboard(_) | Event::InputMethod(_)))
            && state.sync(self.content)
        {
            // An undo's caret, put back on a text laid out only where the
            // whole text put back left the view (its end): laid out there
            // now, the text scrolled to it, and the field laid out again,
            // so this frame and its reveal have the caret where it is.
            // Asked for its place on a line not laid out, iced's editor
            // panicked, and the view stayed at the end of the text.
            self.lay_out_to_caret(self.content, renderer);
            shell.invalidate_layout();
            shell.request_redraw();
        }
        if is_redraw {
            state.unperformed = None;
        }
        // What the views around took is gone; what they did not, stale.
        state.requests.clear();
        if is_redraw {
            match state.reveal {
                Some(Reveal { drawn: false, .. }) => {
                    state.reveal = state.reveal.map(|reveal| Reveal {
                        drawn: true,
                        ..reveal
                    });
                    shell.request_redraw();
                }
                Some(reveal) => {
                    state.reveal = None;
                    if let Some(rect) = self.caret_line(layout, renderer) {
                        if reveal.animate {
                            state.requests.push(Request {
                                rect: rect.expand(show_on_screen::CARET_PADDING),
                                animate: true,
                            });
                        }
                        if reveal.jump {
                            state.requests.push(Request {
                                rect,
                                animate: false,
                            });
                        }
                        show_on_screen::ask();
                    }
                }
                None => {}
            }
        }

        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(_)) => held_modifiers::saw(event),
            Event::Window(window::Event::Unfocused) => {
                if let Some(focus) = &mut state.focus {
                    focus.is_window_focused = false;
                }
                state.toolbar = None;
                // No drag outlives the window's focus, on any platform: its
                // release may go to the window that took it.
                state.end_drag();
            }
            Event::Window(window::Event::Focused) => {
                if let Some(focus) = &mut state.focus {
                    focus.is_window_focused = true;
                    focus.updated_at = caret::blink_from();

                    shell.request_redraw();
                }
            }
            Event::Window(window::Event::Rescaled(scale_factor)) => {
                caret::set_scale_factor(*scale_factor);
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                if let Some(focus) = state
                    .focus
                    .as_mut()
                    .filter(|focus| focus.is_window_focused && !self.read_only)
                {
                    focus.now = *now;

                    let millis_until_redraw = Focus::CURSOR_BLINK_INTERVAL_MILLIS
                        - focus
                            .now
                            .saturating_duration_since(focus.updated_at)
                            .as_millis()
                            % Focus::CURSOR_BLINK_INTERVAL_MILLIS;

                    shell.request_redraw_at(
                        focus.now + Duration::from_millis(millis_until_redraw as u64),
                    );
                }
                self.autoscroll(state, layout, renderer, *now, sink, shell);
            }
            Event::Mouse(mouse::Event::ButtonPressed(button)) if *button != mouse::Button::Left => {
                if cursor.is_over(layout.bounds()) {
                    if *button == mouse::Button::Right {
                        // `onSecondaryTapDown`: the place the menu opens.
                        state.secondary_press = cursor.position();
                        shell.capture_event();
                    }
                } else if state.focus.is_some() {
                    // Any pointer down outside the field unfocuses it
                    // (`TextFieldTapRegion`'s tap outside).
                    state.blur();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Right)) => {
                if let (Some(pressed), Some(released)) =
                    (state.secondary_press.take(), cursor.position())
                {
                    if pressed.distance(released) <= toolbar::TAP_SLOP {
                        self.secondary_tap(state, layout.bounds(), pressed, clipboard);
                        shell.capture_event();
                        shell.request_redraw();
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                // The press closes the menu (`onTapDown` on macOS), in the
                // field or out of it, and the right button down before it
                // opens none in the selection it begins.
                state.toolbar = None;
                state.secondary_press = None;
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta })
                if self.wheel(
                    *delta,
                    cursor.is_over(layout.bounds()),
                    state,
                    renderer,
                    sink,
                    shell,
                ) =>
            {
                return;
            }
            _ => {}
        }

        let from_the_right = self.content.reads_from_the_right();
        let bounds = layout.bounds();
        if let Some(update) =
            Update::from_event(event, state, bounds, self.padding, cursor, from_the_right)
        {
            match update {
                Update::Click(click) => {
                    let position = onto_lines_in_view(
                        &self.content.0.borrow().editor,
                        click.position(),
                        layout.bounds().shrink(self.padding).height,
                        self.line_height_px(renderer),
                        false,
                    );
                    // ⇧ held, the selection grows to the click, which a
                    // drag then carries on; without, iced's editor put the
                    // caret there (the single-line field's grew). Held as
                    // the window has it: a dialog over the field took the
                    // change when ⇧ was let go under it.
                    let expanded = if held_modifiers::held().shift() {
                        self.expand_selection(
                            position,
                            state.focus.is_some(),
                            state.granularity,
                            None,
                        )
                    } else {
                        None
                    };
                    let action = match click.kind() {
                        _ if expanded.is_some() => None,
                        mouse::click::Kind::Single => Some(Action::Click(position)),
                        // The word a right-click selects, so a double click
                        // at a word's start selects that word alone (as the
                        // single-line field's does): iced's `SelectWord`
                        // took the word before it as well. Past the end of
                        // the text, the last word, as before.
                        mouse::click::Kind::Double => {
                            (!self.select_word(position)).then_some(Action::SelectWord)
                        }
                        mouse::click::Kind::Triple => Some(Action::SelectLine),
                    };

                    state.focus = Some(Focus::now());
                    state.last_click = Some(click);
                    // A press starts a drag of its own: one held past an
                    // edge before, its release lost, scrolled the text
                    // toward that edge from the next frame on.
                    state.autoscroll = None;
                    state.drag_click = Some(if expanded.is_some() {
                        mouse::click::Kind::Single
                    } else {
                        click.kind()
                    });
                    // A ⇧-drag grows the selection its ⇧-click grew, by
                    // that selection's own granularity; a double or a
                    // triple click's drag, the word or the line it
                    // selects (macOS's; iced's did nothing), taken here:
                    // the line is selected by the owner only after the
                    // events in hand, which may hold the drag's first move.
                    state.pivot = match click.kind() {
                        _ if expanded.is_some() => expanded,
                        mouse::click::Kind::Single => None,
                        mouse::click::Kind::Double => action
                            .is_none()
                            .then(|| selection_bounds(&self.content.0.borrow().editor))
                            .flatten(),
                        mouse::click::Kind::Triple => self.line_at(position),
                    };
                    if expanded.is_none() {
                        state.granularity = match click.kind() {
                            mouse::click::Kind::Single => Granularity::Character,
                            mouse::click::Kind::Double => Granularity::Word,
                            mouse::click::Kind::Triple => Granularity::Line,
                        };
                    }

                    // A click moves the caret, through its owner or here:
                    // the next edit starts a step of its own.
                    state.history.end_run();
                    match action {
                        Some(action) => state.act(self.content, action, sink, shell),
                        // A ⇧-click's selection grown here, not through the
                        // owner: laid out again to scroll to its end.
                        None if expanded.is_some() => {
                            shell.invalidate_layout();
                            shell.request_redraw();
                        }
                        None => shell.request_redraw(),
                    }
                    shell.capture_event();
                }
                Update::Drag(position) => {
                    // Held past the top or the bottom of the text, it
                    // scrolls from the next frame on (see `autoscroll`),
                    // at the pace it had if it was already out; back
                    // inside, it stops.
                    let height = layout.bounds().shrink(self.padding).height;
                    // A double click past the end of the text selects the
                    // last word through its owner: its drag grows that.
                    if state.pivot.is_none() && state.granularity != Granularity::Character {
                        state.pivot = selection_bounds(&self.content.0.borrow().editor);
                    }
                    let held = state.autoscroll.take();
                    if Autoscroll::past(position.y, height).is_some() {
                        state.autoscroll = Some(Autoscroll {
                            at: position,
                            due: held.map_or_else(pan_zoom::event_time, |held| held.due),
                            partial: held.map_or(0.0, |held| held.partial),
                        });
                        shell.request_redraw();
                    }
                    self.drag(state, position, height, renderer, sink, shell);
                }
                Update::Release => state.end_drag(),
                Update::Scroll(pixels) => {
                    let bounds = self.content.0.borrow().editor.bounds();

                    if bounds.height >= i32::MAX as f32 {
                        return;
                    }

                    // In its lines, and never more than it shows less one,
                    // so a wheel's notch skips no line of a short field.
                    let line = self.line_height_px(renderer);
                    let most = ((bounds.height / line).floor() - 1.0).max(1.0);
                    let lines = (pixels / line + state.partial_scroll).clamp(-most, most);
                    state.partial_scroll = lines.fract();

                    sink.act(
                        Action::Scroll {
                            lines: lines as i32,
                        },
                        shell,
                    );
                    shell.capture_event();
                }
                Update::History(redo) => {
                    // ⌘Z and ⇧⌘Z are key presses: the selection put back
                    // grows by characters.
                    state.granularity = Granularity::Character;
                    if !self.read_only {
                        // From the text the last ⌘Z puts back, when its
                        // owner has yet to put it in; or the one it holds
                        // once it has performed what is in hand.
                        let current = state.current(self.content, &|copy| {
                            self.lay_out_to_caret(copy, renderer);
                        });
                        let step = if redo {
                            state.history.redo(current)
                        } else {
                            state.history.undo(current)
                        };
                        if let Some(step) = step {
                            // The whole text put back, through the owner as
                            // every edit is; its caret once it is in.
                            state.toolbar = None;
                            state.pending.get_or_insert_with(|| self.content.text());
                            sink.act(Action::SelectAll, shell);
                            sink.act(
                                Action::Edit(Edit::Paste(Arc::new(step.text.clone()))),
                                shell,
                            );
                            // Beside the letter before it, as an edit
                            // leaves it.
                            state.restore = Some((step, Drawn::LetterBefore));
                            // What was in hand is under the text put back.
                            state.unperformed = None;
                            state.schedule(true);
                            if let Some(focus) = &mut state.focus {
                                focus.updated_at = caret::blink_from();
                            }
                        }
                    }
                    shell.capture_event();
                }
                Update::Paragraph(edge, mark) => {
                    // A key's selection grows by characters, and the view
                    // around shows where the caret went.
                    state.granularity = Granularity::Character;
                    state.schedule(false);
                    let lay_out = |copy: &Content| self.lay_out_to_caret(copy, renderer);
                    let from = state.current(self.content, &lay_out);
                    let mut copy = Content::with_text(&from.text);
                    copy.move_to(from.cursor);
                    for action in to_paragraph_edge(copy, edge, mark, &lay_out) {
                        state.select(self.content, &lay_out, action, sink, shell);
                    }
                    if let Some(focus) = &mut state.focus {
                        focus.updated_at = caret::blink_from();
                    }
                    shell.capture_event();
                }
                Update::InputMethod(update) => match update {
                    Ime::Toggle(is_open) => {
                        state.preedit = is_open.then(input_method::Preedit::new);

                        shell.request_redraw();
                    }
                    Ime::Preedit { content, selection } => {
                        // What is composed is shown at the caret: beside the
                        // letter before it, as it is once it is in.
                        if !content.is_empty() && self.content.cursor().selection.is_none() {
                            let editor = &mut self.content.0.borrow_mut().editor;
                            editor.draw_caret(Drawn::LetterBefore);
                        }
                        state.preedit = Some(input_method::Preedit {
                            content,
                            selection,
                            text_size: self.text_size,
                        });

                        shell.request_redraw();
                    }
                    Ime::Commit(text) => {
                        // Text typed through an input method (an accent
                        // held, a dead key, CJK) is a key press as well: a
                        // ⇧-click after it grows by characters.
                        state.granularity = Granularity::Character;
                        if !self.read_only {
                            state.toolbar = None;
                            let lay_out = |copy: &Content| self.lay_out_to_caret(copy, renderer);
                            state.record(self.content, Kind::Typing, &lay_out);
                            state.publish(self.content, pasted(&text), sink, shell, &lay_out);
                        }
                    }
                },
                Update::Binding(binding) => {
                    // A selection a key changed grows by characters.
                    state.granularity = Granularity::Character;
                    // `lay_out` lays a copy of the text out as the field
                    // lays out its own (`State::select`).
                    #[allow(clippy::too_many_arguments)]
                    fn apply_binding<Message>(
                        binding: Binding<Message>,
                        content: &Content,
                        lay_out: &dyn Fn(&Content),
                        state: &mut State,
                        read_only: bool,
                        sink: Sink<'_, Message>,
                        clipboard: &mut dyn Clipboard,
                        shell: &mut Shell<'_, Message>,
                    ) {
                        let edit =
                            |state: &mut State, shell: &mut Shell<'_, Message>, edit, kind| {
                                if !read_only {
                                    // A change to the text closes the menu.
                                    state.toolbar = None;
                                    state.record(content, kind, lay_out);
                                    state.publish(content, edit, sink, shell, lay_out);
                                }
                            };

                        match binding {
                            Binding::Unfocus => {
                                state.blur();
                                shell.request_redraw();
                            }
                            // What an undo waiting puts back selected, if
                            // one waits (`State::selection`).
                            Binding::Copy => {
                                if let Some(selection) = state.selection(content) {
                                    clipboard.write(clipboard::Kind::Standard, selection);
                                }
                            }
                            Binding::Cut => {
                                if let Some(selection) =
                                    state.selection(content).filter(|_| !read_only)
                                {
                                    clipboard.write(clipboard::Kind::Standard, selection);
                                    edit(state, shell, Edit::Delete, Kind::Other);
                                }
                            }
                            Binding::Paste => {
                                if let Some(contents) = clipboard.read(clipboard::Kind::Standard) {
                                    edit(state, shell, pasted(&contents), Kind::Other);
                                }
                            }
                            // A keyboard move: the view around shows where
                            // the caret went (its text scrolls to it on its
                            // own). From the caret an undo waiting puts
                            // back, if one waits (`State::select`).
                            Binding::Move(motion) => {
                                state.schedule(false);
                                state.select(content, lay_out, Action::Move(motion), sink, shell);
                            }
                            Binding::Select(motion) => {
                                state.schedule(false);
                                state.select(content, lay_out, Action::Select(motion), sink, shell);
                            }
                            Binding::SelectWord => {
                                state.schedule(false);
                                state.select(content, lay_out, Action::SelectWord, sink, shell);
                            }
                            Binding::SelectLine => {
                                state.schedule(false);
                                state.select(content, lay_out, Action::SelectLine, sink, shell);
                            }
                            Binding::SelectAll => {
                                state.schedule(false);
                                state.select(content, lay_out, Action::SelectAll, sink, shell);
                            }
                            Binding::Insert(c) => {
                                edit(state, shell, Edit::Insert(c), Kind::Typing);
                            }
                            Binding::Enter => {
                                edit(state, shell, Edit::Enter, Kind::Typing);
                            }
                            Binding::Backspace => {
                                edit(state, shell, Edit::Backspace, Kind::Deleting);
                            }
                            Binding::Delete => {
                                edit(state, shell, Edit::Delete, Kind::Deleting);
                            }
                            Binding::Sequence(sequence) => {
                                for binding in sequence {
                                    apply_binding(
                                        binding, content, lay_out, state, read_only, sink,
                                        clipboard, shell,
                                    );
                                }
                            }
                            Binding::Custom(message) => {
                                shell.publish(message);
                            }
                        }
                    }

                    // Return does nothing in a text that cannot be edited: it
                    // is for what the text is in (a dialog's button).
                    let left = matches!(binding, Binding::Unfocus)
                        || self.read_only && matches!(binding, Binding::Enter);
                    if !left {
                        shell.capture_event();
                    }

                    apply_binding(
                        binding,
                        self.content,
                        &|scratch| self.lay_out_to_caret(scratch, renderer),
                        state,
                        self.read_only,
                        sink,
                        clipboard,
                        shell,
                    );

                    if let Some(focus) = &mut state.focus {
                        focus.updated_at = caret::blink_from();
                    }
                }
            }
        }

        let status = {
            let is_disabled = self.is_disabled();
            let is_hovered = cursor.is_over(layout.bounds());

            if is_disabled {
                Status::Disabled
            } else if state.focus.is_some() {
                Status::Focused { is_hovered }
            } else if is_hovered {
                Status::Hovered
            } else {
                Status::Active
            }
        };

        if is_redraw {
            self.last_status = Some(status);

            shell.request_input_method(&self.input_method(state, renderer, layout));
        } else if self
            .last_status
            .is_some_and(|last_status| status != last_status)
        {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &widget::Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _defaults: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();

        let internal = self.content.0.borrow();
        let state = tree.state.downcast_ref::<State>();

        let font = self.font.unwrap_or_else(|| renderer.default_font());

        // No highlighting: iced's draw highlights its text with its
        // highlighter, which for plain text changes nothing (it highlights
        // from no line), but first counts the lines in view by their
        // layouts and panicked on one not laid out ("Line layout should
        // be cached").

        let style = (self.style)(theme, self.last_status.unwrap_or(Status::Active));

        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: style.border,
                ..renderer::Quad::default()
            },
            style.background,
        );

        let text_bounds = bounds.shrink(self.padding);

        if internal.editor.is_empty() {
            if let Some(placeholder) = self.placeholder.clone() {
                renderer.fill_text(
                    Text {
                        content: placeholder.into_owned(),
                        bounds: text_bounds.size(),
                        size: self.text_size.unwrap_or_else(|| renderer.default_size()),
                        line_height: self.line_height,
                        font,
                        align_x: text::Alignment::Default,
                        align_y: alignment::Vertical::Top,
                        shaping: text::Shaping::Advanced,
                        wrapping: self.wrapping,
                    },
                    text_bounds.position(),
                    style.placeholder,
                    text_bounds,
                );
            }
        }

        let translation = text_bounds.position() - Point::ORIGIN;
        let mut caret = None;

        if let Some(focus) = state.focus.as_ref() {
            match selection(&internal.editor) {
                Some(Selection::Caret(position))
                    if focus.is_cursor_visible() && !self.read_only =>
                {
                    caret = Some(caret::rect(
                        position.x,
                        caret_line_end(&internal.editor),
                        position.y,
                        self.line_height_px(renderer),
                        text_bounds.width - caret::MARGIN,
                    ));
                }
                Some(Selection::Range(ranges)) => {
                    for range in ranges
                        .into_iter()
                        .filter_map(|range| text_bounds.intersection(&(range + translation)))
                    {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: range,
                                ..renderer::Quad::default()
                            },
                            style.selection,
                        );
                    }
                }
                Some(Selection::Caret(_)) | None => {}
            }
        }

        // The selection is drawn first here, after the text in iced's:
        // within a layer, quads go under text either way.
        if !internal.editor.is_empty() {
            renderer.fill_editor(
                &internal.editor,
                text_bounds.position(),
                style.value,
                text_bounds,
            );
        }

        // Over the text (`paintCursorAboveText`). `RenderEditable` clips
        // what it paints to its box only while the text overflows it
        // (`_hasVisualOverflow`): otherwise the caret's pixel above and
        // below the line shows.
        if let Some(rect) = caret {
            let overflows = overflows(
                &internal.editor,
                self.line_height_px(renderer),
                text_bounds.height,
            );
            caret::draw(
                renderer,
                rect + translation,
                self.caret_color,
                if overflows {
                    caret::clip(text_bounds)
                } else {
                    *viewport
                },
            );
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &widget::Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let is_disabled = self.is_disabled();

        if cursor.is_over(layout.bounds()) {
            if is_disabled {
                mouse::Interaction::NotAllowed
            } else {
                mouse::Interaction::Text
            }
        } else {
            mouse::Interaction::default()
        }
    }

    fn operate(
        &mut self,
        tree: &mut widget::Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        let state = tree.state.downcast_mut::<State>();

        operation.focusable(self.id.as_ref(), layout.bounds(), state);
        // Its own state and its text box, for the keyboard's traversal
        // (`focus_traversal`).
        operation.custom(
            self.id.as_ref(),
            layout.bounds().shrink(self.padding),
            state,
        );
        // `SelectableText` is text: a finder reads it as Flutter's
        // `find.text` did.
        if self.read_only {
            operation.text(self.id.as_ref(), layout.bounds(), &self.content.text());
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut widget::Tree,
        _layout: Layout<'b>,
        _renderer: &Renderer,
        _viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_mut::<State>();
        let position = state.toolbar.as_mut()?.position(translation);
        Some(toolbar::overlay(
            Box::new(Menu {
                content: self.content,
                state,
                sink: match self.on_edit.as_deref() {
                    Some(on_edit) => Sink::Publish(on_edit),
                    None => Sink::Perform(self.content),
                },
                read_only: self.read_only,
            }),
            position,
        ))
    }
}

impl<'a, Message: 'a> From<TextEditor<'a, Message>> for Element<'a, Message> {
    fn from(text_editor: TextEditor<'a, Message>) -> Self {
        Self::new(text_editor)
    }
}

/// What a paste puts in the field, or an input method: the text with each
/// line or paragraph break in it a line feed, as lyrics from a file come. A
/// U+2029 or a U+0085, a word processor's, was kept and drawn as nothing, two
/// lines on one.
fn pasted(text: &str) -> Edit {
    Edit::Paste(Arc::new(with_line_feeds(text).into_owned()))
}

/// ⌘↑ and ⌘↓ (`command` held) as a macOS text view takes them: to the
/// start and the end of the text, where iced's editor moved a line. And ⌘←
/// and ⌘→ on a line read `from_the_right`: to the end they point to, its
/// left one being the line's last; iced's takes ⌘← for its start.
pub(super) fn command_motion(
    key: &keyboard::Key,
    command: bool,
    from_the_right: bool,
) -> Option<Motion> {
    use keyboard::key::Named;
    let keyboard::Key::Named(named) = key else {
        return None;
    };
    match named {
        _ if !command => None,
        Named::ArrowUp => Some(Motion::DocumentStart),
        Named::ArrowDown => Some(Motion::DocumentEnd),
        Named::ArrowLeft if from_the_right => Some(Motion::End),
        Named::ArrowRight if from_the_right => Some(Motion::Home),
        _ => None,
    }
}

/// What a letter with ⌃ held (macOS's Emacs keys, but for [`paragraph_key`])
/// does in a macOS text view: ⌃B and ⌃F go back and on by the text,
/// `from_the_right` or not, and ⌃P and ⌃N up and down, with ⇧ marking what
/// they pass, and ⌃H and ⌃D delete the letter before and after. iced's
/// editor makes them the keys they are in a one-line field, but goes by the
/// text of the press first, a control character, which it drops: all but
/// ⌃H did nothing.
pub(super) fn emacs_binding<Message>(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    from_the_right: bool,
) -> Option<Binding<Message>> {
    let keyboard::Key::Character(letter) = key.as_ref() else {
        return None;
    };
    let mark = control_held(modifiers)?;
    let motion = match letter {
        "b" => across(Edge::Start, from_the_right),
        "f" => across(Edge::End, from_the_right),
        "p" => Motion::Up,
        "n" => Motion::Down,
        "h" if !mark => return Some(Binding::Backspace),
        "d" if !mark => return Some(Binding::Delete),
        _ => return None,
    };
    Some(if mark {
        Binding::Select(motion)
    } else {
        Binding::Move(motion)
    })
}

/// Whether ⇧ is held with ⌃, if ⌃ is held and nothing else.
pub(super) fn control_held(modifiers: keyboard::Modifiers) -> Option<bool> {
    let shift = modifiers & keyboard::Modifiers::SHIFT;
    (modifiers - shift == keyboard::Modifiers::CTRL).then_some(!shift.is_empty())
}

/// An end of a paragraph, the text between two line breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Edge {
    Start,
    End,
}

/// The end of the caret's paragraph that ⌃A or ⌃E goes to in a macOS text
/// view, however many rows it takes (⌘← and ⌘→ go to a row's), and whether
/// ⇧ has it mark the text on the way.
pub(super) fn paragraph_key(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
) -> Option<(Edge, bool)> {
    let edge = match key.as_ref() {
        keyboard::Key::Character("a") => Edge::Start,
        keyboard::Key::Character("e") => Edge::End,
        _ => return None,
    };
    Some((edge, control_held(modifiers)?))
}

/// The arrow that goes a letter toward `edge` on a line read
/// `from_the_right` or not.
fn across(edge: Edge, from_the_right: bool) -> Motion {
    if (edge == Edge::Start) != from_the_right {
        Motion::Left
    } else {
        Motion::Right
    }
}

/// The moves that take the caret of `from`, a copy of a field's text, to
/// `edge` of its paragraph, marking the text on the way if `mark`; `lay_out`
/// lays it out as the field lays out its own. iced has none that goes past
/// the end of a row: these go a letter into the next row and to that one's
/// end, row by row. At `edge` already the caret stays there. Without `mark`
/// they leave marked text from its own start or end, as ↑ and ↓ do.
pub(super) fn to_paragraph_edge(
    mut from: Content,
    edge: Edge,
    mark: bool,
    lay_out: &dyn Fn(&Content),
) -> Vec<Action> {
    // Laid out anew at each: the line that marked text ends on may read the
    // other way than the caret's, and be out of view, not laid out yet.
    let letter = |from: &Content| {
        lay_out(from);
        across(edge, from.reads_from_the_right())
    };
    let row = match edge {
        Edge::Start => Motion::Home,
        Edge::End => Motion::End,
    };
    let there = |from: &Content| {
        let Position { line, column } = from.cursor().position;
        match edge {
            Edge::Start => column == 0,
            Edge::End => from.line(line).is_none_or(|line| column >= line.text.len()),
        }
    };
    let mut moves = Vec::new();
    let mut go = |from: &mut Content, motion| {
        let action = if mark {
            Action::Select(motion)
        } else {
            Action::Move(motion)
        };
        from.perform(action.clone());
        moves.push(action);
    };
    if !mark && from.cursor().selection.is_some() {
        let arrow = letter(&from);
        go(&mut from, arrow);
    }
    loop {
        let before = from.cursor().position;
        if !there(&from) {
            let arrow = letter(&from);
            go(&mut from, arrow);
        }
        go(&mut from, row);
        if there(&from) || from.cursor().position == before {
            return moves;
        }
    }
}

enum Update<Message> {
    Click(Click),
    Drag(Point),
    Release,
    /// A scroll signal, in pixels down.
    Scroll(f32),
    InputMethod(Ime),
    Binding(Binding<Message>),
    /// ⌃A or ⌃E on macOS ([`paragraph_key`]).
    Paragraph(Edge, bool),
    /// ⌘Z (`false`) or ⇧⌘Z (`true`), while it is focused.
    History(bool),
}

enum Ime {
    Toggle(bool),
    Preedit {
        content: String,
        selection: Option<ops::Range<usize>>,
    },
    Commit(String),
}

impl<Message> Update<Message> {
    fn from_event(
        event: &Event,
        state: &State,
        bounds: Rectangle,
        padding: Padding,
        cursor: mouse::Cursor,
        from_the_right: bool,
    ) -> Option<Self> {
        let binding = |binding| Some(Update::Binding(binding));

        match event {
            Event::Mouse(event) => match event {
                mouse::Event::ButtonPressed(mouse::Button::Left) => {
                    if let Some(cursor_position) = cursor.position_in(bounds) {
                        let cursor_position =
                            cursor_position - Vector::new(padding.left, padding.top);

                        // Counted on the pointer events' clock: a test's
                        // double click came apart on a busy machine.
                        let click = Click::new(cursor_position, state.last_click);

                        Some(Update::Click(click))
                    } else if state.focus.is_some() {
                        binding(Binding::Unfocus)
                    } else {
                        None
                    }
                }
                mouse::Event::ButtonReleased(mouse::Button::Left) => Some(Update::Release),
                // Wherever the pointer goes while the button is held, out
                // of the field too: the selection follows it, and past the
                // top or the bottom the text scrolls. Taken only inside
                // the field, a move out of it was lost, so the field
                // never scrolled up and stopped scrolling down. A double
                // or a triple click's drag goes on by words or lines.
                mouse::Event::CursorMoved { .. } if state.drag_click.is_some() => {
                    let cursor_position = pointer(cursor)?
                        - (bounds.position() - Point::ORIGIN)
                        - Vector::new(padding.left, padding.top);

                    Some(Update::Drag(cursor_position))
                }
                // A signal's travel down as the app's scroll views take it
                // (a wheel's line 40 px, a precise delta its own): iced's
                // editor took a line as 4 of its own and 4 px as one.
                mouse::Event::WheelScrolled { delta } if cursor.is_over(bounds) => {
                    Some(Update::Scroll(pan_zoom::scroll_delta(*delta, false).y))
                }
                _ => None,
            },
            Event::InputMethod(event) => match event {
                input_method::Event::Opened | input_method::Event::Closed => Some(
                    Update::InputMethod(Ime::Toggle(matches!(event, input_method::Event::Opened))),
                ),
                input_method::Event::Preedit(content, selection) if state.focus.is_some() => {
                    Some(Update::InputMethod(Ime::Preedit {
                        content: content.clone(),
                        selection: selection.clone(),
                    }))
                }
                input_method::Event::Commit(content) if state.focus.is_some() => {
                    Some(Update::InputMethod(Ime::Commit(content.clone())))
                }
                _ => None,
            },
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                modifiers,
                text,
                ..
            }) => {
                let status = if state.focus.is_some() {
                    Status::Focused {
                        is_hovered: cursor.is_over(bounds),
                    }
                } else {
                    Status::Active
                };

                if state.focus.is_some() {
                    if let Some(redo) = undo::undo_key(key.to_latin(*physical_key), *modifiers) {
                        return Some(Self::History(redo));
                    }
                    let command = modifiers.macos_command();
                    if let Some(motion) = command_motion(key, command, from_the_right) {
                        return binding(if modifiers.shift() {
                            Binding::Select(motion)
                        } else {
                            Binding::Move(motion)
                        });
                    }
                    if cfg!(target_os = "macos") {
                        if let Some((edge, mark)) = paragraph_key(key, *modifiers) {
                            return Some(Self::Paragraph(edge, mark));
                        }
                        if let Some(emacs) = emacs_binding(key, *modifiers, from_the_right) {
                            return binding(emacs);
                        }
                    }
                }

                let key_press = KeyPress {
                    key: key.clone(),
                    modified_key: modified_key.clone(),
                    physical_key: *physical_key,
                    modifiers: *modifiers,
                    text: text.clone(),
                    status,
                };

                Binding::from_key_press(key_press).map(Self::Binding)
            }
            _ => None,
        }
    }
}
