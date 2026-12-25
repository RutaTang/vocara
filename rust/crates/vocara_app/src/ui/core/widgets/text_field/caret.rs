//! Flutter's caret as a macOS `TextField` painted it (`RenderEditable`,
//! `_CaretPainter`, with the macOS branch of `_TextFieldState.build`).
//!
//! - `cursorWidth` 2, `cursorRadius` `Radius.circular(2)`: a 2 px bar with
//!   round ends.
//! - The iOS/macOS `_caretPrototype` is `cursorHeight + 2` tall
//!   (`cursorHeight` is the line's `preferredLineHeight`), and
//!   `getLocalRectForCaret` centres it on the line's full height: it
//!   reaches 1 px above and below the line.
//! - Across, it is not Flutter's. `cursorOffset` put it 2 device pixels left
//!   of the glyph edge, where at 1x it covered all of a thin last letter
//!   ("drill" read "dril"), and clamped it to the text, where at any scale
//!   it covered a thin first one. After a line's last letter it starts at
//!   that letter's edge, as a macOS text view's does; anywhere else it is
//!   centred on the edge between the letters (see [`rect`]). It never goes
//!   right of the wider of the text and the box less the caret margin.
//! - `_snapToPhysicalPixel` puts its top left on a device pixel.
//! - `paintCursorAboveText` is true on macOS: it is painted over the text,
//!   so it is drawn in a layer of its own after the text.
//!
//! The blink (`_kCursorBlinkHalfPeriod`, 500 ms on and off, restarted
//! whenever the text or the selection changes) is the one iced's fields
//! already had, kept in the forks, restarted on the events' clock
//! ([`blink_from`]).

use iced::advanced::renderer::{self, Renderer as _};
use iced::time::Instant;
use iced::{Border, Color, Rectangle, Renderer, Shadow};

/// When a caret's blink restarts, shown, for the key, click or focus
/// being handled: when it is handled, on the input events' clock
/// ([`pan_zoom::event_time`](crate::ui::core::widgets::pan_zoom::event_time),
/// as a double click is timed): now in the app, the time a test hands its
/// events in at. Read off the wall clock, a test's frame drawn at the time
/// it handed in landed in the caret's hidden half whenever a busy machine
/// had taken 500 ms since the key, and the caret was missing.
pub fn blink_from() -> Instant {
    crate::ui::core::widgets::pan_zoom::event_time()
}

/// `TextField.cursorWidth`'s default.
pub const WIDTH: f32 = 2.0;

/// `cursorRadius` on macOS.
pub const RADIUS: f32 = 2.0;

/// How far the caret reaches above and below its line (half of the 2 the
/// iOS/macOS `_caretPrototype` adds to the line height).
pub const OVERHANG: f32 = 1.0;

/// The room `RenderEditable` keeps for the caret after the text
/// (`_caretMargin`: `_kCaretGap` 1 + `cursorWidth`).
pub const MARGIN: f32 = 1.0 + WIDTH;

pub use crate::ui::core::scale_factor::{scale_factor, set_scale_factor};

/// How far left of the text's box a caret before its first letter reaches.
pub const LEFT_OVERHANG: f32 = WIDTH / 2.0;

/// How far short of its line's width the place after its last letter may
/// come out: one is summed letter by letter, the other word by word, in
/// `f32`, and they part by up to 0.0002 px in a line of some words, by more
/// in a longer one. No letter is this thin.
const EPSILON: f32 = 0.1;

/// The caret's rectangle, in the text's own coordinates, for a caret at the
/// glyph edge `x` of a line `line_width` wide, from `line_top`,
/// `line_height` tall, whose left edge may reach `max_x` at most (the wider
/// of the text's width and the text box's less [`MARGIN`]).
///
/// After the line's last letter it starts at the edge. Before another
/// letter it would cover that one there: an "l" is a pixel's stem a pixel
/// from its edges, so the caret is centred, filling the two pixels between
/// the stems of "ll".
pub fn rect(x: f32, line_width: f32, line_top: f32, line_height: f32, max_x: f32) -> Rectangle {
    let after_the_last = x > 0.0 && x >= line_width - EPSILON;
    let left = if after_the_last { x } else { x - WIDTH / 2.0 };
    Rectangle {
        x: left.min(max_x.max(0.0)),
        y: line_top - OVERHANG,
        width: WIDTH,
        height: line_height + 2.0 * OVERHANG,
    }
}

/// What a caret is clipped to in a text box whose text overflows it: the
/// box, and the room left of it a caret at its left edge takes.
pub fn clip(text_bounds: Rectangle) -> Rectangle {
    Rectangle {
        x: text_bounds.x - LEFT_OVERHANG,
        width: text_bounds.width + LEFT_OVERHANG,
        ..text_bounds
    }
}

/// Paints the caret `rect` (in draw coordinates) in `color` over everything
/// drawn so far, within `clip`, its top left on a device pixel.
pub fn draw(renderer: &mut Renderer, rect: Rectangle, color: Color, clip: Rectangle) {
    let scale = scale_factor();
    let snap = |v: f32| (v * scale).round() / scale;
    let bounds = Rectangle {
        x: snap(rect.x),
        y: snap(rect.y),
        ..rect
    };
    renderer.with_layer(clip, |renderer| {
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: Border {
                    radius: RADIUS.into(),
                    ..Border::default()
                },
                shadow: Shadow::default(),
                // Under a scroll offset the device grid is the renderer's.
                snap: true,
            },
            color,
        );
    });
}
