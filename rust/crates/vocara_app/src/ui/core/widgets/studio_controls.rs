//! Port of `ui/core/widgets/studio_controls.dart`: the mixer's controls —
//! the rotary pan knob, the horizontal volume fader, the fixed-width value
//! readouts, the on/off toggle and the round and mini icon buttons. The pan
//! knob, the fader and the mini button are drawn as `DESIGN.md` draws them
//! (the knob's 270° track and neutral value arc, the thin slider's track
//! and knob, the `CONTROL` mini button); the rest of the design's controls
//! are in [`super::controls`].
//!
//! Pointer devices: Dart limited the drags to every pointer kind but the
//! trackpad (`kPointerDragDevices`), because a two-finger trackpad swipe — how
//! the timeline pans — reached drag recognizers as a pan-zoom gesture and
//! turned (and saved) whatever control it crossed. iced delivers that swipe
//! as `WheelScrolled`, never as a button drag, and these controls take no
//! wheel input, so the swipe leaves them alone by construction.
//!
//! Unmounting mid-drag: Dart committed a drag in flight when its control was
//! disposed (a lazy list scrolled it away), since a disposed recognizer fires
//! no end. iced has no disposal callback, and its lists are not lazy: a
//! control stays in the tree while its list scrolls, and the release that
//! ends the drag reaches it wherever the pointer is. A control the screen
//! stops showing mid-drag owes its commit to the screen.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use iced::advanced::graphics::text::cosmic_text::Buffer;
use iced::advanced::layout::{self, Layout};
use iced::advanced::text::LineHeight;
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{renderer, Renderer as _, Widget};
use iced::alignment::Horizontal;
use iced::widget::canvas::{self, Geometry, LineCap, Path, Stroke};
use iced::widget::{canvas as canvas_widget, column, container};
use iced::{
    mouse, Background, Border, Color, Element, Event, Font, Length, Point, Rectangle, Renderer,
    Shadow, Size, Theme, Transformation, Vector,
};

use super::animated::{animated_container, Decoration};
use super::controls::{ring_tip, with_reset_and_keys, KEYS_HINT};
use super::each::each;
use super::focus_ring::{even, stop, Step, Steps};
use super::gesture::{pointer, tap_time, Gesture, PanDoubleTap};
use super::material_tooltip::material_tooltip;
use super::painter::{color_key, Drawn, KeyedCache};
use super::studio_text::{self, studio_text};
use super::typed_value::{self, decibels, typed_over, Ask};
use super::wrap::Wrap;
use crate::ui::core::icons::{self, Icon};
use crate::ui::core::theme::{alpha, bare_button, font, Studio};
use crate::ui::core::widgets::button::{self, button};
use crate::util::to_string_as_fixed;

// ------------------------------------------------------------------ pan knob

/// How many logical pixels of drag sweep the pan from center to one side
/// (`d.delta.dx / 80`).
pub const PAN_DRAG_PIXELS: f64 = 80.0;

/// The knob's `L##` / `C` / `R##` label for a pan in [-1, 1].
pub fn pan_label(value: f64) -> String {
    let p = (value * 100.0).round() as i64;
    if p == 0 {
        return "C".to_string();
    }
    if p < 0 {
        format!("L{}", -p)
    } else {
        format!("R{p}")
    }
}

/// The pan a drag reaches from `from` after a move of `dx` across and `dy`
/// down: right or up turns it right, as a knob turns (Dart's knob took the
/// horizontal move only, so the usual vertical knob drag did nothing).
pub fn pan_after_drag(from: f64, dx: f64, dy: f64) -> f64 {
    (from + (dx - dy) / PAN_DRAG_PIXELS).clamp(-1.0, 1.0)
}

/// `StudioPanKnob`: a compact rotary pan knob ([-1, 1]; 0 = center). Drag
/// right or up to pan right, double-tap to re-center; optionally shows an
/// `L##`/`C`/`R##` label below.
pub struct StudioPanKnob<'a, M> {
    value: f64,
    on_changed: Box<dyn Fn(f64) -> M + 'a>,
    on_commit: M,
    size: f32,
    show_label: bool,
    accent: Color,
    keys: &'static str,
}

/// The knob's default size (`DESIGN.md`: 24 to 26 px).
pub const PAN_KNOB_SIZE: f32 = 26.0;

/// A 26 px knob with its label, its value arc in `TEXT_SECONDARY`.
pub fn studio_pan_knob<'a, M>(
    value: f64,
    on_changed: impl Fn(f64) -> M + 'a,
    on_commit: M,
) -> StudioPanKnob<'a, M> {
    StudioPanKnob {
        value,
        on_changed: Box::new(on_changed),
        on_commit,
        size: PAN_KNOB_SIZE,
        show_label: true,
        accent: Studio::TEXT_SECONDARY,
        keys: KEYS_HINT,
    }
}

impl<M> StudioPanKnob<'_, M> {
    /// As [`StudioFader::keys`].
    pub fn keys(mut self, keys: &'static str) -> Self {
        self.keys = keys;
        self
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn show_label(mut self, show: bool) -> Self {
        self.show_label = show;
        self
    }

    /// The value arc's colour (`TEXT_SECONDARY` by default: the design
    /// draws every knob neutral).
    pub fn accent(mut self, accent: Color) -> Self {
        self.accent = accent;
        self
    }
}

/// A knob's drag state: the recognizer, and the pan a held drag has reached.
#[derive(Debug, Default)]
pub struct KnobState {
    gesture: PanDoubleTap,
    /// The pan a held drag has reached. Each move adds to THIS rather than
    /// to the knob's `value`, which only catches up on the next view: two
    /// pointer moves inside one frame (a fast mouse) would otherwise both
    /// start from the same stale value, and the first would be lost. Seeded
    /// from `value` per drag.
    drag: Option<f64>,
}

impl<'a, M: Clone + 'a> From<StudioPanKnob<'a, M>> for Element<'a, M> {
    fn from(knob: StudioPanKnob<'a, M>) -> Self {
        let size = knob.size;
        let mut content = column![canvas_widget(PanKnobPainter {
            value: knob.value,
            accent: knob.accent,
        })
        .width(size)
        .height(size)]
        .align_x(Horizontal::Center);
        if knob.show_label {
            content = content.push(iced::widget::Space::new().height(2)).push(
                studio_text(pan_label(knob.value))
                    .size(crate::ui::core::theme::type_scale::AXIS)
                    .tabular()
                    .color(Studio::TEXT_FAINT)
                    .width(size + 8.0)
                    .align_x(Horizontal::Center),
            );
        }
        let (value, knob_keys) = (knob.value, knob.keys);
        let on_changed = Rc::new(knob.on_changed);
        let on_commit = knob.on_commit;
        let (typed_change, typed_commit) = (on_changed.clone(), on_commit.clone());
        let by_key = on_changed.clone();
        let steps = Steps::even(value, (-1.0, 1.0), PAN_STEPS, move |pan| by_key(pan))
            .on_end(on_commit.clone());
        let knob = Wrap::<M, KnobState>::new(
            content,
            Box::new(move |state, event, bounds, cursor, shell| {
                let now = tap_time();
                match event {
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                        if let Some(p) = cursor.position_over(bounds) {
                            state.gesture.press_on_value(p, now);
                            shell.capture_event();
                        }
                    }
                    Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                        if let Some(
                            Gesture::PanStart { by: delta, .. } | Gesture::PanUpdate(delta),
                        ) = pointer(cursor).and_then(|p| state.gesture.moved(p))
                        {
                            let next = pan_after_drag(
                                state.drag.unwrap_or(value),
                                f64::from(delta.x),
                                f64::from(delta.y),
                            );
                            state.drag = Some(next);
                            shell.publish(on_changed(next));
                        }
                    }
                    // What it lies in stands still while it is held: the
                    // knob goes by how far the pointer moved over it, and
                    // took a scroll for that.
                    Event::Mouse(mouse::Event::WheelScrolled { .. })
                        if state.gesture.is_pressed() =>
                    {
                        shell.capture_event();
                    }
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                        match state.gesture.release(now) {
                            Some(Gesture::PanEnd) => {
                                state.drag = None;
                                shell.publish(on_commit.clone());
                            }
                            Some(Gesture::DoubleTap) => {
                                shell.publish(on_changed(0.0));
                                shell.publish(on_commit.clone());
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }),
        )
        .interaction(Box::new(|_, bounds, cursor| {
            cursor
                .is_over(bounds)
                .then_some(mouse::Interaction::ResizingHorizontally)
        }));
        // What it is, as the controls beside it say theirs: in the
        // inspector it shows no label. A double click centres it.
        let typed = Ask::default();
        let reading = pan_label(value);
        let knob = material_tooltip(
            stop(knob).steps(steps).types(typed.clone()),
            with_reset_and_keys(PAN_TIP, knob_keys),
            6.0,
        )
        .with_ring(ring_tip(PAN_TIP, &reading));
        let set = move |pan| vec![typed_change(pan), typed_commit.clone()];
        typed_over(knob, reading, typed_value::pan, set, typed)
    }
}

/// How far a key turns the pan knob, fine and coarse: what its label reads as
/// 1 and 10.
const PAN_STEPS: (f64, f64) = (0.01, 0.1);

/// The pan knob's tooltip.
pub const PAN_TIP: &str = "Pan";

/// Paints the knob (`DESIGN.md`, Pan knob; drawn in a 26-unit box scaled
/// to the knob's size): a 270° track (radius 10, 2.2 wide, `#2A2A31`), the
/// value arc from the top (centre) to the value in `accent`, a 6.5 radius
/// cap (`#202026` with a `#34343D` rim) and a `TEXT_PRIMARY` pointer.
pub struct PanKnobPainter {
    pub value: f64,
    pub accent: Color,
}

/// The indicator's direction for a pan: [-1, 1] maps to [-135°, +135°] from
/// straight up, as `(sin, -cos)`.
pub fn pan_indicator(value: f64) -> Vector {
    let angle = value.clamp(-1.0, 1.0) * (3.0 * std::f64::consts::PI / 4.0);
    Vector::new(angle.sin() as f32, -(angle.cos() as f32))
}

/// The cap's fill and rim.
const KNOB_CAP: Color = Color::from_rgb8(0x20, 0x20, 0x26);
const KNOB_RIM: Color = Color::from_rgb8(0x34, 0x34, 0x3D);

impl<M> canvas::Program<M> for PanKnobPainter {
    type State = KeyedCache<(f64, [u32; 4])>;

    fn draw(
        &self,
        cache: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        use iced::widget::canvas::path::Arc;
        use iced::Radians;
        vec![cache.draw(
            renderer,
            bounds.size(),
            (self.value, color_key(self.accent)),
            |frame| {
                let unit = bounds.width.min(bounds.height) / 26.0;
                let c = Point::new(bounds.width / 2.0, bounds.height / 2.0);
                let arc = |from: f32, to: f32| {
                    Path::new(|b| {
                        b.arc(Arc {
                            center: c,
                            radius: 10.0 * unit,
                            start_angle: Radians(from),
                            end_angle: Radians(to),
                        });
                    })
                };
                let line = |color: Color, width: f32| {
                    Stroke::default()
                        .with_color(color)
                        .with_width(width * unit)
                        .with_line_cap(LineCap::Round)
                };
                // Angles from the +x axis, clockwise on screen: the top is -90°.
                let top = -std::f32::consts::FRAC_PI_2;
                let sweep = 0.75 * std::f32::consts::PI;
                frame.stroke(
                    &arc(top - sweep, top + sweep),
                    line(Studio::CONTROL_ACTIVE, 2.2),
                );
                let value = self.value.clamp(-1.0, 1.0) as f32;
                if value.abs() >= 0.01 {
                    let to = top + value * sweep;
                    let (from, to) = if value < 0.0 { (to, top) } else { (top, to) };
                    frame.stroke(&arc(from, to), line(self.accent, 2.2));
                }
                let cap = Path::circle(c, 6.5 * unit);
                frame.fill(&cap, KNOB_CAP);
                frame.stroke(
                    &cap,
                    Stroke::default().with_color(KNOB_RIM).with_width(unit),
                );
                let dir = pan_indicator(self.value);
                frame.stroke(
                    &Path::line(c, c + dir * (5.5 * unit)),
                    line(Studio::TEXT_PRIMARY, 1.6),
                );
            },
        )]
    }
}

// --------------------------------------------------------------------- fader

/// The fader's height.
pub const FADER_HEIGHT: f32 = 16.0;

/// The level a fader `width` wide reads at `dx` from its left edge.
pub fn fader_value_at(dx: f32, width: f32) -> f64 {
    (f64::from(dx) / f64::from(width)).clamp(0.0, 1.0)
}

/// `StudioFader`: a thin horizontal volume fader as wide as its parent
/// allows and 16 px tall, drawn as the design's slider with the track
/// header's 8 px knob (`controls::draw_thin_slider`: a 2 px track, the
/// neutral fill, the knob and its shadow).
///
/// It takes its pointer on contact, and a press held still before it slides
/// stays the fader's (as a tap racing a drag, a half-second hold on a take's
/// fader lost both to the lane's long-press reorder — the level had already
/// jumped on the press, and was never saved). A press on the knob holds it
/// where it was grabbed and moves nothing; a click elsewhere jumps the level
/// there (`controls::SliderGrip`). Every move while held sets the level from
/// there; the release commits, if the press changed the level. A double
/// click resets the level to 0 dB (1.0), as the mixer's faders do, which
/// its tooltip says ([`FADER_TIP`]).
pub fn studio_fader<'a, M>(
    value: f64,
    on_changed: impl Fn(f64) -> M + 'a,
    on_change_end: M,
) -> StudioFader<'a, M> {
    StudioFader {
        value: value.clamp(0.0, 1.0),
        on_changed: Box::new(on_changed),
        on_change_end,
        types: None,
        keys: KEYS_HINT,
    }
}

/// See [`studio_fader`].
pub struct StudioFader<'a, M> {
    value: f64,
    on_changed: Box<dyn Fn(f64) -> M + 'a>,
    on_change_end: M,
    types: Option<Ask>,
    keys: &'static str,
}

impl<M> StudioFader<'_, M> {
    /// Its tooltip says `keys` of how the arrow keys come to set it, not that
    /// Tab goes to it.
    pub fn keys(mut self, keys: &'static str) -> Self {
        self.keys = keys;
        self
    }

    /// Return asks for the field of the number beside it (`typed_value`), not
    /// for one over the fader.
    pub fn types(mut self, field: Ask) -> Self {
        self.types = Some(field);
        self
    }
}

impl<'a, M: Clone + 'a> From<StudioFader<'a, M>> for Element<'a, M> {
    fn from(f: StudioFader<'a, M>) -> Self {
        let on_changed = Rc::new(f.on_changed);
        let by_key = on_changed.clone();
        let steps = Steps::new(f.value, level_step, move |level| by_key(level))
            .on_end(f.on_change_end.clone());
        let (typed_change, typed_end) = (on_changed.clone(), f.on_change_end.clone());
        let fader = canvas_widget(Fader {
            value: f.value,
            on_changed: Box::new(move |level| on_changed(level)),
            on_change_end: f.on_change_end,
        })
        .width(Length::Fill)
        .height(FADER_HEIGHT);
        let beside = f.types.is_some();
        let typed = f.types.unwrap_or_default();
        let fader = stop(each(fader)).steps(steps).types(typed.clone());
        let fader = material_tooltip(fader, with_reset_and_keys(FADER_TIP, f.keys), 6.0);
        if beside {
            return fader.for_pointer().into();
        }
        let reading = minus_sign(format!("{} dB", fader_db(f.value)));
        let fader = fader.with_ring(ring_tip(FADER_TIP, &reading));
        let set = move |level| vec![typed_change(level), typed_end.clone()];
        typed_over(fader, reading, typed_level, set, typed)
    }
}

/// How far a key moves a fader, in dB: fine and coarse.
pub const LEVEL_STEPS: (f64, f64) = (0.5, 3.0);

/// The lowest level the keys stop at before a fader's bottom, off: under it
/// each step in dB is less than a pixel of its travel, and dozens of keys
/// would be left to press.
pub const LEVEL_LEAST_DB: f64 = -60.0;

/// The level `db` is as a fader has it, a linear gain.
pub fn level_of_db(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// The level a text says in dB ("−6 dB", "-6", "−∞"), at most 0 dB; off where
/// it would read as off ([`fader_db`]).
pub fn typed_level(text: &str) -> Option<f64> {
    let level = level_of_db(decibels(text)?.min(0.0));
    Some(if level <= OFF_LEVEL { 0.0 } else { level })
}

/// Where a key takes a fader's `level`, a linear gain up to 0 dB (1): by whole
/// [`LEVEL_STEPS`] of what it reads, in dB.
pub fn level_step(level: f64, step: Step) -> f64 {
    let db = 20.0 * level.log10();
    let to = match step {
        // (A thousandth: −60 dB comes back from its gain as −60.000000000001.)
        Step::Up | Step::FarUp if db < LEVEL_LEAST_DB - 1e-3 => LEVEL_LEAST_DB,
        step => {
            let (fine, coarse) = LEVEL_STEPS;
            even(f64::NEG_INFINITY, 0.0, fine, coarse)(db, step)
        }
    };
    if to < LEVEL_LEAST_DB {
        0.0
    } else {
        level_of_db(to)
    }
}

/// A level fader's tooltip's first line (the track headers', the mixer's).
pub const FADER_TIP: &str = "Volume";

struct Fader<'a, M> {
    value: f64,
    on_changed: Box<dyn Fn(f64) -> M + 'a>,
    on_change_end: M,
}

/// The level a studio fader's double click resets to: 0 dB.
pub const FADER_UNITY: f64 = 1.0;

/// Where a studio fader `width` wide draws its knob's centre for `value`:
/// at the level's place (`fader_value_at`'s inverse), held inside the ends.
pub fn fader_knob_x(value: f64, width: f32) -> f32 {
    let knob = super::controls::KNOB_SMALL;
    (value as f32 * width).clamp(knob / 2.0, (width - knob / 2.0).max(knob / 2.0))
}

impl<M: Clone> canvas::Program<Vec<M>> for Fader<'_, M> {
    type State = Drawn<super::controls::SliderGrip, f64>;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Vec<M>>> {
        let width = bounds.width;
        let set =
            |x: f32| canvas::Action::publish(vec![(self.on_changed)(fader_value_at(x, width))]);
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let p = cursor.position_over(bounds)?;
                // Held from the level's own place, which the knob is drawn
                // short of at the ends: the first move goes on from it.
                let pressed = state.press(
                    p,
                    p.x - bounds.x,
                    fader_knob_x(self.value, width),
                    self.value as f32 * width,
                    super::controls::KNOB_SMALL / 2.0 + super::controls::KNOB_GRAB_SLACK,
                );
                Some(match pressed {
                    Some(x) => set(x).and_capture(),
                    None => canvas::Action::capture(),
                })
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) if state.is_held() => {
                let p = pointer(cursor)?;
                state.moved(p, p.x - bounds.x).map(set)
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let reset = (self.on_changed)(FADER_UNITY);
                let messages = state
                    .release()?
                    .messages(Some(reset), self.on_change_end.clone());
                Some(if messages.is_empty() {
                    canvas::Action::capture()
                } else {
                    canvas::Action::publish(messages)
                })
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        vec![state
            .cache
            .draw(renderer, bounds.size(), self.value, |frame| {
                // The level reads at the pointer's x across the whole width
                // (`fader_value_at`); the knob is drawn there, held inside the ends.
                let knob = super::controls::KNOB_SMALL;
                let x = fader_knob_x(self.value, bounds.width);
                let shown = super::controls::thin_slider_value(x, bounds.width, knob);
                super::controls::draw_thin_slider(
                    frame,
                    bounds.size(),
                    shown,
                    knob,
                    super::controls::SLIDER_FILL,
                );
            })]
    }

    fn mouse_interaction(
        &self,
        _: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if cursor.is_over(bounds) {
            mouse::Interaction::ResizingHorizontally
        } else {
            mouse::Interaction::default()
        }
    }
}

// ------------------------------------------------------------------ readouts

/// `FixedWidthReadout(text, width: ..., style: ...)`: a value read out in a
/// fixed width beside its control, right-aligned, so the control keeps its
/// length as the value moves. One line always: a reading the font sets wider
/// than the box is scaled down (`FittedBox(fit: scaleDown)`), not wrapped
/// onto a second line ("1444" over "ms"). As the `FittedBox` did, it is laid
/// out at its size, unconstrained, and painted scaled by the box's width
/// over its own; the box is as tall as that scales its line
/// (`constrainSizeAndAttemptToPreserveAspectRatio`), right-aligned
/// (`Align(alignment: Alignment.centerRight, heightFactor: 1)`).
pub struct FixedWidthReadout {
    text: String,
    width: f32,
    size: f32,
    font: Font,
    color: Color,
    tabular: bool,
}

/// A readout of `text` `width` px wide, in a `size` px regular face of
/// `Studio.textSecondary` with proportional figures until restyled.
pub fn fixed_width_readout(text: impl Into<String>, width: f32, size: f32) -> FixedWidthReadout {
    FixedWidthReadout {
        text: text.into(),
        width,
        size,
        font: font::REGULAR,
        color: Studio::TEXT_SECONDARY,
        tabular: false,
    }
}

impl FixedWidthReadout {
    pub fn font(mut self, font: Font) -> Self {
        self.font = font;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// `fontFeatures: [FontFeature.tabularFigures()]`.
    pub fn tabular(mut self) -> Self {
        self.tabular = true;
        self
    }

    /// The reading laid out at `size` px, as `studio_text` sets it: a
    /// `Text` under the app's Material theme, its line height 1.
    fn line_at(&self, size: f32) -> (Arc<Buffer>, Size) {
        studio_text::line(
            &self.text,
            size,
            LineHeight::Relative(1.0),
            self.font,
            self.tabular,
        )
    }
}

/// The laid-out reading: its buffer, its extent as laid out, and the scale
/// it is painted at (1 unless it is wider than the box).
#[derive(Debug, Default, Clone)]
pub struct ReadoutState {
    buffer: Option<Arc<Buffer>>,
    extent: Size,
    scale: f32,
}

impl ReadoutState {
    /// The extent the reading is painted at: its own, scaled.
    fn drawn(&self) -> Size {
        Size::new(
            self.extent.width * self.scale,
            self.extent.height * self.scale,
        )
    }
}

/// `FittedBox(fit: BoxFit.scaleDown)` over a child of `child` size in a box
/// at most `width` wide: the scale it paints the child at, and its height
/// (`BoxConstraints.constrainSizeAndAttemptToPreserveAspectRatio`, in
/// `double`s: the width over the child's aspect ratio).
fn scale_down(child: Size, width: f32) -> (f32, f32) {
    if child.width <= width || child.width <= 0.0 {
        return (1.0, child.height);
    }
    let aspect = f64::from(child.width) / f64::from(child.height);
    let height = (f64::from(width) / aspect) as f32;
    (width / child.width, height)
}

impl<M> Widget<M, Theme, Renderer> for FixedWidthReadout {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.width), Length::Shrink)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ReadoutState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ReadoutState::default())
    }

    fn layout(&mut self, tree: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let (buffer, extent) = self.line_at(self.size);
        let (scale, height) = scale_down(extent, self.width);
        *tree.state.downcast_mut::<ReadoutState>() = ReadoutState {
            buffer: Some(buffer),
            extent,
            scale,
        };
        layout::Node::new(limits.resolve(
            Length::Fixed(self.width),
            Length::Shrink,
            Size::new(self.width, height),
        ))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<ReadoutState>();
        let Some(buffer) = &state.buffer else {
            return;
        };
        let bounds = layout.bounds();
        let origin = Point::new(bounds.x + bounds.width - state.drawn().width, bounds.y);
        let scale = state.scale;
        if scale == 1.0 {
            studio_text::draw_line(renderer, buffer, origin, self.color, *viewport);
            return;
        }
        // Painted as the `FittedBox` painted its child: the line as laid
        // out, under a scale about its top-left (each renderer rasterizes
        // its glyphs at the scaled size, as Skia did).
        let transformation =
            Transformation::translate(origin.x, origin.y) * Transformation::scale(scale);
        let viewport = Rectangle::new(
            Point::new(
                (viewport.x - origin.x) / scale,
                (viewport.y - origin.y) / scale,
            ),
            Size::new(viewport.width / scale, viewport.height / scale),
        );
        renderer.with_transformation(transformation, |renderer| {
            studio_text::draw_line(renderer, buffer, Point::ORIGIN, self.color, viewport);
        });
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_ref::<ReadoutState>();
        let bounds = layout.bounds();
        let size = state.drawn();
        let drawn = Rectangle::new(
            Point::new(bounds.x + bounds.width - size.width, bounds.y),
            size,
        );
        operation.text(None, drawn, &self.text);
    }
}

impl<'a, M: 'a> From<FixedWidthReadout> for Element<'a, M> {
    fn from(readout: FixedWidthReadout) -> Self {
        Element::new(readout)
    }
}

/// A number as a readout shows it, with a true minus sign (U+2212), as the
/// design sets every number: the hyphen sits low and narrow among tabular
/// figures, and a hyphen beside a minus read as two signs. Only a hyphen
/// that signs a number (a figure, a point or "∞" after it) is one; a
/// word's stays. A number that reads as zero keeps no sign, as
/// [`fader_db`] reads "0.0" from -0.05 dB up: a reading just under zero
/// ("-0.0", from -0.04) read "−0.0 dB".
pub fn minus_sign(text: impl Into<String>) -> String {
    let text = text.into();
    let mut out = String::with_capacity(text.len() + 2);
    let mut rest = text.as_str();
    while let Some(at) = rest.find('-') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let figures = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let number = &rest[..figures];
        let signs = !number.is_empty() || rest.starts_with('∞');
        let zero = number.contains(|c: char| c.is_ascii_digit())
            && number.bytes().all(|b| b == b'0' || b == b'.');
        if !signs {
            out.push('-');
        } else if !zero {
            out.push('\u{2212}');
        }
    }
    out.push_str(rest);
    out
}

/// A signed reading as a readout shows it, `digits` after the point: "+1.5",
/// "−1.5" with a true minus. One that reads as zero has no sign ("0.0"), as
/// a fader's has none: it read "+0.0", above zero by nothing, and just under
/// zero "−0.0". No reading (NaN, infinite) is a dash: signed, it
/// read "−NaN" or "+Infinity".
pub fn signed_fixed(v: f64, digits: usize) -> String {
    if !v.is_finite() {
        return "\u{2014}".to_string();
    }
    let figure = to_string_as_fixed(v.abs(), digits);
    let zero = figure.bytes().all(|b| b == b'0' || b == b'.');
    let sign = match (zero, v >= 0.0) {
        (true, _) => "",
        (false, true) => "+",
        (false, false) => "\u{2212}",
    };
    format!("{sign}{figure}")
}

/// The most a level can be and still read "−∞": −80 dB.
const OFF_LEVEL: f64 = 0.0001;

/// `FaderDbReadout.format`: a fader's linear gain in dB ("-14.0"; "0.0" from
/// -0.05 dB up; "-∞" at or below 0.0001).
pub fn fader_db(volume: f64) -> String {
    if volume <= OFF_LEVEL {
        return "-∞".to_string();
    }
    level_db(20.0 * volume.ln() / std::f64::consts::LN_10)
}

/// A level of up to 0 `db` as every readout has it: with one decimal.
pub fn level_db(db: f64) -> String {
    if db >= -0.05 {
        "0.0".to_string()
    } else {
        to_string_as_fixed(db, 1)
    }
}

/// The width of a [`fader_db_readout`]: in 40 px, every level below -10 dB
/// wrapped onto two lines in a font as wide as the system one; this box fits.
pub const FADER_DB_READOUT_WIDTH: f32 = 46.0;

/// `FaderDbReadout(volume)`: "−14.0 dB" in a 46 px box, 10 px w600
/// `Studio.textSecondary`, tabular figures.
pub fn fader_db_readout<'a, M: 'a>(volume: f64) -> Element<'a, M> {
    fixed_width_readout(
        minus_sign(format!("{} dB", fader_db(volume))),
        FADER_DB_READOUT_WIDTH,
        10.0,
    )
    .font(font::SEMIBOLD)
    .color(Studio::TEXT_SECONDARY)
    .tabular()
    .into()
}

// -------------------------------------------------------------------- toggle

/// How long [`studio_toggle`]'s thumb and color take to change.
pub const TOGGLE_ANIMATION: Duration = Duration::from_millis(120);

/// `StudioToggle`: an iOS-style on/off toggle used for mute/enable in the
/// mixer — 34 × 19, a 15 px white thumb, `activeColor` when on. The thumb
/// slides and the color changes over 120 ms, linear (its
/// `AnimatedContainer`).
pub fn studio_toggle<'a, M: Clone + 'a>(
    value: bool,
    on_changed: impl Fn(bool) -> M + 'a,
    active_color: Color,
) -> Element<'a, M> {
    let thumb =
        container(iced::widget::Space::new().width(15).height(15)).style(|_| container::Style {
            background: Some(Background::Color(Color::WHITE)),
            border: Border {
                radius: 7.5.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });
    let track = animated_container(thumb, TOGGLE_ANIMATION)
        .width(34)
        .height(19)
        .padding(2)
        .align((if value { 1.0 } else { -1.0 }, 0.0))
        .decoration(Decoration::fill(
            if value {
                active_color
            } else {
                Studio::TOGGLE_OFF
            },
            10.0,
        ));
    button(track)
        .padding(0)
        .style(bare_button)
        .ring_radius(10.0)
        .on_press(on_changed(!value))
        .into()
}

// ------------------------------------------------------------- icon buttons

/// `StudioRoundButton`: a round transport button (play / stop / record),
/// `size` (default 40) across; `on_tap: None` disables it.
pub struct StudioRoundButton<M> {
    icon: Icon,
    on_tap: Option<M>,
    color: Color,
    filled: bool,
    size: f32,
}

pub fn studio_round_button<M>(icon: Icon, on_tap: Option<M>) -> StudioRoundButton<M> {
    StudioRoundButton {
        icon,
        on_tap,
        color: Studio::ACCENT,
        filled: false,
        size: 40.0,
    }
}

impl<M> StudioRoundButton<M> {
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    pub fn filled(mut self, filled: bool) -> Self {
        self.filled = filled;
        self
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
}

impl<'a, M: Clone + 'a> From<StudioRoundButton<M>> for Element<'a, M> {
    fn from(b: StudioRoundButton<M>) -> Self {
        let enabled = b.on_tap.is_some();
        let (fill, border, glyph) = if b.filled {
            (
                alpha(b.color, if enabled { 1.0 } else { 0.3 }),
                None,
                Studio::BACKGROUND,
            )
        } else {
            (
                Studio::SURFACE_RAISED,
                Some(Studio::BORDER_STRONG),
                alpha(b.color, if enabled { 1.0 } else { 0.35 }),
            )
        };
        let size = b.size;
        let face = container(icons::icon(b.icon, size * 0.42, glyph))
            .center_x(size)
            .center_y(size)
            .style(move |_| container::Style {
                background: Some(Background::Color(fill)),
                border: Border {
                    color: border.unwrap_or(Color::TRANSPARENT),
                    width: if border.is_some() { 1.0 } else { 0.0 },
                    radius: (size / 2.0).into(),
                },
                shadow: Shadow::default(),
                ..container::Style::default()
            });
        button(face)
            .padding(0)
            .style(bare_button)
            .ring_radius(size / 2.0)
            .on_press_maybe(b.on_tap)
            .into()
    }
}

/// `StudioMiniButton`: a small icon button used in track headers
/// (`DESIGN.md`'s 20 px header buttons: 22 × 20, radius 4, a `CONTROL`
/// fill, `CONTROL_ACTIVE` under the pointer, a 12 px icon in `color`,
/// default `Studio::TEXT_SECONDARY`).
pub fn studio_mini_button<'a, M: Clone + 'a>(
    icon: Icon,
    on_tap: M,
    color: Color,
) -> Element<'a, M> {
    let face = container(icons::icon(icon, 12.0, color))
        .center_x(MINI_BUTTON.width)
        .center_y(MINI_BUTTON.height);
    button(face)
        .padding(0)
        .style(|_, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(if hovered {
                    Studio::CONTROL_ACTIVE
                } else {
                    Studio::CONTROL
                })),
                text_color: Studio::TEXT_PRIMARY,
                border: Border {
                    radius: crate::ui::core::theme::radius::SMALL.into(),
                    ..Border::default()
                },
                shadow: Shadow::default(),
                snap: true,
            }
        })
        .on_press(on_tap)
        .into()
}

/// A mini button's size.
pub const MINI_BUTTON: Size = Size::new(22.0, 20.0);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::core::widgets::gesture::testing::hand_in;
    use iced::widget::{center, container, row};
    use iced_test::simulator;
    use std::time::Instant;

    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        Pan(f64),
        Commit,
        Level(f64),
        End,
        Toggle(bool),
    }

    fn press() -> Event {
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
    }
    fn release() -> Event {
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
    }
    fn move_to(x: f32, y: f32) -> Event {
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(x, y),
        })
    }

    /// Drives a knob the way every strip wires it: `on_changed` feeds the new
    /// value straight back in — but only at the next view, so moves inside
    /// one frame see the same stale `value`.
    fn knob_at(value: f64) -> Element<'static, Msg> {
        center(studio_pan_knob(value, Msg::Pan, Msg::Commit)).into()
    }

    fn pans(messages: impl Iterator<Item = Msg>) -> Vec<f64> {
        messages
            .filter_map(|m| match m {
                Msg::Pan(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    // Regression guard: each move panned from the widget's value, which only
    // updates on rebuild, so two pointer moves inside one frame (a fast
    // mouse) both started from the same stale value and the first was lost.
    #[test]
    fn two_moves_inside_one_frame_both_count() {
        let mut ui = simulator(knob_at(0.0));
        let c = Point::new(512.0, 384.0);
        ui.point_at(c);
        // Three moves before any rebuild, the one that wins the pan the first:
        // swallowed, a quick drag's only one left the knob where it was.
        let _ = hand_in(
            &mut ui,
            [
                press(),
                move_to(c.x + 20.0, c.y),
                move_to(c.x + 28.0, c.y),
                move_to(c.x + 36.0, c.y),
                release(),
            ],
        );
        let messages: Vec<_> = ui.into_messages().collect();
        let p = pans(messages.clone().into_iter());
        assert!((p.last().unwrap() - 32.0 / 80.0).abs() < 1e-6, "{p:?}");
        assert_eq!(messages.last(), Some(&Msg::Commit));
    }

    #[test]
    fn each_drag_starts_from_the_value_as_it_is_now() {
        let c = Point::new(512.0, 384.0);
        let mut ui = simulator(knob_at(0.0));
        ui.point_at(c);
        let _ = hand_in(
            &mut ui,
            [
                press(),
                move_to(c.x + 20.0, c.y),
                move_to(c.x + 36.0, c.y),
                release(),
            ],
        );
        let first = pans(ui.into_messages());
        assert!((first.last().unwrap() - 32.0 / 80.0).abs() < 1e-6);

        // Changed elsewhere between drags (the inspector's knob for the same
        // channel, a sync): the next drag must not resume the last one's pan.
        let mut ui = simulator(knob_at(-0.5));
        ui.point_at(c);
        let _ = hand_in(
            &mut ui,
            [
                press(),
                move_to(c.x - 20.0, c.y),
                move_to(c.x - 28.0, c.y),
                release(),
            ],
        );
        let second = pans(ui.into_messages());
        assert!((second.last().unwrap() - (-0.5 - 24.0 / 80.0)).abs() < 1e-6);
    }

    #[test]
    fn a_vertical_drag_turns_the_knob_up_is_right() {
        let c = Point::new(512.0, 384.0);
        let mut ui = simulator(knob_at(0.0));
        ui.point_at(c);
        let _ = hand_in(
            &mut ui,
            [
                press(),
                move_to(c.x, c.y - 20.0),
                move_to(c.x, c.y - 36.0),
                release(),
            ],
        );
        let up = pans(ui.into_messages());
        assert!((up.last().unwrap() - 32.0 / 80.0).abs() < 1e-6, "{up:?}");
        let mut ui = simulator(knob_at(0.0));
        ui.point_at(c);
        let _ = hand_in(
            &mut ui,
            [
                press(),
                move_to(c.x, c.y + 20.0),
                move_to(c.x, c.y + 36.0),
                release(),
            ],
        );
        let down = pans(ui.into_messages());
        assert!(
            (down.last().unwrap() + 32.0 / 80.0).abs() < 1e-6,
            "{down:?}"
        );
        // Across still turns it as before.
        assert_eq!(pan_after_drag(0.0, 8.0, 0.0), 0.1);
    }

    // The press was read in the scrolled content's coordinates and the moves
    // in the window's: 1 px of drag in a scrolled mixer went hard left.
    #[test]
    fn a_scrolled_knob_and_fader_answer_as_at_rest() {
        use crate::ui::core::widgets::gesture::testing::assert_same_when_scrolled;
        let sent = assert_same_when_scrolled(
            Size::new(PAN_KNOB_SIZE + 8.0, 44.0),
            &[Point::new(17.0, 13.0)],
            || studio_pan_knob(0.2, Msg::Pan, Msg::Commit).into(),
        );
        assert!(sent.contains(&Msg::Pan(0.0)), "a double click: {sent:?}");
        // 44 of the 48 px along: 44 / 80 of the way from 0.2.
        let to = pan_after_drag(0.2, 44.0, 0.0);
        let panned = pans(sent.into_iter());
        assert!(panned.iter().any(|p| (p - to).abs() < 1e-6), "{panned:?}");
        // Its knob, and its track.
        let presses = [Point::new(101.0, 8.0), Point::new(40.0, 8.0)];
        let sent = assert_same_when_scrolled(Size::new(200.0, FADER_HEIGHT), &presses, || {
            studio_fader(0.5, Msg::Level, Msg::End).into()
        });
        assert!(sent.contains(&Msg::Level(FADER_UNITY)), "{sent:?}");
    }

    // A slow drag did nothing for the 4 px of a click and then jumped by
    // them: from C to R6, a fader by 2.5 %.
    #[test]
    fn a_slow_drag_goes_on_from_where_the_knob_and_the_fader_stand() {
        use crate::ui::core::widgets::gesture::testing::assert_goes_on;
        let drag = |view: Element<'static, Msg>, at: Point, path: &[iced::Vector]| {
            let mut ui = simulator(view);
            ui.point_at(at);
            let moves = path.iter().map(|by| move_to(at.x + by.x, at.y + by.y));
            let _ = hand_in(
                &mut ui,
                [press()].into_iter().chain(moves).chain([release()]),
            );
            ui.into_messages()
                .filter_map(|m| match m {
                    Msg::Pan(v) | Msg::Level(v) => Some(v),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let (across, up) = (iced::Vector::new(1.0, 0.0), iced::Vector::new(0.0, -1.0));
        for (value, far) in [(0.0, 60), (-0.6, 25), (0.6, 25)] {
            for way in [across, up] {
                assert_goes_on(value, way, 1.0 / 80.0, far, |path| {
                    drag(knob_at(value), Point::new(512.0, 384.0), path)
                });
            }
        }
        // The 200 px fader at 0.5, its knob held 3 px off its centre.
        assert_goes_on(0.5, across, 1.0 / 200.0, 100, |path| {
            drag(fader(), Point::new(103.0, 8.0), path)
        });
    }

    #[test]
    fn a_double_tap_re_centers_and_commits() {
        use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
        let c = Point::new(512.0, 384.0);
        let mut ui = simulator(knob_at(0.7));
        ui.point_at(c);
        // The second tap 400 ms after the first, on the clock the knob
        // times them by.
        let _ = handled_at(tick(), || ui.simulate([press(), release()]));
        let _ = handled_at(unhurried_tick(), || ui.simulate([press(), release()]));
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Msg::Pan(0.0), Msg::Commit]
        );
    }

    // 3 px of wobble panned 4 % off and saved it, and cost a double click its
    // reset.
    #[test]
    fn a_click_on_the_knob_that_wobbles_pans_nothing() {
        use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
        let c = Point::new(512.0, 384.0);
        let click = || {
            let wobble = [(3.0, 0.0), (0.0, 0.0), (0.0, -3.0), (2.0, 2.0)];
            let moves = wobble.map(|(dx, dy)| move_to(c.x + dx, c.y + dy));
            [press()].into_iter().chain(moves).chain([release()])
        };
        let mut ui = simulator(knob_at(0.0));
        ui.point_at(c);
        let _ = ui.simulate(click());
        assert!(ui.into_messages().next().is_none());
        let mut ui = simulator(knob_at(0.7));
        ui.point_at(c);
        let _ = handled_at(tick(), || ui.simulate(click()));
        let _ = handled_at(unhurried_tick(), || ui.simulate(click()));
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Msg::Pan(0.0), Msg::Commit]
        );
    }

    // A double click is on one spot: taps 10 px apart re-center nothing.
    #[test]
    fn two_taps_apart_leave_the_knob_alone() {
        use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
        for on in [7.0, 10.0] {
            let mut ui = simulator(knob_at(0.7));
            ui.point_at(Point::new(507.0, 384.0));
            let _ = handled_at(tick(), || ui.simulate([press(), release()]));
            ui.point_at(Point::new(507.0 + on, 384.0));
            let _ = handled_at(unhurried_tick(), || ui.simulate([press(), release()]));
            assert!(ui.into_messages().next().is_none(), "{on} px apart");
        }
    }

    // On a busy frame both clicks of a double click are handled in one
    // update, at one time: the 40 ms Flutter keeps between a double tap's
    // presses threw it away, and the knob was not re-centred.
    #[test]
    fn a_double_click_handled_in_one_frame_re_centers() {
        use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick};
        let c = Point::new(512.0, 384.0);
        let mut ui = simulator(knob_at(0.7));
        ui.point_at(c);
        let _ = handled_at(tick(), || {
            ui.simulate([press(), release(), press(), release()])
        });
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Msg::Pan(0.0), Msg::Commit]
        );
    }

    #[test]
    fn the_label_reads_left_center_right() {
        assert_eq!(pan_label(0.0), "C");
        assert_eq!(pan_label(0.004), "C");
        assert_eq!(pan_label(-0.25), "L25");
        assert_eq!(pan_label(1.0), "R100");
        assert_eq!(pan_label(0.005), "R1"); // rounds half away from zero
    }

    #[test]
    fn the_indicator_sweeps_270_degrees() {
        let up = pan_indicator(0.0);
        assert!(up.x.abs() < 1e-6 && (up.y + 1.0).abs() < 1e-6);
        let hard_right = pan_indicator(1.0);
        let r = std::f32::consts::FRAC_1_SQRT_2;
        assert!((hard_right.x - r).abs() < 1e-5 && (hard_right.y - r).abs() < 1e-5);
        assert_eq!(pan_indicator(3.0), pan_indicator(1.0));
    }

    fn fader() -> Element<'static, Msg> {
        // A 200 px fader at the window's left edge, as the Dart test sized it.
        container(row![
            container(studio_fader(0.5, Msg::Level, Msg::End)).width(200)
        ])
        .into()
    }

    #[test]
    fn the_fader_draws_the_design_s_slider_with_an_8_px_knob() {
        use crate::ui::core::widgets::animated::testing::{near, Frames};
        use crate::ui::core::widgets::controls::{SLIDER_FILL, SLIDER_TRACK};

        let mut window = Frames::new(Size::new(200.0, 16.0));
        window.frame(fader(), &[], Instant::now());
        // The 2 px track at the middle row: filled before the knob, plain
        // after it; the knob at half the width.
        assert!(near(window.pixel(Point::new(40.0, 7.0)), SLIDER_FILL));
        assert!(near(window.pixel(Point::new(160.0, 7.0)), SLIDER_TRACK));
        assert!(near(
            window.pixel(Point::new(100.0, 8.0)),
            Studio::TEXT_PRIMARY
        ));
        // Nothing above the track but the knob.
        assert!(!near(window.pixel(Point::new(40.0, 3.0)), SLIDER_FILL));
    }

    #[test]
    fn the_knob_draws_its_track_value_arc_cap_and_pointer() {
        use crate::ui::core::widgets::animated::testing::{near, Frames, BACKGROUND};

        let knob = |value: f64| -> Element<'static, Msg> {
            container(
                canvas_widget(PanKnobPainter {
                    value,
                    accent: Studio::TEXT_SECONDARY,
                })
                .width(26)
                .height(26),
            )
            .into()
        };
        let mut window = Frames::new(Size::new(26.0, 26.0));
        window.frame(knob(0.0), &[], Instant::now());
        // The track at the left of the ring (radius 10 from the centre),
        // the cap's middle under the pointer's root, the gap at the bottom.
        assert!(near(
            window.pixel(Point::new(3.0, 13.0)),
            Studio::CONTROL_ACTIVE
        ));
        assert!(
            near(window.pixel(Point::new(13.0, 23.0)), BACKGROUND),
            "the gap"
        );
        assert!(
            window.ink(Point::new(12.0, 8.0), Point::new(14.0, 11.0)) > 0xB0,
            "pointer"
        );
        // Panned hard left: the value arc lights the ring's left.
        window.frame(knob(-1.0), &[], Instant::now());
        assert!(near(
            window.pixel(Point::new(3.0, 13.0)),
            Studio::TEXT_SECONDARY
        ));
    }

    // A two-finger trackpad swipe pans the timeline; with the cursor over a
    // lane header's fader it reached the fader as a pan-zoom gesture and
    // jumped the take's volume.
    #[test]
    fn a_two_finger_trackpad_swipe_leaves_the_level_alone() {
        use crate::ui::core::widgets::pan_zoom::testing as pan_zoom;

        let mut ui = simulator(fader());
        ui.point_at(Point::new(100.0, 8.0));
        let swipe = pan_zoom::swipe(&[(-40.0, 0.0), (-80.0, 0.0)], Instant::now());
        pan_zoom::simulate(&mut ui, swipe);
        assert!(ui.into_messages().next().is_none());
    }

    #[test]
    fn a_mouse_drag_still_sets_the_level() {
        let mut ui = simulator(fader());
        ui.point_at(Point::new(100.0, 8.0));
        let _ = hand_in(
            &mut ui,
            [press(), move_to(120.0, 8.0), move_to(140.0, 8.0), release()],
        );
        let messages: Vec<_> = ui.into_messages().collect();
        let levels: Vec<f64> = messages
            .iter()
            .filter_map(|m| {
                if let Msg::Level(v) = m {
                    Some(*v)
                } else {
                    None
                }
            })
            .collect();
        assert!(!levels.is_empty());
        assert!(*levels.last().unwrap() > 0.5);
        assert_eq!(messages.iter().filter(|m| **m == Msg::End).count(), 1);
    }

    #[test]
    fn a_click_jumps_the_level_and_commits_it() {
        let mut ui = simulator(fader());
        ui.point_at(Point::new(50.0, 8.0));
        let _ = ui.simulate([press(), release()]);
        let messages: Vec<_> = ui.into_messages().collect();
        assert_eq!(messages.len(), 2);
        assert!(matches!(messages[0], Msg::Level(v) if (v - 0.25).abs() < 0.01));
        assert_eq!(messages[1], Msg::End);
    }

    // A press a little off the knob's centre jumped the level by the
    // difference, and a double click did nothing.
    #[test]
    fn a_press_on_the_knob_holds_it_where_it_was_grabbed() {
        // The knob of the 200 px fader at 0.5 is at x 100; pressed 3 px
        // right of its centre, then moved 24 px right: 20 past a click's 4.
        let mut ui = simulator(fader());
        ui.point_at(Point::new(103.0, 8.0));
        let _ = hand_in(&mut ui, [press(), move_to(127.0, 8.0), release()]);
        let messages: Vec<_> = ui.into_messages().collect();
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert!(matches!(messages[0], Msg::Level(v) if (v - 0.6).abs() < 1e-6));
        assert_eq!(messages[1], Msg::End);
        // A click on it, wobble and all, neither changes nor saves the
        // level; beside it, a click sets the level where it went down.
        let click = |x: f32| {
            let mut ui = simulator(fader());
            ui.point_at(Point::new(x, 8.0));
            let _ = hand_in(&mut ui, [press(), move_to(x + 3.0, 8.0), release()]);
            ui.into_messages().collect::<Vec<_>>()
        };
        assert_eq!(click(97.0), []);
        assert_eq!(click(50.0), [Msg::Level(0.25), Msg::End]);
    }

    #[test]
    fn a_double_click_resets_the_fader_to_0_db() {
        use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
        let mut ui = simulator(fader());
        ui.point_at(Point::new(100.0, 8.0));
        // 400 ms apart on the clock the fader times its clicks by.
        let _ = handled_at(tick(), || ui.simulate([press(), release()]));
        let _ = handled_at(unhurried_tick(), || ui.simulate([press(), release()]));
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Msg::Level(FADER_UNITY), Msg::End]
        );
        assert_eq!(fader_db(FADER_UNITY), "0.0");
    }

    /// Two quick clicks along the fader, meant for two levels, put it back
    /// at 0 dB, its loudest, where they came within 100 px and 300 ms, then
    /// within 24 px and a double click's interval: the second corrects the
    /// first, close by.
    #[test]
    fn two_quick_clicks_apart_on_the_fader_set_two_levels() {
        use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
        for on in [7.0, 12.0, 18.0, 23.0, 30.0] {
            for second_at in [tick, unhurried_tick] {
                let mut ui = simulator(fader());
                ui.point_at(Point::new(40.0, 8.0));
                let _ = handled_at(tick(), || ui.simulate([press(), release()]));
                ui.point_at(Point::new(40.0 + on, 8.0));
                let _ = handled_at(second_at(), || ui.simulate([press(), release()]));
                let set: Vec<_> = ui.into_messages().collect();
                assert!(
                    matches!(set[..], [Msg::Level(a), Msg::End, Msg::Level(b), Msg::End]
                        if a < b && b < 0.5),
                    "{on} px on: {set:?}"
                );
            }
        }
    }

    /// A click on the fader's knob, then a drag of it, put it at 0 dB and
    /// went on from there: the drag is from where it is.
    #[test]
    fn a_click_on_the_faders_knob_then_a_drag_moves_it_from_where_it_is() {
        use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
        let mut ui = simulator(fader());
        ui.point_at(Point::new(100.0, 8.0));
        let _ = handled_at(tick(), || ui.simulate([press(), release()]));
        let _ = handled_at(unhurried_tick(), || {
            hand_in(&mut ui, [press(), move_to(76.0, 8.0), release()])
        });
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Msg::Level(0.4), Msg::End]
        );
    }

    #[test]
    fn a_drag_past_the_ends_clamps() {
        assert_eq!(fader_value_at(-30.0, 200.0), 0.0);
        assert_eq!(fader_value_at(250.0, 200.0), 1.0);
        assert!((fader_value_at(50.0, 200.0) - 0.25).abs() < 1e-12);
    }

    #[test]
    fn a_key_steps_a_level_by_what_it_reads_in_db_down_to_off() {
        use Step::{Down, FarDown, FarUp, Least, Most, Up};
        let of = level_of_db;
        for (level, step, to) in [
            (1.0, Down, of(-0.5)),
            (1.0, FarDown, of(-3.0)),
            (1.0, Up, 1.0),
            (of(-8.73), Up, of(-8.5)),
            (of(-8.73), Down, of(-9.0)),
            (of(-8.73), FarUp, of(-6.0)),
            // The last level but off, both ways.
            (of(-59.5), Down, of(-60.0)),
            (of(-60.0), Down, 0.0),
            (of(-58.0), FarDown, of(-60.0)),
            (of(-60.0), FarDown, 0.0),
            (0.0, Down, 0.0),
            (0.0, Up, of(-60.0)),
            (0.0, FarUp, of(-60.0)),
            (of(-60.0), Up, of(-59.5)),
            // Dragged below it.
            (of(-70.0), Up, of(-60.0)),
            (of(-70.0), Down, 0.0),
            (of(-20.0), Least, 0.0),
            (0.0, Most, 1.0),
        ] {
            let got = level_step(level, step);
            assert!(
                (got - to).abs() < 1e-12,
                "{level}, {step:?}: {got}, not {to}"
            );
        }
    }

    #[test]
    fn fader_db_reads_like_dart() {
        assert_eq!(fader_db(1.0), "0.0");
        assert_eq!(fader_db(0.2), "-14.0");
        assert_eq!(fader_db(0.00011), "-79.2");
        assert_eq!(fader_db(0.0), "-∞");
        assert_eq!(fader_db(0.0001), "-∞");
        assert_eq!(fader_db(0.9945), "0.0"); // -0.048 dB
    }

    // A reading just under zero read "−0.0 dB" (H1−H2, the gap table,
    // Timbre), and a signed one "−0.0" where zero reads "0.0".
    #[test]
    fn a_reading_of_zero_has_no_minus() {
        assert_eq!(minus_sign("-14.0 dB"), "\u{2212}14.0 dB");
        assert_eq!(minus_sign("-0.05 dB"), "\u{2212}0.05 dB");
        assert_eq!(minus_sign("-∞ dB"), "\u{2212}∞ dB");
        assert_eq!(minus_sign("-0.0 dB"), "0.0 dB");
        assert_eq!(minus_sign("-0"), "0");
        assert_eq!(minus_sign("0.0"), "0.0");
        assert_eq!(minus_sign("-10 / -0.0"), "\u{2212}10 / 0.0");
        // A word's hyphen is no sign.
        assert_eq!(
            minus_sign("signal-to-noise -3 dB"),
            "signal-to-noise \u{2212}3 dB"
        );
        assert_eq!(signed_fixed(2.5, 1), "+2.5");
        assert_eq!(signed_fixed(-2.5, 1), "\u{2212}2.5");
        assert_eq!(signed_fixed(0.0, 1), "0.0");
        assert_eq!(signed_fixed(-0.04, 1), "0.0");
        assert_eq!(signed_fixed(-0.0, 0), "0");
        assert_eq!(signed_fixed(-0.06, 1), "\u{2212}0.1");
        for none in [f64::NAN, -f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(signed_fixed(none, 1), "\u{2014}", "{none}");
        }
    }

    /// The readout's text bounds, the readout boxed at the left edge.
    fn readout_text_bounds(readout: Element<'static, Msg>, text: &str) -> Rectangle {
        let mut ui = simulator(container(row![readout]));
        ui.find(text).expect("shown").bounds()
    }

    // In its 40 px box every level below -10 dB wrapped onto two lines
    // ("-14.0" over "dB") in a font as wide as the system one.
    #[test]
    fn the_db_readout_reads_on_one_line_inside_its_width_at_any_level() {
        for (volume, text) in [
            (1.0, "0.0 dB"),
            (0.2, "\u{2212}14.0 dB"),
            (0.00011, "\u{2212}79.2 dB"),
            (0.0, "\u{2212}∞ dB"),
        ] {
            let drawn = readout_text_bounds(fader_db_readout(volume), text);
            assert!(drawn.x >= -0.01, "{text}: {drawn:?}");
            assert!(
                ((drawn.x + drawn.width) - FADER_DB_READOUT_WIDTH).abs() < 0.01,
                "{text}"
            );
            // One line of a `Text` at the theme's height 1: 10 px.
            assert_eq!(drawn.height, 10.0, "{text} is one line");
        }
    }

    // The FX panel's 42 px value box: "1444 ms" (a delay time) set 42.3 px
    // wide in a font as wide as the system one and wrapped onto two lines.
    #[test]
    fn a_reading_wider_than_its_box_scales_down_onto_one_line() {
        let wide = fixed_width_readout("1444 ms 1444 ms", 42.0, 10.5);
        let drawn = readout_text_bounds(wide.into(), "1444 ms 1444 ms");
        assert!(drawn.x >= -0.01);
        assert!(((drawn.x + drawn.width) - 42.0).abs() < 0.05);
        assert!(drawn.height < 10.5, "scaled down, not wrapped");
    }

    #[test]
    fn a_scaled_down_box_keeps_its_child_s_aspect_ratio() {
        // Narrow enough: unscaled, its own height.
        assert_eq!(scale_down(Size::new(30.0, 11.0), 42.0), (1.0, 11.0));
        assert_eq!(scale_down(Size::new(42.0, 11.0), 42.0), (1.0, 11.0));
        // Too wide: scaled by the box's width over its own, as tall as
        // that makes it.
        let (scale, height) = scale_down(Size::new(84.0, 11.0), 42.0);
        assert_eq!(scale, 0.5);
        assert_eq!(height, 5.5);
        let (scale, height) = scale_down(Size::new(50.0, 11.0), 42.0);
        assert!((scale - 0.84).abs() < 1e-6, "{scale}");
        assert!((height - 9.24).abs() < 1e-5, "{height}");
    }

    /// The columns and rows `frames` drew ink in, in `size`: the first and
    /// last of each.
    fn inked(
        frames: &crate::ui::core::widgets::animated::testing::Frames,
        size: Size,
    ) -> Rectangle {
        let (mut left, mut top, mut right, mut bottom) = (f32::MAX, f32::MAX, 0.0_f32, 0.0_f32);
        for y in 0..size.height as usize {
            for x in 0..size.width as usize {
                let at = Point::new(x as f32, y as f32);
                let [r, g, b, _] = frames.pixel(at).into_rgba8();
                if r.max(g).max(b) > 40 {
                    left = left.min(at.x);
                    top = top.min(at.y);
                    right = right.max(at.x);
                    bottom = bottom.max(at.y);
                }
            }
        }
        Rectangle::new(
            Point::new(left, top),
            Size::new(right - left + 1.0, bottom - top + 1.0),
        )
    }

    // Flutter's `FittedBox` laid the reading out at its size and painted it
    // scaled, glyphs and all; it did not set it again in a smaller font.
    #[test]
    fn a_reading_wider_than_its_box_is_painted_scaled_as_laid_out() {
        use crate::ui::core::widgets::animated::testing::Frames;

        let text = "1444 ms 1444 ms";
        let (size, width) = (21.0, 84.0);
        // The app's fonts installed (as `Frames` does) before measuring.
        let window = Size::new(width + 16.0, 40.0);
        let mut scaled = Frames::new(window);
        let reading = fixed_width_readout(text, width, size).color(Color::WHITE);
        let (buffer, extent) = reading.line_at(size);
        let (scale, height) = scale_down(extent, width);
        assert!(scale < 0.75, "wider than its box: {extent:?}");
        let baseline = buffer.layout_runs().next().expect("a line").line_y;

        let t0 = Instant::now();
        let view = |width: f32| -> Element<'static, Msg> {
            container(row![
                fixed_width_readout(text, width, size).color(Color::WHITE)
            ])
            .padding(iced::Padding::ZERO.left(8.0).top(4.0))
            .into()
        };
        scaled.frame(view(width), &[], t0);
        let mut natural = Frames::new(Size::new(extent.width + 16.0, 40.0));
        natural.frame(view(extent.width.ceil() + 1.0), &[], t0);
        let scaled_ink = inked(&scaled, window);
        let natural_ink = inked(&natural, Size::new(extent.width + 16.0, 40.0));

        // As wide as the natural line's ink, scaled (to a pixel's AA).
        assert!(
            (scaled_ink.width - natural_ink.width * scale).abs() <= 1.5,
            "{scaled_ink:?} vs {natural_ink:?} × {scale}"
        );
        // Right-aligned in its box: its ink ends inside the box's right edge.
        assert!(
            scaled_ink.x + scaled_ink.width <= 8.0 + width + 0.5,
            "{scaled_ink:?}"
        );
        // The figures stand on the laid-out baseline, scaled, on its pixel
        // (the glyphs' origins rounded half up): their ink ends the row
        // above it.
        let baseline_row = (4.0 + baseline * scale + 0.5).floor();
        assert_eq!(
            scaled_ink.y + scaled_ink.height,
            baseline_row,
            "baseline {baseline} × {scale}: {scaled_ink:?}"
        );
        // The box is as tall as the scaled line.
        let drawn = readout_text_bounds(fixed_width_readout(text, width, size).into(), text);
        assert!(
            (drawn.height - height).abs() < 1e-4,
            "{drawn:?} vs {height}"
        );
        assert!((drawn.width - width).abs() < 1e-3, "{drawn:?}");
    }

    #[test]
    fn the_toggle_flips_its_value() {
        let mut ui = simulator(container(row![studio_toggle(
            false,
            Msg::Toggle,
            Studio::ACCENT
        )]));
        ui.point_at(Point::new(17.0, 9.0));
        let _ = ui.simulate([press(), release()]);
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Msg::Toggle(true)]
        );
    }

    #[test]
    fn the_toggle_slides_its_thumb_and_changes_color_over_120_ms() {
        use crate::ui::core::motion::Lerp;
        use crate::ui::core::widgets::animated::testing::{near, Frames, MS};
        use iced::time::Instant;

        let view = |value| studio_toggle(value, Msg::Toggle, Studio::ACCENT);
        let mut window = Frames::new(Size::new(40.0, 20.0));
        // The thumb's middle off (9.5), halfway (17) and on (24.5); the
        // track beside it.
        let (left, middle, right) = (
            Point::new(6.0, 9.0),
            Point::new(17.0, 9.0),
            Point::new(28.0, 9.0),
        );
        let at = |w: &Frames, p: Point, c: Color| near(w.pixel(p), c);
        let t0 = Instant::now();
        window.frame(view(false), &[], t0);
        assert!(at(&window, left, Color::WHITE) && at(&window, right, Studio::TOGGLE_OFF));
        assert!(window.frame(view(true), &[], t0));
        assert!(at(&window, left, Color::WHITE), "start");
        window.frame(view(true), &[], t0 + 60 * MS);
        assert!(at(&window, middle, Color::WHITE), "the thumb halfway");
        let track = Studio::TOGGLE_OFF.lerp(Studio::ACCENT, 0.5);
        assert!(at(&window, left, track), "the color halfway");
        assert!(!window.frame(view(true), &[], t0 + 120 * MS));
        assert!(
            at(&window, right, Color::WHITE) && at(&window, left, Studio::ACCENT),
            "end"
        );
    }

    #[test]
    fn a_round_button_without_a_tap_is_disabled() {
        let mut ui = simulator(container(row![Element::from(studio_round_button::<Msg>(
            Icon::Play,
            None
        ))]));
        ui.point_at(Point::new(20.0, 20.0));
        let _ = ui.simulate([press(), release()]);
        assert!(ui.into_messages().next().is_none());

        let mut ui = simulator(container(row![Element::from(studio_round_button(
            Icon::Play,
            Some(Msg::Commit)
        ))]));
        ui.point_at(Point::new(20.0, 20.0));
        let _ = ui.simulate([press(), release()]);
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), vec![Msg::Commit]);
    }

    // The inspector's pan knob, which shows no label, had no tooltip while
    // M and S beside it did.
    #[test]
    fn the_pan_knob_says_what_it_is_in_a_tooltip() {
        use crate::ui::core::widgets::material_tooltip::testing::shows_tip;
        let view = || -> Element<'static, Msg> {
            container(
                studio_pan_knob(0.0, Msg::Pan, Msg::Commit)
                    .size(24.0)
                    .show_label(false),
            )
            .padding(20)
            .into()
        };
        assert!(shows_tip(
            Size::new(200.0, 120.0),
            Point::new(32.0, 32.0),
            view
        ));
    }

    // A double click centred the pan knob and put a header's fader back at
    // 0 dB, and neither said so.
    #[test]
    fn the_pan_knob_and_the_fader_say_a_double_click_resets_them() {
        use crate::ui::core::widgets::controls::with_reset_hint;
        use crate::ui::core::widgets::material_tooltip::testing::tip_reads;
        let size = Size::new(240.0, 120.0);
        let knob =
            container(studio_pan_knob(0.0, Msg::Pan, Msg::Commit).show_label(false)).padding(20);
        assert!(tip_reads(
            size,
            Point::new(33.0, 33.0),
            knob,
            &with_reset_hint(PAN_TIP)
        ));
        let fader = container(studio_fader(0.5, Msg::Level, Msg::End))
            .padding(20)
            .width(200);
        assert!(tip_reads(
            size,
            Point::new(100.0, 20.0 + FADER_HEIGHT / 2.0),
            fader,
            &with_reset_hint(FADER_TIP)
        ));
    }

    /// A pan in the inspector and a take's level in its header show no number:
    /// the keys moved them blind, and Return did nothing.
    #[test]
    fn a_control_with_no_number_reads_and_is_typed_over_itself_with_the_ring() {
        use crate::ui::core::widgets::focus_ring::testing::{key, typed};
        use crate::ui::core::widgets::focus_traversal::page_scope;
        use crate::ui::core::widgets::focus_traversal::testing::Window;
        use crate::ui::core::widgets::material_tooltip::RING_TIP_WAIT;
        use iced::keyboard::key::Named;

        let value = std::cell::Cell::new((0.0, 0.5));
        let view = || {
            let (pan, level) = value.get();
            let knob = studio_pan_knob(pan, Msg::Pan, Msg::Commit).show_label(false);
            let fader = container(studio_fader(level, Msg::Level, Msg::End)).width(80);
            page_scope(container(iced::widget::column![knob, fader].spacing(60)).padding(60))
        };
        let mut window = Window::new(Size::new(300.0, 300.0), view);
        let tip = |window: &mut Window<_>, reads: &str| {
            window.wait::<Msg>(RING_TIP_WAIT);
            window.wait::<Msg>(Duration::from_millis(200));
            assert!(window.reads::<Msg>(&format!("{reads}\nPress Return to type a value")));
        };
        window.does::<Msg>(key(Named::Tab));
        tip(&mut window, "Pan: C");
        let ring = window.ring();
        assert_eq!(window.does(key(Named::ArrowLeft)), [Msg::Pan(-0.01)]);
        value.set((-0.01, 0.5));
        tip(&mut window, "Pan: L1");
        // The save of the run of keys is the first thing Return sends.
        assert_eq!(window.does(key(Named::Enter)), [Msg::Commit]);
        window.wait::<Msg>(Duration::ZERO);
        for key in typed("c") {
            window.does::<Msg>(key);
        }
        assert_eq!(window.does(key(Named::Enter)), [Msg::Pan(0.0), Msg::Commit]);
        assert_eq!(window.ring(), ring);

        window.does::<Msg>(key(Named::Tab));
        tip(&mut window, "Volume: \u{2212}6.0 dB");
        window.does::<Msg>(key(Named::Enter));
        window.wait::<Msg>(Duration::ZERO);
        for key in typed("0") {
            window.does::<Msg>(key);
        }
        assert_eq!(window.does(key(Named::Enter)), [Msg::Level(1.0), Msg::End]);
    }

    /// Review 26, 3: Return within the run of the arrow keys sends the run's
    /// save, so the view is built anew before it is drawn, with another `Ask`,
    /// and the field asked for never came up.
    #[test]
    fn return_soon_after_an_arrow_key_types_over_a_fader() {
        use crate::ui::core::widgets::focus_ring::testing::key;
        use crate::ui::core::widgets::focus_traversal::page_scope;
        use crate::ui::core::widgets::focus_traversal::testing::Window;
        use iced::keyboard::key::Named;

        let value = std::cell::Cell::new(0.5);
        let view = || {
            let fader = studio_fader(value.get(), Msg::Level, Msg::End);
            page_scope(container(fader).width(80))
        };
        let mut window = Window::new(Size::new(300.0, 300.0), view);
        window.does::<Msg>(key(Named::Tab));
        let sent = window.does(key(Named::ArrowDown));
        let [Msg::Level(level)] = sent[..] else {
            panic!("a step down: {sent:?}");
        };
        value.set(level);
        window.does::<Msg>(key(Named::Enter));
        let stops = window.stops::<Msg>();
        let typed = stops.iter().any(|stop| stop.field && stop.focused);
        assert!(typed, "its field: {stops:?}");
    }
}
