//! Material's `Tooltip` as the app's mouse met it on the desktop: a plain
//! text tip below its target (above it when only there it fits), kept 10 px
//! inside the window (theme's colors, `bodySmall`), shown while the pointer
//! is over the target.
//!
//! It comes and goes as `TooltipState` drove it: the pointer entering the
//! target fades it in over 150 ms; leaving, the tip stays for 100 ms (the
//! hover exit duration) and then fades out over 75 ms, both on
//! `Curves.fastOutSlowIn`; a press anywhere fades it out at once, and it
//! stays away until the pointer enters the target again. The pointer on the
//! tip itself does not hold it (Flutter's tip ignored the pointer). The
//! time comes from the window's frames, so a test injects it, and it asks
//! for frames only while it moves (or for one at the end of the exit
//! delay). The tip, its fill and its text, fades as one layer (the
//! `FadeTransition` around it: `opacity_layer::Effects`).
//!
//! What only its tip names, an icon or a knob, is named for the keyboard too:
//! the tip comes once the control has had the ring (`focus_ring`) for a
//! moment, stays while it has it, and goes as a key presses it. Tab on its way
//! elsewhere brings none up. It can read otherwise then
//! ([`MaterialTooltip::with_ring`]), or not come ([`MaterialTooltip::for_pointer`]).
//!
//! A name cut to fit its room ([`name_tooltip`]) has one only while it is
//! cut ([`MaterialTooltip::when_cut`]): then the tip reads it whole. A tip
//! can read otherwise while its target is cut
//! ([`MaterialTooltip::or_while_cut`]). A long text cut to fit
//! ([`text_tooltip`]: a lyric line, a note) has one that waits for the
//! pointer to rest on it and shows a bounded number of lines. A tip can
//! prefer to sit above its target ([`MaterialTooltip::above`]).

use std::time::Duration;

use crate::ui::core::text;
use crate::ui::core::text::isolated;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::keyboard::{self, key::Named};
use iced::time::Instant;
use iced::widget::container;
use iced::{
    mouse, window, Element, Event, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector,
};

use crate::ui::core::motion::{Controller, Curve, Status};
use crate::ui::core::theme;
use crate::ui::core::widgets::focus_ring;
use crate::ui::core::widgets::opacity_layer::Effects as _;
use crate::ui::core::widgets::studio_text;

/// How long the tip takes to fade in (`_fadeInDuration`).
pub const FADE_IN: Duration = Duration::from_millis(150);

/// How long it takes to fade out (`_fadeOutDuration`).
pub const FADE_OUT: Duration = Duration::from_millis(75);

/// How long it stays after the pointer leaves (`_defaultHoverExitDuration`).
pub const EXIT_DELAY: Duration = Duration::from_millis(100);

/// How wide a name's tip grows before it wraps.
pub const NAME_TIP_WIDTH: f32 = 280.0;

/// How wide a long text's tip ([`text_tooltip`]) grows before it wraps.
pub const TEXT_TIP_WIDTH: f32 = 320.0;

/// How many lines a long text's tip shows at most, the rest cut with an
/// ellipsis: a very long note's tip filled the window's height. Four times
/// the three lines a note's card shows; a tap opens it whole.
pub const TEXT_TIP_LINES: usize = 12;

/// How long the pointer rests on a long text before its tip comes. A name's
/// tip comes at once, as every Material tip does; a cut lyric line's came
/// at once too and covered the lines below it being synced.
pub const TEXT_TIP_WAIT: Duration = Duration::from_millis(500);

/// How long a control has the ring before its tip comes.
pub const RING_TIP_WAIT: Duration = TEXT_TIP_WAIT;

/// How far, in points, the pointer can drift from where a tip's wait began
/// and still be resting: a hand on a mouse or a trackpad is never quite
/// still, and each such drift started the wait again.
const RESTING_SLOP: f32 = 2.0;

/// `face`, which shows `name` cut to fit its room (a take's, a bus's, a
/// practice's, an interpretation's or a technique's, cut in the middle so
/// its end still tells it from its copy), with `name` whole in a tooltip
/// below it while it is cut.
pub fn name_tooltip<'a, M: 'a>(
    face: impl Into<Element<'a, M>>,
    name: impl Into<String>,
) -> Element<'a, M> {
    material_tooltip(face, name, 6.0)
        .max_width(NAME_TIP_WIDTH)
        .when_cut()
        .into()
}

/// `face`, which shows `name`, with what tells it from another of its name
/// in a tooltip after it ("Bus 1 · 2 takes"; `about`, as the menus that
/// list both say under each), cut or not: the two faces read the same.
/// [`name_tooltip`] where no other has the name.
pub fn told_apart_tooltip<'a, M: 'a>(
    face: impl Into<Element<'a, M>>,
    name: impl Into<String>,
    about: Option<&str>,
) -> Element<'a, M> {
    let name = name.into();
    match about {
        Some(about) => material_tooltip(face, told_apart(&name, about), 6.0)
            .max_width(NAME_TIP_WIDTH)
            .into(),
        None => name_tooltip(face, name),
    }
}

/// `name` and what tells it from another of its name, after it whichever
/// way the name reads.
fn told_apart(name: &str, about: &str) -> String {
    format!("{} \u{b7} {about}", isolated(name))
}

/// `face`, a long text cut to fit its room (a lyric line, a note), with
/// `text` whole in a tooltip below it while it is cut, as a name's is
/// ([`name_tooltip`]); but the tip waits for the pointer to rest on it
/// ([`TEXT_TIP_WAIT`]) and shows at most [`TEXT_TIP_LINES`] lines, so it
/// neither comes over what is read beside it as the pointer passes nor
/// fills the window.
pub fn text_tooltip<'a, M: 'a>(
    face: impl Into<Element<'a, M>>,
    text: impl Into<String>,
) -> MaterialTooltip<'a, M> {
    material_tooltip(face, text, 6.0)
        .max_width(TEXT_TIP_WIDTH)
        .max_lines(TEXT_TIP_LINES)
        .wait(TEXT_TIP_WAIT)
        .when_cut()
}

/// A tooltip reading `tip` below `target`, its top `gap` below the target's
/// bottom (Flutter's 24 px below the target's centre is `24 - height / 2`).
pub fn material_tooltip<'a, M: 'a>(
    target: impl Into<Element<'a, M>>,
    tip: impl Into<String>,
    gap: f32,
) -> MaterialTooltip<'a, M> {
    MaterialTooltip {
        target: target.into(),
        tip: tip.into(),
        gap,
        max_width: None,
        max_lines: None,
        wait: Duration::ZERO,
        when_cut: false,
        cut_tip: None,
        ring_tip: None,
        ring_within: false,
        for_pointer: false,
        for_ring: false,
        prefer_below: true,
    }
}

/// See the module docs.
pub struct MaterialTooltip<'a, M> {
    target: Element<'a, M>,
    tip: String,
    gap: f32,
    max_width: Option<f32>,
    max_lines: Option<usize>,
    wait: Duration,
    when_cut: bool,
    cut_tip: Option<String>,
    ring_tip: Option<String>,
    ring_within: bool,
    for_pointer: bool,
    for_ring: bool,
    prefer_below: bool,
}

impl<M> MaterialTooltip<'_, M> {
    /// Reads `tip` instead while the target has the keyboard's ring: what the
    /// pointer can do with it is no news then, its value may be.
    pub fn with_ring(mut self, tip: impl Into<String>) -> Self {
        self.ring_tip = Some(tip.into());
        self
    }

    /// [`Self::with_ring`], while any control in the target has the ring: what
    /// the keys do with each of them, clear of them all.
    pub fn with_ring_within(mut self, tip: impl Into<String>) -> Self {
        self.ring_within = true;
        self.with_ring(tip)
    }

    /// Comes for the pointer alone: the target's name and its value can be read
    /// beside it, and a tip there for as long as the keys move it would lie
    /// over what is under it.
    pub fn for_pointer(mut self) -> Self {
        self.for_pointer = true;
        self
    }

    /// Comes for the ring alone: what the keys do there, which is no news to
    /// the pointer.
    pub fn for_ring(mut self) -> Self {
        self.for_ring = true;
        self
    }

    /// Wraps the tip at `width`.
    pub fn max_width(mut self, width: f32) -> Self {
        self.max_width = Some(width);
        self
    }

    /// Shows at most `lines` lines of the tip, the last cut at its end with
    /// an ellipsis.
    pub fn max_lines(mut self, lines: usize) -> Self {
        self.max_lines = Some(lines);
        self
    }

    /// Fades the tip in only once the pointer has rested on the target for
    /// `wait` (none by default): each move over it starts the wait again.
    /// Counted from the pointer's entry (Flutter's `waitDuration`), a tip
    /// came under a pointer moving slowly along a long row, or resting
    /// there a while after a move.
    pub fn wait(mut self, wait: Duration) -> Self {
        self.wait = wait;
        self
    }

    /// Places the tip above the target, and below it only where only there
    /// it fits (Flutter's `preferBelow: false`): over what was read before
    /// the target rather than what is read after it.
    pub fn above(mut self) -> Self {
        self.prefer_below = false;
        self
    }

    /// Only while a text in the target is cut short (its ellipsis left
    /// some of it out, `studio_text::Cut`), as laid out: a name's whole
    /// text is no news where it shows whole.
    pub fn when_cut(mut self) -> Self {
        self.when_cut = true;
        self
    }

    /// Reads `tip` instead while a text in the target is cut short (as
    /// laid out, as for [`Self::when_cut`]): a chip whose tip says what a
    /// tap on it does can say too what it cut.
    pub fn or_while_cut(mut self, tip: impl Into<String>) -> Self {
        self.cut_tip = Some(tip.into());
        self
    }
}

impl<'a, M: 'a> From<MaterialTooltip<'a, M>> for Element<'a, M> {
    fn from(tooltip: MaterialTooltip<'a, M>) -> Self {
        let (max_width, max_lines) = (tooltip.max_width, tooltip.max_lines);
        let tip = |says: String| -> Element<'a, M> {
            // On the design's lines for its size (16 px): on iced's own
            // (1.3 of it, 14.3 px), a tip of several read tight.
            let line = Pixels(theme::type_scale::LINE);
            let says: Element<'a, M> = match max_lines {
                Some(lines) => studio_text::studio_text(says)
                    .size(theme::TOOLTIP_TEXT_SIZE)
                    .line_height(line)
                    .ellipsis(lines)
                    .into(),
                None => text(says)
                    .size(theme::TOOLTIP_TEXT_SIZE)
                    .line_height(line)
                    .into(),
            };
            let mut tip = container(says)
                .padding(theme::TOOLTIP_PADDING)
                .style(theme::tooltip);
            if let Some(width) = max_width {
                tip = tip.max_width(width);
            }
            tip.into()
        };
        Element::new(Tooltip {
            target: tooltip.target,
            tip: tip(tooltip.tip),
            cut_tip: tooltip.cut_tip.map(tip),
            ring_tip: tooltip.ring_tip.map(tip),
            ring_within: tooltip.ring_within,
            for_pointer: tooltip.for_pointer,
            for_ring: tooltip.for_ring,
            gap: tooltip.gap,
            wait: tooltip.wait,
            when_cut: tooltip.when_cut,
            prefer_below: tooltip.prefer_below,
        })
    }
}

struct Tooltip<'a, M> {
    target: Element<'a, M>,
    tip: Element<'a, M>,
    /// What it reads instead while the target's text is cut.
    cut_tip: Option<Element<'a, M>>,
    /// What it reads instead while the target has the ring.
    ring_tip: Option<Element<'a, M>>,
    ring_within: bool,
    for_pointer: bool,
    for_ring: bool,
    gap: f32,
    /// How long the pointer rests on the target before the tip comes.
    wait: Duration,
    when_cut: bool,
    /// Where the tip fits both ways (or neither): below the target, else
    /// above it ([`MaterialTooltip::above`]).
    prefer_below: bool,
}

impl<'a, M> Tooltip<'a, M> {
    /// The target and each of the tips, in the order of the tree's children.
    fn each(&self) -> impl Iterator<Item = &Element<'a, M>> {
        [&self.target, &self.tip]
            .into_iter()
            .chain(&self.cut_tip)
            .chain(&self.ring_tip)
    }
}

/// The tooltip's state: its `AnimationController` and what drives it.
struct State {
    fade: Controller,
    /// Whether the pointer is over the target.
    hovered: bool,
    /// Whether a press sent it away since the pointer entered.
    dismissed: bool,
    /// Whether the target has the ring.
    ringed: bool,
    /// Whether a key pressed it since the ring came to it.
    pressed: bool,
    /// Whether the tip that is up, or was last, came for the ring.
    for_ring: bool,
    /// Whether it has anything to say: always, or (`when_cut`) while the
    /// target's text was cut at its last layout.
    wanted: bool,
    /// Whether the target's text was cut at its last layout (looked for
    /// only `when_cut` or with a `cut_tip`).
    cut: bool,
    /// When the hover exit's delay runs out, while it runs.
    exit_at: Option<Instant>,
    /// The first frame with the pointer over the target since it entered
    /// or last moved there: a tip that waits counts from it.
    entered_at: Option<Instant>,
    /// The first frame with the ring on the target since it came there.
    ringed_at: Option<Instant>,
    /// Where the pointer was over the target when the wait last began (its
    /// entry, or a move past [`RESTING_SLOP`] from there).
    pointer: Option<Point>,
    /// The last frame's time.
    now: Option<Instant>,
}

impl State {
    /// The tip's opacity at the last frame.
    fn opacity(&self) -> f32 {
        self.now
            .map_or(0.0, |now| self.fade.curved(Curve::FastOutSlowIn, None, now))
    }

    /// Whether the tip is up at the last frame (coming, shown or going).
    fn is_up(&self) -> bool {
        self.now
            .is_some_and(|now| self.fade.status(now) != Status::Dismissed)
    }

    /// A frame at `at`: the tip heads where the pointer and the ring say, once
    /// the pointer has been over the target for `wait`, or the ring on it for
    /// [`RING_TIP_WAIT`].
    fn frame<M>(&mut self, at: Instant, wait: Duration, shell: &mut Shell<'_, M>) {
        let now = self.now.map_or(at, |was| was.max(at));
        self.now = Some(now);
        if !self.hovered {
            self.entered_at = None;
        }
        if !self.ringed {
            (self.ringed_at, self.pressed) = (None, false);
        }
        let showing = matches!(self.fade.status(now), Status::Forward | Status::Completed);
        let mut due = None;
        let for_pointer = self.hovered && !self.dismissed;
        let for_ring = self.ringed && !self.pressed;
        if self.wanted && (for_pointer || for_ring) {
            self.exit_at = None;
            let after = |on: bool, since: &mut Option<Instant>, wait| {
                on.then(|| *since.get_or_insert(now) + wait)
            };
            let ring = after(for_ring, &mut self.ringed_at, RING_TIP_WAIT);
            if showing {
                // It says then what it says for the ring: a knob's went on
                // telling how to come to it with the keys to who had.
                due = ring.filter(|at| *at > now);
            } else {
                let pointer = after(for_pointer, &mut self.entered_at, wait);
                let at = pointer.into_iter().chain(ring).min();
                if at.is_some_and(|at| at <= now) {
                    self.fade.forward(now);
                } else {
                    due = at;
                }
            }
            self.for_ring = ring.is_some_and(|at| at <= now);
        } else if showing {
            // The keyboard has gone on: a tip there still would name the wrong
            // one.
            if self.dismissed || self.for_ring {
                self.exit_at = None;
                self.fade.reverse(now);
            } else {
                let exit_at = *self.exit_at.get_or_insert(now + EXIT_DELAY);
                if exit_at <= now {
                    self.exit_at = None;
                    self.fade.reverse(exit_at);
                }
            }
        }
        if self.fade.is_animating(now) {
            shell.request_redraw();
        } else if let Some(at) = self.exit_at.or(due) {
            shell.request_redraw_at(at);
        }
    }
}

impl<M> Widget<M, Theme, Renderer> for Tooltip<'_, M> {
    fn size(&self) -> Size<Length> {
        self.target.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.target.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            fade: Controller::new(FADE_IN, FADE_OUT),
            hovered: false,
            dismissed: false,
            ringed: false,
            pressed: false,
            for_ring: false,
            wanted: !self.when_cut,
            cut: false,
            exit_at: None,
            entered_at: None,
            ringed_at: None,
            pointer: None,
            now: None,
        })
    }

    fn children(&self) -> Vec<Tree> {
        self.each().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        let children: Vec<_> = self.each().map(Element::as_widget).collect();
        tree.diff_children(&children);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = self
            .target
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        let cut = (self.when_cut || self.cut_tip.is_some())
            && studio_text::is_cut(
                &mut self.target,
                &mut tree.children[0],
                Layout::new(&node),
                renderer,
            );
        let state = tree.state.downcast_mut::<State>();
        state.wanted = !self.when_cut || cut;
        state.cut = cut;
        node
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
        let target = &tree.children[0];
        let ringed = if self.ring_within {
            focus_ring::shows() && focus_ring::has_ring_in(target)
        } else {
            !self.for_pointer && focus_ring::has_ring_on(target)
        };
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(Named::Space | Named::Enter),
                ..
            }) if state.ringed => {
                if !state.pressed {
                    state.pressed = true;
                    shell.request_redraw();
                }
            }
            Event::Window(window::Event::RedrawRequested(at)) => {
                state.ringed = ringed;
                // Something came over the target under a still pointer (a
                // dialog's barrier, which takes the pointer from what lies
                // beneath): the tip goes at once, as for a press, until the
                // pointer enters the target again. It stayed drawn over the
                // dimmed page until the pointer moved.
                if state.hovered && cursor.is_levitating() {
                    state.hovered = false;
                    state.dismissed = true;
                }
                let up = |state: &State| state.is_up().then_some(state.for_ring);
                let was_up = up(state);
                state.frame(*at, self.wait, shell);
                // The tip came or went with this frame, or says another
                // thing: the window laid its overlays out before the frame
                // and draws them after it, pairing each with a node of that
                // layout in turn. Without a new layout, a tip that came as
                // another went was drawn with the gone one's node (a toggle's
                // tip, a level deeper than a button's, with a leaf of it: the
                // app panicked).
                if up(state) != was_up {
                    shell.invalidate_layout();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(_)) => {
                if !state.dismissed {
                    state.dismissed = true;
                    shell.request_redraw();
                }
            }
            Event::Mouse(event) => {
                let hovered = !self.for_ring && cursor.is_over(layout.bounds());
                let pointer = cursor.position().filter(|_| hovered);
                if hovered != state.hovered {
                    state.hovered = hovered;
                    // A new entry: a press before it no longer counts, and a
                    // tip that waits waits afresh.
                    state.entered_at = None;
                    state.pointer = pointer;
                    if hovered {
                        state.dismissed = false;
                    }
                    shell.request_redraw();
                } else if hovered
                    && !self.wait.is_zero()
                    && state.wanted
                    && !state.dismissed
                    && !state.is_up()
                    && matches!(event, mouse::Event::CursorMoved { .. })
                    && pointer
                        .zip(state.pointer)
                        .is_none_or(|(at, rest)| at.distance(rest) > RESTING_SLOP)
                {
                    // A move over the target before its tip came: the tip
                    // waits for a rest, so it waits afresh, from here. Only
                    // where a tip can come: every move over a target with
                    // nothing to say, or after a press, asked for a frame.
                    state.entered_at = None;
                    state.pointer = pointer;
                    shell.request_redraw();
                }
            }
            _ => {}
        }
        self.target.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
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
        self.target.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.target
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.target.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        let Tree {
            state, children, ..
        } = tree;
        let state = state.downcast_ref::<State>();
        let (target_tree, tip_trees) = children.split_at_mut(1);
        let target = self.target.as_widget_mut().overlay(
            &mut target_tree[0],
            layout,
            renderer,
            viewport,
            translation,
        );
        let cuts = self.cut_tip.is_some();
        let n = match () {
            () if state.for_ring && self.ring_tip.is_some() => 1 + usize::from(cuts),
            () if state.cut && cuts => 1,
            () => 0,
        };
        let mut tips = [&mut self.tip]
            .into_iter()
            .chain(&mut self.cut_tip)
            .chain(&mut self.ring_tip)
            .zip(tip_trees);
        let (tip, tip_tree) = tips.nth(n).expect("a tooltip's tree holds its tips");
        let tip = state.is_up().then(|| {
            overlay::Element::new(Box::new(Tip {
                tip,
                tree: tip_tree,
                target: layout.bounds() + translation,
                gap: self.gap,
                prefer_below: self.prefer_below,
                opacity: state.opacity(),
            }))
        });
        match (target, tip) {
            (None, None) => None,
            (target, tip) => Some(
                overlay::Group::with_children(target.into_iter().chain(tip).collect()).overlay(),
            ),
        }
    }
}

/// Flutter's `positionDependentBox` as the tooltip calls it (10 px from
/// the window's edges): `vertical_offset` from the target's centre, below
/// it (`prefer_below`) or above it where it fits both ways or neither, else
/// on the side where it fits; across, centred on the target and kept 10 px
/// inside the window, or centred in it when it is too wide for that.
fn position_dependent_box(
    window: Size,
    tip: Size,
    target: Point,
    vertical_offset: f32,
    prefer_below: bool,
) -> Point {
    const MARGIN: f32 = 10.0;
    let fits_below = target.y + vertical_offset + tip.height <= window.height - MARGIN;
    let fits_above = target.y - vertical_offset - tip.height >= MARGIN;
    let below = if fits_above == fits_below {
        prefer_below
    } else {
        fits_below
    };
    let y = if below {
        (target.y + vertical_offset).min(window.height - MARGIN)
    } else {
        (target.y - vertical_offset - tip.height).max(MARGIN)
    };
    let flexible = window.width - tip.width;
    let x = if flexible <= 2.0 * MARGIN {
        flexible / 2.0
    } else {
        (target.x - tip.width / 2.0).clamp(MARGIN, flexible - MARGIN)
    };
    Point::new(x, y)
}

/// The tip, laid out by [`position_dependent_box`], at its opacity.
struct Tip<'a, 'b, M> {
    tip: &'b mut Element<'a, M>,
    tree: &'b mut Tree,
    target: Rectangle,
    gap: f32,
    prefer_below: bool,
    opacity: f32,
}

impl<M> overlay::Overlay<M, Theme, Renderer> for Tip<'_, '_, M> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        let node = self.tip.as_widget_mut().layout(
            self.tree,
            renderer,
            &layout::Limits::new(Size::ZERO, bounds),
        );
        // On whole pixels, so its outline's edges are crisp (and the layer
        // it fades in holds all of them).
        let size = node.size();
        let node = layout::Node::with_children(
            Size::new(size.width.ceil(), size.height.ceil()),
            node.children().to_vec(),
        );
        let at = position_dependent_box(
            bounds,
            node.size(),
            self.target.center(),
            self.target.height / 2.0 + self.gap,
            self.prefer_below,
        );
        node.move_to(Point::new(at.x.round(), at.y.round()))
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        let bounds = layout.bounds();
        let draw = |renderer: &mut Renderer| {
            self.tip
                .as_widget()
                .draw(self.tree, renderer, theme, style, layout, cursor, &bounds);
        };
        if self.opacity >= 1.0 {
            draw(renderer);
        } else if self.opacity > 0.0 {
            renderer.with_opacity_layer(bounds, self.opacity, draw);
        }
    }

    fn mouse_interaction(
        &self,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        mouse::Interaction::None
    }

    /// Its text, to whatever reads the window's (a test's find).
    fn operate(&mut self, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.tip
            .as_widget_mut()
            .operate(self.tree, layout, renderer, operation);
    }
}

/// What other modules' tests read of a tooltip.
#[cfg(test)]
pub mod testing {
    use iced::time::Instant;
    use iced::{Element, Point, Size};

    use crate::ui::core::theme::Studio;
    use crate::ui::core::widgets::animated::testing::{near, Frames, MS};

    /// How many pixels of `window`'s last frame are a tip's fill.
    fn tip_fill(window: &Frames, size: Size) -> usize {
        let mut n = 0;
        for y in 0..size.height as usize {
            for x in 0..size.width as usize {
                if near(
                    window.pixel(Point::new(x as f32, y as f32)),
                    Studio::SURFACE,
                ) {
                    n += 1;
                }
            }
        }
        n
    }

    /// Whether a tooltip comes once the pointer rests at `at` over `view`,
    /// drawn in a `size` window: its fill shows where it did not before.
    pub fn shows_tip<'a, M: 'a>(size: Size, at: Point, view: impl Fn() -> Element<'a, M>) -> bool {
        let mut window = Frames::new(size);
        let t0 = Instant::now();
        window.frame(view(), &[], t0);
        let before = tip_fill(&window, size);
        window.point_at(at);
        window.frame(view(), &[], t0 + 16 * MS);
        window.frame(view(), &[], t0 + 400 * MS);
        tip_fill(&window, size) > before + 40
    }

    /// How many pixels change between the frame the pointer comes to rest
    /// at `at` in (at `t`) and one after a tip's fade there: the tip's
    /// outline and text. Over a menu, on the tip's own fill, the fill
    /// [`shows_tip`] counts does not tell it.
    pub fn tip_change<'a, M: 'a>(
        window: &mut Frames,
        at: Point,
        view: impl Fn() -> Element<'a, M>,
        t: Instant,
    ) -> usize {
        window.point_at(at);
        window.frame(view(), &[], t);
        let entered = window.pixels().to_vec();
        window.frame(view(), &[], t + 400 * MS);
        entered
            .chunks(4)
            .zip(window.pixels().chunks(4))
            .filter(|(a, b)| a != b)
            .count()
    }

    /// Whether the tooltip that comes once the pointer rests at `at` over
    /// `view`, in a `size` window, reads `tip` (which nothing read
    /// before).
    pub fn tip_reads<'a, M: 'a>(
        size: Size,
        at: Point,
        view: impl Into<Element<'a, M>>,
        tip: &str,
    ) -> bool {
        use iced::{mouse, window, Event};
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), size, view);
        if ui.find(tip).is_ok() {
            return false;
        }
        let moved = Event::Mouse(mouse::Event::CursorMoved { position: at });
        let frame = |at| Event::Window(window::Event::RedrawRequested(at));
        let t0 = Instant::now();
        ui.point_at(at);
        let _ = ui.simulate([moved.clone(), moved, frame(t0), frame(t0 + 300 * MS)]);
        ui.find(tip).is_ok()
    }

    /// Whether a tooltip fades in once the pointer rests at `at` over
    /// `view`, drawn in a `size` window ([`tip_change`]): where it may lie
    /// over a menu. The pointer comes once `view` is on screen (a dialog
    /// gives what is in it no pointer before its third frame).
    pub fn tip_fades_in<'a, M: 'a>(
        size: Size,
        at: Point,
        view: impl Fn() -> Element<'a, M>,
    ) -> bool {
        tip_fades_in_after(std::time::Duration::ZERO, size, at, view)
    }

    /// [`tip_fades_in`] for a tip that waits: the pointer rests at `at` for
    /// `wait` first.
    pub fn tip_fades_in_after<'a, M: 'a>(
        wait: std::time::Duration,
        size: Size,
        at: Point,
        view: impl Fn() -> Element<'a, M>,
    ) -> bool {
        let mut window = Frames::new(size);
        let t0 = Instant::now();
        let shown = crate::ui::core::widgets::confirm_dialog::testing::first_frames(t0);
        for at in shown {
            window.frame(view(), &[], at);
        }
        let pointed = shown[2] + 16 * MS;
        if !wait.is_zero() {
            window.point_at(at);
            window.frame(view(), &[], pointed);
        }
        tip_change(&mut window, at, view, pointed + wait) > 200
    }
}

#[cfg(test)]
mod tests {
    use iced::widget::{container, Space};
    use iced::{Color, Point, Size};

    use super::*;
    use crate::ui::core::theme::Studio;
    use crate::ui::core::widgets::animated::testing::{near, over, Frames, BACKGROUND, MS};

    /// A 40 × 20 target at the top left, its tip 10 below it.
    fn view<'a>() -> Element<'a, ()> {
        container(material_tooltip(
            Space::new().width(40).height(20),
            "Tip",
            10.0,
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    /// Where the tip's fill shows (clear of its text): just inside its left
    /// edge, centred under the target.
    fn on_tip(window: &Frames) -> Color {
        // The tip is centred under the 40 px target and 20 + 10 down; its
        // left edge is somewhere left of the target's middle. Its padding
        // row (4 px tall) at the top is fill only.
        window.pixel(Point::new(20.0, 31.0))
    }

    fn tip_at(opacity: f32) -> Color {
        over(
            Color {
                a: Studio::SURFACE.a * opacity,
                ..Studio::SURFACE
            },
            BACKGROUND,
        )
    }

    #[test]
    fn it_fades_in_over_150_ms_under_the_pointer() {
        let mut window = Frames::new(Size::new(200.0, 100.0));
        let t0 = Instant::now();
        assert!(!window.frame(view(), &[], t0), "idle");
        assert!(near(on_tip(&window), BACKGROUND), "none");
        window.point_at(Point::new(20.0, 10.0));
        assert!(window.frame(view(), &[], t0), "asks for frames");
        assert!(near(on_tip(&window), BACKGROUND), "start");
        window.frame(view(), &[], t0 + 75 * MS);
        let middle = Curve::FastOutSlowIn.transform(0.5);
        assert!(near(on_tip(&window), tip_at(middle)), "middle");
        assert!(!window.frame(view(), &[], t0 + 150 * MS), "rests");
        assert!(near(on_tip(&window), tip_at(1.0)), "end");
    }

    #[test]
    fn it_stays_100_ms_after_the_pointer_leaves_then_fades_out_over_75_ms() {
        let mut window = Frames::new(Size::new(200.0, 100.0));
        let t0 = Instant::now();
        window.point_at(Point::new(20.0, 10.0));
        window.frame(view(), &[], t0);
        window.frame(view(), &[], t0 + 150 * MS);
        // Away (not over the tip either).
        window.point_at(Point::new(150.0, 80.0));
        let t1 = t0 + 200 * MS;
        assert!(!window.frame(view(), &[], t1), "waits for the exit delay");
        window.frame(view(), &[], t1 + 50 * MS);
        assert!(near(on_tip(&window), tip_at(1.0)), "still there");
        window.frame(view(), &[], t1 + 100 * MS);
        assert!(near(on_tip(&window), tip_at(1.0)), "start");
        window.frame(view(), &[], t1 + 100 * MS + Duration::from_micros(37_500));
        let middle = Curve::FastOutSlowIn.transform(0.5);
        assert!(near(on_tip(&window), tip_at(middle)), "middle");
        assert!(!window.frame(view(), &[], t1 + 175 * MS), "rests");
        assert!(near(on_tip(&window), BACKGROUND), "gone");
    }

    #[test]
    fn a_press_sends_it_away_at_once_until_the_pointer_enters_again() {
        let mut window = Frames::new(Size::new(200.0, 100.0));
        let t0 = Instant::now();
        window.point_at(Point::new(20.0, 10.0));
        window.frame(view(), &[], t0);
        window.frame(view(), &[], t0 + 150 * MS);
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let t1 = t0 + 200 * MS;
        window.frame(view(), &[press], t1);
        window.frame(view(), &[], t1 + 75 * MS);
        assert!(near(on_tip(&window), BACKGROUND), "gone, still hovered");
        assert!(!window.frame(view(), &[], t1 + 200 * MS), "and stays away");
        // Out and back in: it comes again.
        window.point_at(Point::new(150.0, 80.0));
        window.frame(view(), &[], t1 + 300 * MS);
        window.point_at(Point::new(20.0, 10.0));
        window.frame(view(), &[], t1 + 400 * MS);
        window.frame(view(), &[], t1 + 550 * MS);
        assert!(near(on_tip(&window), tip_at(1.0)), "back");
    }

    /// An icon's name could be read with the pointer alone. Going past it, the
    /// keyboard brings none up.
    #[test]
    fn it_comes_once_the_control_has_had_the_ring_for_a_moment() {
        use crate::ui::core::widgets::focus_ring::stop;
        use crate::ui::core::widgets::focus_ring::testing::key;
        use crate::ui::core::widgets::focus_traversal::page_scope;
        use crate::ui::core::widgets::focus_traversal::testing::Window;
        let control = || stop(Space::new().width(40).height(20)).press(vec![()]);
        let view = || {
            let named = material_tooltip(control(), "Loop", 6.0);
            let valued = material_tooltip(control(), "Pan\nDrag it", 6.0).with_ring("Pan: L20");
            let labeled = material_tooltip(control(), "Volume", 6.0).for_pointer();
            page_scope(iced::widget::column![named, valued, labeled].spacing(40))
        };
        let mut window = Window::new(Size::new(200.0, 300.0), view);
        let tips = |window: &mut Window<_>| {
            let all = ["Loop", "Pan: L20", "Pan\nDrag it", "Volume"];
            all.map(|tip| window.reads::<()>(tip))
        };
        let tab = |window: &mut Window<_>, after: Duration| {
            window.does::<()>(key(Named::Tab));
            window.wait::<()>(after);
            window.wait::<()>(200 * MS);
            tips(window)
        };
        assert_eq!(tab(&mut window, RING_TIP_WAIT), [true, false, false, false]);
        assert_eq!(tab(&mut window, RING_TIP_WAIT), [false, true, false, false]);
        assert_eq!(tab(&mut window, RING_TIP_WAIT), [false; 4]);
        assert_eq!(tab(&mut window, 100 * MS), [false; 4], "on its way");
        window.wait::<()>(RING_TIP_WAIT);
        window.wait::<()>(200 * MS);
        assert!(window.reads::<()>("Loop"));
        // Pressed, it goes, and stays away until the ring comes again.
        window.does(key(Named::Space));
        window.wait::<()>(200 * MS);
        window.wait::<()>(4 * RING_TIP_WAIT);
        assert!(!window.reads::<()>("Loop"));
        for _ in 0..3 {
            tab(&mut window, 10 * MS);
        }
        window.wait::<()>(RING_TIP_WAIT);
        window.wait::<()>(200 * MS);
        assert!(window.reads::<()>("Loop"));
        // With the ring, at once.
        window.does::<()>(key(Named::Escape));
        window.wait::<()>(FADE_OUT + MS);
        assert!(!window.reads::<()>("Loop"));
    }

    /// With the pointer's tip up as the ring came, it went on saying how to come
    /// there with the keys.
    #[test]
    fn a_tip_that_is_up_for_the_pointer_says_what_it_says_for_the_ring_once_that_rests() {
        use crate::ui::core::widgets::focus_ring::stop;
        use crate::ui::core::widgets::focus_ring::testing::key;
        use crate::ui::core::widgets::focus_traversal::page_scope;
        use crate::ui::core::widgets::focus_traversal::testing::Window;
        let mut window = Window::new(Size::new(200.0, 100.0), || {
            let control = stop(Space::new().width(40).height(20)).press(vec![()]);
            page_scope(material_tooltip(control, "Pan\nTab to it", 6.0).with_ring("Pan: L20"))
        });
        let reads = |window: &mut Window<_>| {
            ["Pan\nTab to it", "Pan: L20"].map(|tip| window.reads::<()>(tip))
        };
        let over = Point::new(20.0, 10.0);
        window.frames.point_at(over);
        window.does::<()>(iced::Event::Mouse(mouse::Event::CursorMoved {
            position: over,
        }));
        window.wait::<()>(200 * MS);
        assert_eq!(reads(&mut window), [true, false]);
        window.does::<()>(key(Named::Tab));
        window.wait::<()>(RING_TIP_WAIT - MS);
        assert_eq!(reads(&mut window), [true, false]);
        window.wait::<()>(2 * MS);
        assert_eq!(reads(&mut window), [false, true]);
        // The pointer still there, the ring gone.
        window.does::<()>(key(Named::Escape));
        window.wait::<()>(200 * MS);
        assert_eq!(reads(&mut window), [true, false]);
    }

    #[test]
    fn what_it_says_of_the_keys_comes_for_the_ring_alone() {
        use crate::ui::core::widgets::focus_ring::stop;
        use crate::ui::core::widgets::focus_ring::testing::key;
        use crate::ui::core::widgets::focus_traversal::page_scope;
        use crate::ui::core::widgets::focus_traversal::testing::Window;
        let mut window = Window::new(Size::new(200.0, 100.0), || {
            let control = stop(Space::new().width(40).height(20)).press(vec![()]);
            page_scope(material_tooltip(control, "Keys", 6.0).for_ring())
        });
        window.frames.point_at(Point::new(20.0, 10.0));
        window.wait::<()>(MS);
        window.wait::<()>(200 * MS);
        assert!(!window.reads::<()>("Keys"));
        window.does::<()>(key(Named::Tab));
        window.wait::<()>(RING_TIP_WAIT);
        window.wait::<()>(200 * MS);
        assert!(window.reads::<()>("Keys"));
    }

    #[test]
    fn a_dialog_over_a_still_pointer_sends_it_away_at_once() {
        // A layer over the target that takes the pointer, as a dialog's
        // barrier does (here a clear one), or none.
        let page = |covered: bool| -> Element<'_, ()> {
            let over: Element<'_, ()> = if covered {
                crate::ui::core::widgets::toolbar::window_backdrop(
                    Space::new().width(Length::Fill).height(Length::Fill),
                )
            } else {
                Space::new().width(Length::Fill).height(Length::Fill).into()
            };
            iced::widget::stack![view(), over].into()
        };
        let mut window = Frames::new(Size::new(200.0, 100.0));
        let t0 = Instant::now();
        window.point_at(Point::new(20.0, 10.0));
        window.frame(page(false), &[], t0);
        window.frame(page(false), &[], t0 + 150 * MS);
        assert!(near(on_tip(&window), tip_at(1.0)), "shown");
        // The dialog opens; the pointer does not move.
        let t1 = t0 + 200 * MS;
        window.frame_still(page(true), &[], t1);
        window.frame_still(page(true), &[], t1 + 75 * MS);
        assert!(near(on_tip(&window), BACKGROUND), "gone");
        // Closed again, the pointer still: it stays away.
        assert!(!window.frame_still(page(false), &[], t1 + 200 * MS));
        assert!(near(on_tip(&window), BACKGROUND));
    }

    // The practice toolbar panicked as the pointer went from Stop to Loop:
    // the window laid the overlays out with both tips up, then drew them
    // after Stop's had gone, so Loop's tip (a level deeper, in its
    // toggle's stack) was drawn with a leaf of Stop's node. With the two
    // tips at one depth, the new one was drawn where the old one had been.
    #[test]
    fn a_tip_that_comes_as_another_goes_is_drawn_with_its_own_layout() {
        for deeper in [true, false] {
            // Two 40 × 20 targets side by side, the second's tip a level
            // deeper (in a stack) or not.
            let view = || -> Element<'_, ()> {
                let second: Element<'_, ()> = if deeper {
                    iced::widget::stack![material_tooltip(
                        Space::new().width(40).height(20),
                        "Tip",
                        10.0,
                    )]
                    .into()
                } else {
                    material_tooltip(Space::new().width(40).height(20), "Tip", 10.0).into()
                };
                container(
                    iced::widget::row![
                        material_tooltip(Space::new().width(40).height(20), "Tip", 10.0),
                        second,
                    ]
                    .spacing(60),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
            };
            let under_first = Point::new(20.0, 31.0);
            let under_second = Point::new(120.0, 31.0);
            let mut window = Frames::new(Size::new(300.0, 100.0));
            let t0 = Instant::now();
            window.point_at(Point::new(20.0, 10.0));
            window.frame(view(), &[], t0);
            window.frame(view(), &[], t0 + 150 * MS);
            assert!(near(window.pixel(under_first), tip_at(1.0)), "the first");
            // Onto the second, then frames until the first is long gone.
            window.point_at(Point::new(120.0, 10.0));
            let t1 = t0 + 200 * MS;
            for k in 0..=20 {
                let at = t1 + 16 * k * MS;
                window.frame(view(), &[], at);
                if at - t1 > EXIT_DELAY + FADE_OUT {
                    assert!(
                        near(window.pixel(under_first), BACKGROUND),
                        "deeper {deeper}, {k}: the first's place is clear"
                    );
                }
                if at - t1 >= FADE_IN {
                    assert!(
                        near(window.pixel(under_second), tip_at(1.0)),
                        "deeper {deeper}, {k}: the second's tip under it"
                    );
                }
            }
        }
    }

    #[test]
    fn what_tells_a_name_apart_stands_after_it_whichever_way_it_reads() {
        assert_eq!(told_apart("Bus 1", "2 takes"), "Bus 1 · 2 takes");
        assert_eq!(
            told_apart("שיר 1", "2 takes"),
            "\u{2068}שיר 1\u{2069} · 2 takes"
        );
    }

    // A bus and its copy, cut at their end, read alike, with no tooltip.
    // A name's tip shows it whole where its face cut it, and only there.
    #[test]
    fn a_name_s_tip_shows_only_while_its_face_cuts_it() {
        use crate::ui::core::widgets::material_tooltip::testing::shows_tip;
        use crate::ui::core::widgets::studio_text::studio_text;

        let name = "Long Reverb Hall Bus Name copy";
        let view = |width: f32| {
            move || -> Element<'_, ()> {
                container(
                    container(name_tooltip(
                        studio_text(name).size(12).ellipsis_middle(),
                        name,
                    ))
                    .width(width),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
            }
        };
        let window = Size::new(400.0, 120.0);
        assert!(shows_tip(window, Point::new(20.0, 6.0), view(80.0)), "cut");
        assert!(
            !shows_tip(window, Point::new(20.0, 6.0), view(380.0)),
            "whole"
        );
    }

    #[test]
    fn its_fill_and_text_fade_as_one_layer() {
        // The tip all in, then halfway in: each pixel of it (its text on
        // its fill too) the first's at the fade's opacity, not the text at
        // it over the fill at it.
        let pixels = |window: &Frames| -> Vec<Color> {
            (24..44)
                .flat_map(|y| (0..60).map(move |x| (x, y)))
                .map(|(x, y)| window.pixel(Point::new(x as f32, y as f32)))
                .collect()
        };
        let mut window = Frames::new(Size::new(200.0, 100.0));
        let t0 = Instant::now();
        window.point_at(Point::new(20.0, 10.0));
        window.frame(view(), &[], t0);
        window.frame(view(), &[], t0 + 150 * MS);
        let full = pixels(&window);
        // Its text's ink, lighter than the fill, on it.
        let ink = full.iter().filter(|p| p.r > 0.5).count();
        assert!(ink > 10, "its text ({ink} pixels)");
        let mut window = Frames::new(Size::new(200.0, 100.0));
        window.point_at(Point::new(20.0, 10.0));
        window.frame(view(), &[], t0);
        window.frame(view(), &[], t0 + 75 * MS);
        let middle = Curve::FastOutSlowIn.transform(0.5);
        for (full, half) in full.iter().zip(pixels(&window)) {
            let layer = over(Color { a: middle, ..*full }, BACKGROUND);
            assert!(near(half, layer), "{half:?}, not {layer:?}");
        }
    }

    #[test]
    fn it_goes_above_its_target_when_only_there_it_fits() {
        // A 40 × 20 target on the window's bottom edge: below, the tip
        // would end past 10 px from it; above, it ends 10 px over the
        // target's top (24 px from its centre).
        let view = || -> Element<'_, ()> {
            container(material_tooltip(
                Space::new().width(40).height(20),
                "Tip",
                10.0,
            ))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(iced::alignment::Vertical::Bottom)
            .into()
        };
        let mut window = Frames::new(Size::new(200.0, 100.0));
        let t0 = Instant::now();
        window.point_at(Point::new(20.0, 90.0));
        window.frame(view(), &[], t0);
        window.frame(view(), &[], t0 + 150 * MS);
        assert!(
            near(window.pixel(Point::new(20.0, 68.0)), tip_at(1.0)),
            "above: its bottom padding"
        );
        assert!(near(window.pixel(Point::new(20.0, 72.0)), BACKGROUND));
    }

    #[test]
    fn it_is_placed_as_flutter_s_position_dependent_box_places_it() {
        let window = Size::new(200.0, 100.0);
        let tip = Size::new(30.0, 24.0);
        // Below, centred on the target.
        let below = position_dependent_box(window, tip, Point::new(100.0, 20.0), 20.0, true);
        assert_eq!(below, Point::new(85.0, 40.0));
        // Kept 10 px inside the window's sides.
        let left = position_dependent_box(window, tip, Point::new(5.0, 20.0), 20.0, true);
        assert_eq!(left.x, 10.0);
        let right = position_dependent_box(window, tip, Point::new(198.0, 20.0), 20.0, true);
        assert_eq!(right.x, 160.0);
        // No room below: above.
        let above = position_dependent_box(window, tip, Point::new(100.0, 80.0), 20.0, true);
        assert_eq!(above, Point::new(85.0, 36.0));
        // Room neither way: below, held 10 px above the bottom edge.
        let tall = Size::new(30.0, 90.0);
        let neither = position_dependent_box(window, tall, Point::new(100.0, 50.0), 20.0, true);
        assert_eq!(neither.y, 70.0);
        // Too wide for the margins: centred in the window.
        let wide = position_dependent_box(
            window,
            Size::new(185.0, 24.0),
            Point::new(5.0, 20.0),
            20.0,
            true,
        );
        assert_eq!(wide.x, 7.5);
        // Preferring above: above where it fits both ways, below only where
        // only there it fits.
        let middle = Point::new(100.0, 50.0);
        assert_eq!(
            position_dependent_box(window, tip, middle, 15.0, true).y,
            65.0
        );
        assert_eq!(
            position_dependent_box(window, tip, middle, 15.0, false).y,
            11.0
        );
        let top = Point::new(100.0, 20.0);
        assert_eq!(
            position_dependent_box(window, tip, top, 20.0, false).y,
            40.0
        );
    }

    // A tip that waits came once the pointer had been over its target for
    // the wait, however it moved there meanwhile: under a pointer moving
    // slowly along a long row, or resting on it a while after a move.
    #[test]
    fn a_tip_that_waits_comes_once_the_pointer_rests() {
        let view = || -> Element<'_, ()> {
            container(
                material_tooltip(Space::new().width(40).height(20), "Tip", 10.0)
                    .wait(Duration::from_millis(500)),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        };
        let mut window = Frames::new(Size::new(200.0, 100.0));
        let t0 = Instant::now();
        window.frame(view(), &[], t0);
        // Along the target for a second, a move every 200 ms.
        for i in 0..6u32 {
            window.point_at(Point::new(5.0 + 6.0 * i as f32, 10.0));
            window.frame(view(), &[], t0 + i * 200 * MS);
        }
        // 300 ms after the last move (each frame moves the pointer to where
        // it is, which is no move), the hand on the mouse drifting a point:
        // still a rest.
        window.point_at(Point::new(36.0, 11.0));
        window.frame(view(), &[], t0 + 1300 * MS);
        assert!(near(on_tip(&window), BACKGROUND), "still moving: none");
        // Rested for the wait since the last move: it comes.
        window.point_at(Point::new(35.0, 11.0));
        window.frame(view(), &[], t0 + 1500 * MS);
        window.frame(view(), &[], t0 + 1650 * MS);
        assert!(near(on_tip(&window), tip_at(1.0)), "rested: shown");
        // Once shown, a move over the target keeps it.
        window.point_at(Point::new(30.0, 12.0));
        window.frame(view(), &[], t0 + 1700 * MS);
        assert!(near(on_tip(&window), tip_at(1.0)), "kept");
    }

    // A tip of several lines stood on iced's own lines, 14.3 px for 11 px
    // text, tighter than any other text of its size in the app.
    #[test]
    fn a_tips_lines_are_the_designs_whether_it_is_clamped_or_not() {
        // How many rows show the tip's fill.
        let height = |says: &'static str, clamped: bool| {
            let view = || -> Element<'_, ()> {
                let tip = material_tooltip(Space::new().width(40).height(20), says, 10.0);
                container(if clamped { tip.max_lines(9) } else { tip })
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
            };
            let mut window = Frames::new(Size::new(200.0, 160.0));
            let t0 = Instant::now();
            window.point_at(Point::new(20.0, 10.0));
            window.frame(view(), &[], t0);
            window.frame(view(), &[], t0 + 150 * MS);
            (0..160)
                .filter(|&y| {
                    (0..200).any(|x| {
                        let at = Point::new(x as f32 + 0.5, y as f32 + 0.5);
                        near(window.pixel(at), tip_at(1.0))
                    })
                })
                .count()
        };
        for clamped in [false, true] {
            let one = height("One line", clamped);
            // The line, the 4 px above and below it, less the 1 px borders.
            assert_eq!(one, 16 + 2 * 4 - 2, "clamped: {clamped}");
            let three = height("One\ntwo\nthree", clamped);
            assert_eq!(three - one, 2 * 16, "clamped: {clamped}");
        }
    }

    // A tip that waits started its wait again at every move over its target,
    // and asked for a frame to do it: also over a cut-only tip's target that
    // was not cut, or after a press had sent the tip away, where no tip
    // could come, and for a drift of a fraction of a point.
    #[test]
    fn a_move_asks_for_a_frame_only_where_a_tip_can_come() {
        use crate::ui::core::widgets::animated::testing::{move_to, redraw};
        use crate::ui::song_practice_detail::widgets::mixer_shared::testing::{
            press, Frames as Events,
        };
        let view = |when_cut: bool| -> Element<'_, ()> {
            let tip = material_tooltip(Space::new().width(40).height(20), "Tip", 10.0)
                .wait(Duration::from_millis(500));
            container(if when_cut { tip.when_cut() } else { tip })
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        };
        // Whether the pointer moved to `to` asked for a frame.
        let moved = |window: &mut Events, when_cut: bool, to: Point| {
            window.run(view(when_cut), to, &[move_to(to)]).redraw
                == window::RedrawRequest::NextFrame
        };
        let t0 = Instant::now();
        let start = Point::new(10.0, 10.0);
        let mut window = Events::new(Size::new(200.0, 100.0));
        window.run(view(false), start, &[move_to(start), redraw(t0)]);
        assert!(
            !moved(&mut window, false, Point::new(11.0, 11.0)),
            "a drift"
        );
        assert!(moved(&mut window, false, Point::new(16.0, 10.0)), "a move");

        // Nothing to say: the target's text is not cut (it has none).
        let mut window = Events::new(Size::new(200.0, 100.0));
        window.run(view(true), start, &[move_to(start), redraw(t0)]);
        assert!(!moved(&mut window, true, Point::new(16.0, 10.0)), "not cut");

        // Sent away by a press, until the pointer enters again.
        let mut window = Events::new(Size::new(200.0, 100.0));
        window.run(view(false), start, &[move_to(start), redraw(t0)]);
        window.run(view(false), start, &[press()]);
        assert!(
            !moved(&mut window, false, Point::new(16.0, 10.0)),
            "pressed"
        );
    }
}
