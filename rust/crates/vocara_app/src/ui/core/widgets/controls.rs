//! The shared desktop controls of `rust/DESIGN.md` (Components): small,
//! precise, neutral controls in one scale, for every screen to build on.
//!
//! | Control | Builder | Size |
//! |---|---|---|
//! | Icon button | [`icon_button`] | 24 (panels) or 28 (toolbar) square |
//! | Toolbar group | [`ToolbarGroup`], [`group_button`], [`group_toggle`] | 30 tall, 34 wide buttons, 1 × 16 dividers |
//! | Ghost button | [`ghost_button`] | 22 tall |
//! | Pop-up button | [`popup_button`] | 22 tall, an up-down chevron |
//! | Primary / secondary button (dialogs) | [`primary_button`], [`secondary_button`] | 28 tall |
//! | Segmented control | [`segmented`] | 22 (20 in a lane bar) |
//! | Tab strip | [`tab_strip`], [`Tab`] | 20 / 22 / 24 by [`TabSize`] |
//! | Thin slider | [`thin_slider`] | 12 tall row, 2 px track, 10 or 8 px knob |
//! | Parameter row | [`parameter_row`] | 22 tall: 62 px label, control, 54 px value |
//! | Power button | [`power_button`] | 18 px circle |
//! | Switch (a setting on or off) | [`toggle_switch`] | 28 × 16 |
//! | M / S / R | [`msr_button`] | 22 × 18 |
//! | Section label | `cap_label` (sentence case, 11 px semibold) | |
//! | Fader and meters (mixer) | [`draw_fader`], [`draw_meter`] | 22 px column, 4 px meters |
//!
//! Every button here is the app's `button`, which Tab reaches as a click
//! does (`focus_ring`), and the slider, the fader and the knob take the arrow
//! keys there: what is made from them is used from the keyboard as it is.
//! A button's style sets its fill and its text colour by status; its label
//! and icon take that colour (they set none of their own,
//! [`line_icon_inherit`]), so the hover reaches both at once. Outlines are
//! iced borders, which iced draws inside the box: the inset 1 px outline
//! `DESIGN.md` asks for, taking no room. Icon-only buttons take a tooltip
//! ([`IconButton::tooltip`]); iced has no accessibility tree, so the tooltip
//! is the label a pointer user reads.
//!
//! Behaviour (what a press does, menus, drags) stays with the callers: the
//! pop-up button only looks like one; the menu it opens is its caller's.

use std::borrow::Cow;
use std::rc::Rc;
use std::time::Instant;

use iced::alignment::{Horizontal, Vertical};
use iced::border::Radius;
use iced::widget::canvas::{self, gradient, Frame, Geometry, Gradient, Path, Stroke};
use iced::widget::{canvas as canvas_widget, container, row, stack, Space};
use iced::{
    mouse, Background, Border, Color, Element, Length, Padding, Point, Rectangle, Renderer, Shadow,
    Size, Theme, Vector,
};

use super::each::each;
use super::focus_ring::{self, control, even, stop, Step, Steps};
use super::gesture::{drag_from, is_reset, pointer, tap_time};
use super::just_placed::{just_placed, just_placed_to_destroy, key_of};
use super::line_icon::{glyphs, line_icon_inherit, line_icon_stroked, Glyph};
use super::material_tooltip::{material_tooltip, told_apart_tooltip};
use super::painter::Drawn;
use super::studio_text::{line_width, studio_text, StudioText};
use super::typed_value::Ask;
use crate::ui::core::icons::{self, Icon};
use crate::ui::core::theme::{alpha, font, height, radius, type_scale, Studio};
use crate::ui::core::widgets::button::{self, button};

/// What an icon button shows: a line glyph (the design's own set) or a
/// glyph of the Lucide font.
#[derive(Debug, Clone, Copy)]
pub enum IconSource {
    Line(Glyph),
    Font(Icon),
}

impl From<Glyph> for IconSource {
    fn from(glyph: Glyph) -> Self {
        IconSource::Line(glyph)
    }
}

impl From<Icon> for IconSource {
    fn from(icon: Icon) -> Self {
        IconSource::Font(icon)
    }
}

/// `source` in a `size` box, in its parent's text colour.
fn inherit_icon<'a, M: 'a>(source: IconSource, size: f32) -> Element<'a, M> {
    match source {
        IconSource::Line(glyph) => line_icon_inherit(glyph, size).into(),
        IconSource::Font(icon) => icons::icon(icon, size, Color::TRANSPARENT)
            .style(|_| iced::widget::text::Style { color: None })
            .into(),
    }
}

/// A button style from its status: `(fill, text colour)` for it, its
/// radius, and an optional inset outline.
fn styled(fill: Option<Color>, text: Color, radius: f32, outline: Option<Color>) -> button::Style {
    button::Style {
        background: fill.map(Background::Color),
        text_color: text,
        border: Border {
            color: outline.unwrap_or(Color::TRANSPARENT),
            width: if outline.is_some() { 1.0 } else { 0.0 },
            radius: Radius::from(radius),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

fn is_hovered(status: button::Status) -> bool {
    matches!(status, button::Status::Hovered | button::Status::Pressed)
}

// -------------------------------------------------------------- icon button

/// An icon button's size (`DESIGN.md`: 24 in panels, 28 in the toolbar).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IconButtonSize {
    /// 24 square, radius 5, a 14 px icon.
    Panel,
    /// 28 square, radius 6, a 16 px icon.
    #[default]
    Toolbar,
}

impl IconButtonSize {
    /// The button's side.
    pub fn side(self) -> f32 {
        match self {
            IconButtonSize::Panel => height::PANEL_BUTTON,
            IconButtonSize::Toolbar => height::TOOLBAR_BUTTON,
        }
    }

    /// Its corner radius.
    pub fn radius(self) -> f32 {
        match self {
            IconButtonSize::Panel => radius::CONTROL,
            IconButtonSize::Toolbar => radius::WELL,
        }
    }

    /// Its icon box.
    pub fn icon(self) -> f32 {
        match self {
            IconButtonSize::Panel => super::line_icon::PANEL_SIZE,
            IconButtonSize::Toolbar => super::line_icon::TOOLBAR_SIZE,
        }
    }
}

/// An icon-only button (`DESIGN.md`, Icon button): transparent, the icon
/// in `TEXT_SECONDARY`; under the pointer a `HOVER` fill and the icon in
/// `TEXT_PRIMARY`; active (a toggle that is on) `TEXT_PRIMARY`, or
/// `ACCENT_BRIGHT` where it marks an enabled effect; disabled
/// `TEXT_DISABLED`. Build with [`icon_button`].
pub struct IconButton<'a, M> {
    icon: IconSource,
    drawn: Option<Element<'a, M>>,
    on_press: Option<M>,
    size: IconButtonSize,
    icon_size: Option<f32>,
    tooltip: Option<Cow<'a, str>>,
    hint: Option<&'static str>,
    active: bool,
    accent: bool,
    view_toggle: bool,
}

/// A 28 px toolbar icon button showing `icon`, pressing `on_press`.
pub fn icon_button<'a, M>(icon: impl Into<IconSource>, on_press: M) -> IconButton<'a, M> {
    IconButton {
        icon: icon.into(),
        drawn: None,
        on_press: Some(on_press),
        size: IconButtonSize::Toolbar,
        icon_size: None,
        tooltip: None,
        hint: None,
        active: false,
        accent: false,
        view_toggle: false,
    }
}

impl<'a, M> IconButton<'a, M> {
    /// The button's size.
    pub fn size(mut self, size: IconButtonSize) -> Self {
        self.size = size;
        self
    }

    /// A 24 px panel button.
    pub fn panel(self) -> Self {
        self.size(IconButtonSize::Panel)
    }

    /// The icon box, when not the size's own (15 in a dense toolbar).
    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = Some(size);
        self
    }

    /// `drawn` in the icon's place for now (a chevron on its way round): the
    /// button stays the one it is, with the ring if a key pressed it.
    pub fn drawn(mut self, drawn: impl Into<Element<'a, M>>) -> Self {
        self.drawn = Some(drawn.into());
        self
    }

    /// The tooltip naming what it does (every icon-only button has one).
    pub fn tooltip(mut self, tip: impl Into<Cow<'a, str>>) -> Self {
        self.tooltip = Some(tip.into());
        self
    }

    /// A line of the tooltip's own after what it does.
    pub fn hint(mut self, hint: &'static str) -> Self {
        self.hint = Some(hint);
        self
    }

    /// Shown as on: the icon in `TEXT_PRIMARY` on a [`TOGGLE_ON`] fill,
    /// under the pointer too ([`icon_button_fill`]). For a toggle that
    /// switches something in place (as mute does): every click switches it,
    /// a double click twice. One that opens or changes a view is a
    /// [`view_toggle`](Self::view_toggle).
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// A toggle that opens or changes a view or a mode (the lyrics' Edit and
    /// Sync), on or off: shown as [`active`](Self::active), and a click that
    /// switches it is not undone by its double click's second
    /// ([`view_toggle`]). One that switches something in place takes
    /// [`active`](Self::active), which holds no click.
    pub fn view_toggle(mut self, on: bool) -> Self {
        self.active = on;
        self.view_toggle = true;
        self
    }

    /// When active, the icon in `ACCENT_BRIGHT` (an enabled effect).
    pub fn accent(mut self, accent: bool) -> Self {
        self.accent = accent;
        self
    }

    /// Enabled or not: a disabled button takes no press.
    pub fn enabled(mut self, enabled: bool) -> Self {
        if !enabled {
            self.on_press = None;
        }
        self
    }
}

/// The fill behind a toggle that is on (`DESIGN.md`, Toggle): a selected
/// segment's, as a selected tab or segment shows it. `CONTROL_ACTIVE`, a
/// selected tab's on a panel, would hardly show on a toolbar group's
/// `SURFACE_RAISED` or next to the `HOVER` fill.
pub const TOGGLE_ON: Color = Studio::SEGMENT_SELECTED;

/// The fill of an icon button: [`TOGGLE_ON`] while it is on — under the
/// pointer too, as a selected tab keeps its fill, so a click on it shows at
/// once — else `HOVER` under the pointer.
pub fn icon_button_fill(status: button::Status, active: bool) -> Option<Color> {
    match status {
        _ if active => Some(TOGGLE_ON),
        button::Status::Disabled => None,
        _ if is_hovered(status) => Some(Studio::HOVER),
        _ => None,
    }
}

/// The icon colour of an icon button.
pub fn icon_button_color(status: button::Status, active: bool, accent: bool) -> Color {
    match status {
        button::Status::Disabled => Studio::TEXT_DISABLED,
        _ if active && accent => Studio::ACCENT_BRIGHT,
        _ if active || is_hovered(status) => Studio::TEXT_PRIMARY,
        _ => Studio::TEXT_SECONDARY,
    }
}

impl<'a, M: Clone + 'a> From<IconButton<'a, M>> for Element<'a, M> {
    fn from(b: IconButton<'a, M>) -> Self {
        let side = b.size.side();
        let corner = b.size.radius();
        let (active, accent, guarded) = (b.active, b.accent, b.view_toggle);
        let disabled = b.on_press.is_none();
        let icon_size = b.icon_size.unwrap_or(b.size.icon());
        let face = container(b.drawn.unwrap_or_else(|| inherit_icon(b.icon, icon_size)))
            .center_x(side)
            .center_y(side);
        let target = button(face)
            .padding(0)
            .width(side)
            .height(side)
            .on_press_maybe(b.on_press)
            .style(move |_, status| {
                styled(
                    icon_button_fill(status, active),
                    icon_button_color(status, active, accent),
                    corner,
                    None,
                )
            });
        let target = holding_presses(target, disabled);
        let target = if guarded {
            view_toggle(active, target)
        } else {
            target
        };
        match b.tooltip {
            // Below the button, its top 6 px clear of it; the tip is also
            // its label for the widget tree.
            Some(tip) => {
                let label = tip.into_owned();
                let tip = match b.hint {
                    Some(hint) => format!("{label}\n{hint}"),
                    None => label.clone(),
                };
                labelled(material_tooltip(target, tip, 6.0), label)
            }
            None => target,
        }
    }
}

/// `content` labelled `label` for the widget tree: it reports the label to
/// operations as the text over its bounds (what a test's `find` and
/// `click` read), as an icon-only button's accessibility label would name
/// it. It lays out, draws and takes input as `content` does.
pub fn labelled<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    label: impl Into<String>,
) -> Element<'a, M> {
    Element::new(Labelled {
        content: content.into(),
        label: label.into(),
    })
}

struct Labelled<'a, M> {
    content: Element<'a, M>,
    label: String,
}

impl<M> iced::advanced::Widget<M, Theme, Renderer> for Labelled<'_, M> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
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
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        operation.text(None, layout.bounds(), &self.label);
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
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

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, M, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

// ------------------------------------------------------------ toolbar group

/// The width of a button in a toolbar group.
pub const GROUP_BUTTON_WIDTH: f32 = 34.0;

/// A toolbar group (`DESIGN.md`: the transport, recording): 30 px tall,
/// radius 7, `SURFACE_RAISED` with an inset `BORDER_STRONG` outline, its
/// buttons 34 wide, subgroups split by 1 × 16 `GRID_STRONG` dividers.
pub struct ToolbarGroup<'a, M> {
    items: Vec<Element<'a, M>>,
}

impl<'a, M: 'a> ToolbarGroup<'a, M> {
    pub fn new() -> Self {
        ToolbarGroup { items: Vec::new() }
    }

    /// Adds a control (a [`group_button`], or any 30 px tall element).
    pub fn push(mut self, item: impl Into<Element<'a, M>>) -> Self {
        self.items.push(item.into());
        self
    }

    /// Adds a divider between two subgroups.
    pub fn divider(mut self) -> Self {
        self.items.push(group_divider());
        self
    }
}

impl<'a, M: 'a> Default for ToolbarGroup<'a, M> {
    fn default() -> Self {
        Self::new()
    }
}

/// A 1 × 16 `GRID_STRONG` divider, centred in a 30 px row.
pub fn group_divider<'a, M: 'a>() -> Element<'a, M> {
    container(
        container(Space::new())
            .width(1)
            .height(16)
            .style(|_| crate::ui::core::theme::boxed(Some(Studio::GRID_STRONG), 0.0, None)),
    )
    .center_y(height::TOOLBAR_GROUP)
    .into()
}

impl<'a, M: 'a> From<ToolbarGroup<'a, M>> for Element<'a, M> {
    fn from(group: ToolbarGroup<'a, M>) -> Self {
        container(row(group.items).align_y(Vertical::Center))
            .height(height::TOOLBAR_GROUP)
            .style(|_| {
                crate::ui::core::theme::boxed(
                    Some(Studio::SURFACE_RAISED),
                    radius::GROUP,
                    Some(Studio::BORDER_STRONG),
                )
            })
            .into()
    }
}

/// A button inside a [`ToolbarGroup`]: 34 × 30, transparent, a 15 px icon
/// in `TEXT_SECONDARY` (`TEXT_PRIMARY` under the pointer or when
/// `active`), with a tooltip.
pub fn group_button<'a, M: Clone + 'a>(
    icon: impl Into<IconSource>,
    tip: impl Into<String>,
    on_press: Option<M>,
    active: bool,
) -> Element<'a, M> {
    let icon = icon.into();
    let disabled = on_press.is_none();
    let face = container(inherit_icon(icon, super::line_icon::DENSE_SIZE))
        .center_x(GROUP_BUTTON_WIDTH)
        .center_y(height::TOOLBAR_GROUP);
    let target = button(face)
        .padding(0)
        .on_press_maybe(on_press)
        .style(move |_, status| styled(None, icon_button_color(status, active, false), 0.0, None));
    let tip: String = tip.into();
    labelled(
        material_tooltip(holding_presses(target, disabled), tip.clone(), 6.0),
        tip,
    )
}

/// `target`, the button of a toggle that opens or changes a view or a mode
/// (an editor, a panel, a tab, a fold-out), `on` or off: the second click of
/// the double click that switched it does not switch it back
/// ([`just_placed`], which a switch starts afresh). Double clicked, the
/// lyrics' Edit opened the editor and closed it again, and the Mixer tab
/// showed the mixer and hid it: such a control is double clicked to open
/// what it shows, and one left as it was looks as if it took no click. A
/// click once that double click is over switches it as ever. Inside the
/// tooltip, so the tooltip the press sent away stays away.
///
/// Not for a toggle that switches something in place and shows it on
/// itself (mute, solo, input monitoring, Loop, an effect's power, a
/// switch): it switches on every click, as AppKit's buttons, checkboxes and
/// switches and other audio apps' do. A quick second click there undoes a
/// misclick, and held, the backing stayed muted.
pub fn view_toggle<'a, M: 'a>(on: bool, target: impl Into<Element<'a, M>>) -> Element<'a, M> {
    just_placed(on, target)
}

/// `target`, the button that starts a take and, while one is in flight
/// (`taking`), ends it: the second click of the double click that ended a
/// take does not start another. Double clicked, Stop recording ended the
/// take and, where it had landed by the second click, armed a new one.
///
/// What holds that click ([`just_placed`]) is there only while no take is in
/// flight, and so comes in as one ends. While one is, every press counts at
/// once: a Record clicked by mistake is taken back by the click after it.
/// As it comes in the button's state starts afresh, so a press that came
/// down on Stop is not let go on Record. (The caller names it, for the
/// keyboard's ring to stay on it: `focus_ring::control`.)
pub fn take_toggle<'a, M: 'a>(taking: bool, target: impl Into<Element<'a, M>>) -> Element<'a, M> {
    if taking {
        target.into()
    } else {
        just_placed("no take", target)
    }
}

/// `target`, a button, taking every press over it while `disabled`, as a
/// disabled AppKit control keeps its clicks: iced's lets the press through,
/// and in a toolbar the window's gestures took it for the toolbar's empty
/// area (a double click on a greyed Play zoomed the window, a drag on it
/// moved the window). Enabled, the button takes its press itself. Always
/// wrapped, so the button keeps its state as it is enabled and disabled.
fn holding_presses<'a, M: 'a>(target: impl Into<Element<'a, M>>, disabled: bool) -> Element<'a, M> {
    super::wrap::Wrap::<M, ()>::new(
        target,
        Box::new(move |_, event, bounds, cursor, shell| {
            if disabled
                && matches!(event, iced::Event::Mouse(mouse::Event::ButtonPressed(_)))
                && cursor.is_over(bounds)
            {
                shell.capture_event();
            }
        }),
    )
    .into()
}

/// How far a [`group_toggle`]'s fill sits in from the button's edges: clear
/// of the group's rounded corners, as a segment sits in its control.
pub const TOGGLE_INSET: f32 = 3.0;

/// A [`group_button`] that stays on or off (Loop, Follow playhead, Input
/// monitoring). On, its icon in `TEXT_PRIMARY` sits on a [`TOGGLE_ON`] fill
/// [`TOGGLE_INSET`] in from its edges, radius 4 — under the pointer too, so
/// a click on it shows at once (the icon's colour alone did not change
/// while the pointer was over it). Off, it is a plain group button.
///
/// The fill is there on and off, clear while off: a click that toggles it
/// changes no widget, so the button and its tooltip keep their state. Off
/// as the bare button and on in a stack, each click made them anew, and the
/// tooltip the click had sent away came back at the next move.
///
/// Every click switches it: it is no [`view_toggle`].
pub fn group_toggle<'a, M: Clone + 'a>(
    icon: impl Into<IconSource>,
    tip: impl Into<String>,
    on_press: Option<M>,
    on: bool,
) -> Element<'a, M> {
    let toggle = group_button(icon, tip, on_press, on);
    let fill = container(
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| {
                crate::ui::core::theme::boxed(on.then_some(TOGGLE_ON), radius::SMALL, None)
            }),
    )
    .padding(TOGGLE_INSET)
    .width(GROUP_BUTTON_WIDTH)
    .height(height::TOOLBAR_GROUP);
    stack![fill, toggle].into()
}

// ------------------------------------------------------- text buttons

/// A ghost button (`DESIGN.md`: "New take", "New bus"): 22 px, radius 5,
/// transparent with an inset `BORDER_STRONG` outline, 11 px
/// `TEXT_PRIMARY` text after an optional 10 px glyph; a `HOVER` fill under
/// the pointer.
pub fn ghost_button<'a, M: Clone + 'a>(
    label: impl Into<Cow<'a, str>>,
    glyph: Option<Glyph>,
    on_press: Option<M>,
) -> Element<'a, M> {
    let mut content = row![].spacing(5).align_y(Vertical::Center);
    if let Some(glyph) = glyph {
        content = content.push(line_icon_inherit(glyph, 10.0));
    }
    content = content.push(label_text(label, type_scale::LABEL));
    button(container(content).center_y(Length::Fill))
        .padding(Padding::from([0, 8]))
        .height(height::CONTROL)
        .on_press_maybe(on_press)
        .style(|_, status| {
            let disabled = status == button::Status::Disabled;
            styled(
                (is_hovered(status) && !disabled).then_some(Studio::HOVER),
                if disabled {
                    Studio::TEXT_DISABLED
                } else {
                    Studio::TEXT_PRIMARY
                },
                radius::CONTROL,
                Some(Studio::BORDER_STRONG),
            )
        })
        .into()
}

/// A one-line label in the parent's text colour.
fn label_text<'a, M: 'a>(label: impl Into<Cow<'a, str>>, size: f32) -> Element<'a, M> {
    studio_text(label.into())
        .size(size)
        .line_height(iced::Pixels(type_scale::LINE))
        .ellipsis(1)
        .into()
}

/// A pop-up button's look (`DESIGN.md`: presets, interpretation, output,
/// send): 22 px, radius 5, `SURFACE_RAISED` with an inset `BORDER_STRONG`
/// outline, 11 px text, an up-down chevron in `TEXT_FAINT` on the right.
/// Build with [`popup_button`]; the menu it opens is the caller's.
///
/// Its label is mostly a name the user gave (a bus, an interpretation):
/// too long, it is cut in the middle, so a bus and its copy still read
/// apart ("Long … copy"), and shows whole in a tooltip.
pub struct PopupButton<'a, M> {
    label: Cow<'a, str>,
    on_press: Option<M>,
    width: Length,
    placeholder: bool,
    max_width: Option<f32>,
    about: Option<String>,
}

/// A pop-up button reading `label`, pressing `on_press` (`None`:
/// disabled), as wide as its label.
pub fn popup_button<'a, M>(
    label: impl Into<Cow<'a, str>>,
    on_press: Option<M>,
) -> PopupButton<'a, M> {
    PopupButton {
        label: label.into(),
        on_press,
        width: Length::Shrink,
        placeholder: false,
        max_width: None,
        about: None,
    }
}

impl<M> PopupButton<'_, M> {
    /// Its width (the chevron sits at its right end).
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// The label is a placeholder ("None"): `TEXT_SECONDARY`.
    pub fn placeholder(mut self, placeholder: bool) -> Self {
        self.placeholder = placeholder;
        self
    }

    /// At most `width` wide, however long its label: a longer label is
    /// ellipsized and the chevron keeps its place (a user-named item in a
    /// narrow pane).
    pub fn max_width(mut self, width: f32) -> Self {
        self.max_width = Some(width);
        self
    }

    /// What tells what it reads from another of its name, if one has it, in
    /// its tooltip ([`told_apart_tooltip`]).
    pub fn about(mut self, about: Option<String>) -> Self {
        self.about = about;
        self
    }
}

/// What a pop-up button's label leaves of its width: the padding (8 left,
/// 6 right), the 8 px gap and the 10 px chevron.
pub const POPUP_CHROME_WIDTH: f32 = 8.0 + 6.0 + 8.0 + 10.0;

impl<'a, M: Clone + 'a> From<PopupButton<'a, M>> for Element<'a, M> {
    fn from(b: PopupButton<'a, M>) -> Self {
        let placeholder = b.placeholder;
        let name = b.label.to_string();
        let face = studio_text(b.label)
            .size(type_scale::LABEL)
            .line_height(iced::Pixels(type_scale::LINE))
            .ellipsis_middle();
        let mut label = container(face).width(if matches!(b.width, Length::Shrink) {
            Length::Shrink
        } else {
            Length::Fill
        });
        if let Some(max) = b.max_width {
            label = label.max_width((max - POPUP_CHROME_WIDTH).max(0.0));
        }
        let content = row![
            label,
            line_icon_stroked(glyphs::UP_DOWN, 10.0, Studio::TEXT_FAINT, 1.0)
        ]
        .spacing(8)
        .align_y(Vertical::Center);
        let target = button(container(content).center_y(Length::Fill))
            .padding(Padding {
                top: 0.0,
                right: 6.0,
                bottom: 0.0,
                left: 8.0,
            })
            .width(b.width)
            .height(height::CONTROL)
            .on_press_maybe(b.on_press)
            .style(move |_, status| {
                let disabled = status == button::Status::Disabled;
                let text = if disabled {
                    Studio::TEXT_DISABLED
                } else if placeholder {
                    Studio::TEXT_SECONDARY
                } else {
                    Studio::TEXT_PRIMARY
                };
                styled(
                    Some(if is_hovered(status) && !disabled {
                        Studio::CONTROL_ACTIVE
                    } else {
                        Studio::SURFACE_RAISED
                    }),
                    text,
                    radius::CONTROL,
                    Some(Studio::BORDER_STRONG),
                )
            });
        told_apart_tooltip(target, name, b.about.as_deref())
    }
}

/// A dialog's primary action (`DESIGN.md`: at most one per screen): 28 px,
/// radius 6, filled `ACCENT` (`ACCENT_BRIGHT` under the pointer), 12 px
/// semibold `ON_ACCENT` text; disabled, a `CONTROL` fill and
/// `TEXT_DISABLED` text.
pub fn primary_button<'a, M: Clone + 'a>(
    label: impl Into<Cow<'a, str>>,
    on_press: Option<M>,
) -> Element<'a, M> {
    dialog_button(label, on_press, DialogButton::Primary)
}

/// A dialog's secondary action: 28 px, radius 6, transparent with an inset
/// `BORDER_STRONG` outline (a `HOVER` fill under the pointer), 12 px
/// medium `TEXT_PRIMARY` text.
pub fn secondary_button<'a, M: Clone + 'a>(
    label: impl Into<Cow<'a, str>>,
    on_press: Option<M>,
) -> Element<'a, M> {
    dialog_button(label, on_press, DialogButton::Secondary)
}

/// A destructive primary action (a delete's confirm): [`primary_button`]
/// filled with `RECORD`.
pub fn destructive_button<'a, M: Clone + 'a>(
    label: impl Into<Cow<'a, str>>,
    on_press: Option<M>,
) -> Element<'a, M> {
    dialog_button(label, on_press, DialogButton::Destructive)
}

/// The three dialog buttons' looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogButton {
    Primary,
    /// A primary one that does what cannot be undone.
    ForGood,
    Secondary,
    Destructive,
}

/// A dialog button's `(fill, text, outline)` at `status`.
pub fn dialog_button_colors(
    kind: DialogButton,
    status: button::Status,
) -> (Option<Color>, Color, Option<Color>) {
    let hovered = is_hovered(status);
    if status == button::Status::Disabled {
        return match kind {
            DialogButton::Secondary => (None, Studio::TEXT_DISABLED, Some(Studio::BORDER_STRONG)),
            _ => (Some(Studio::CONTROL), Studio::TEXT_DISABLED, None),
        };
    }
    match kind {
        DialogButton::Primary | DialogButton::ForGood => (
            Some(if hovered {
                Studio::ACCENT_BRIGHT
            } else {
                Studio::ACCENT
            }),
            Studio::ON_ACCENT,
            None,
        ),
        DialogButton::Destructive => (
            Some(if hovered {
                Studio::RECORD_TEXT
            } else {
                Studio::RECORD
            }),
            Studio::ON_ACCENT,
            None,
        ),
        DialogButton::Secondary => (
            hovered.then_some(Studio::HOVER),
            Studio::TEXT_PRIMARY,
            Some(Studio::BORDER_STRONG),
        ),
    }
}

/// A 28 px dialog button of `kind`. A destructive one, or one that does what
/// cannot be undone, takes no press of the run of clicks that brought it up
/// under the pointer (`last_press`), in whatever dialog.
pub fn dialog_button<'a, M: Clone + 'a>(
    label: impl Into<Cow<'a, str>>,
    on_press: Option<M>,
    kind: DialogButton,
) -> Element<'a, M> {
    let weight = if kind == DialogButton::Secondary {
        font::MEDIUM
    } else {
        font::SEMIBOLD
    };
    let label: Cow<'a, str> = label.into();
    let key = key_of(&label);
    let label = studio_text(label)
        .size(type_scale::BODY)
        .line_height(iced::Pixels(type_scale::LINE))
        .font(weight);
    let target = button(container(label).center_y(Length::Fill))
        .padding(Padding::from([0, 12]))
        .height(height::TOOLBAR_BUTTON)
        .on_press_maybe(on_press)
        .style(move |_, status| {
            let (fill, text, outline) = dialog_button_colors(kind, status);
            styled(fill, text, radius::WELL, outline)
        });
    match kind {
        DialogButton::Destructive | DialogButton::ForGood => just_placed_to_destroy(key, target),
        DialogButton::Primary | DialogButton::Secondary => target.into(),
    }
}

/// The label of one of a row of choices (a tab, a segment) at `size`: medium
/// while it is the one chosen (`on`), else regular, in the room it takes
/// medium. In its own, each choice moved the labels beside it by a pixel.
pub fn choice_label<'a>(label: impl Into<Cow<'a, str>>, size: f32, on: bool) -> StudioText<'a> {
    let label = label.into();
    let room = [font::REGULAR, font::MEDIUM]
        .map(|font| line_width(&label, size, font))
        .into_iter()
        .fold(0.0, f32::max);
    studio_text(label)
        .size(size)
        .line_height(iced::Pixels(type_scale::LINE))
        .font(if on { font::MEDIUM } else { font::REGULAR })
        .width(room)
        .wrapping(iced::widget::text::Wrapping::None)
}

// ------------------------------------------------------- segmented control

/// A segmented control (`DESIGN.md`): 22 px (20 in a lane bar), radius 6,
/// a `SEGMENTED` background with an inset `CONTROL_ACTIVE` outline and 2 px
/// of padding; the selected segment `SEGMENT_SELECTED`, radius 4,
/// `TEXT_PRIMARY` medium; the others transparent, `TEXT_SECONDARY`.
/// Selecting the selected segment again sends nothing.
pub fn segmented<'a, T, M>(
    options: &[(T, &'a str)],
    selected: T,
    on_select: impl Fn(T) -> M + 'a,
) -> Segmented<'a, M>
where
    T: Copy + PartialEq + 'a,
    M: Clone + 'a,
{
    Segmented {
        segments: options
            .iter()
            .map(|&(value, label)| (label, value == selected, on_select(value)))
            .collect(),
        height: height::CONTROL,
    }
}

/// See [`segmented`].
pub struct Segmented<'a, M> {
    segments: Vec<(&'a str, bool, M)>,
    height: f32,
}

impl<M> Segmented<'_, M> {
    /// Its height: 22, or 20 inside a lane bar.
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }
}

impl<'a, M: Clone + 'a> From<Segmented<'a, M>> for Element<'a, M> {
    fn from(s: Segmented<'a, M>) -> Self {
        let inner = s.height - 4.0;
        let segments = s.segments.into_iter().map(|(label, on, message)| {
            let text = choice_label(label, type_scale::LABEL, on);
            button(container(text).center_y(Length::Fill))
                .padding(Padding::from([0, 10]))
                .height(inner)
                .on_press_maybe((!on).then_some(message))
                .current(on)
                .style(move |_, status| {
                    if on {
                        styled(
                            Some(Studio::SEGMENT_SELECTED),
                            Studio::TEXT_PRIMARY,
                            radius::SMALL,
                            None,
                        )
                    } else {
                        styled(
                            None,
                            if is_hovered(status) {
                                Studio::TEXT_PRIMARY
                            } else {
                                Studio::TEXT_SECONDARY
                            },
                            radius::SMALL,
                            None,
                        )
                    }
                })
                .into()
        });
        container(row(segments).align_y(Vertical::Center))
            .padding(2)
            .height(s.height)
            .style(|_| {
                crate::ui::core::theme::boxed(
                    Some(Studio::SEGMENTED),
                    radius::WELL,
                    Some(Studio::CONTROL_ACTIVE),
                )
            })
            .into()
    }
}

// --------------------------------------------------------------- tab strip

/// A tab strip's size (`DESIGN.md`, Tabs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabSize {
    /// Lane tabs: 20 tall, 11 px, radius 4, 8 px padding.
    Lane,
    /// Dock tabs: 22 tall, 11 px, radius 4, 8 px padding.
    Dock,
    /// Panel tabs: 24 tall, 12 px, radius 5, 9 px padding.
    Panel,
}

impl TabSize {
    fn metrics(self) -> (f32, f32, f32, f32) {
        // (height, text, radius, padding)
        match self {
            TabSize::Lane => (height::MINI, type_scale::LABEL, radius::SMALL, 8.0),
            TabSize::Dock => (height::CONTROL, type_scale::LABEL, radius::SMALL, 8.0),
            TabSize::Panel => (height::PANEL_BUTTON, type_scale::BODY, radius::CONTROL, 9.0),
        }
    }
}

/// One tab of a [`tab_strip`]: sentence-case text, an optional 12 px line
/// glyph before it (the dock's "Mixer"), an optional count after it in
/// `TEXT_FAINT` ("Notes 4"), and whether a group divider comes before it.
pub struct Tab<'a, T> {
    pub value: T,
    pub label: Cow<'a, str>,
    pub icon: Option<Glyph>,
    pub count: Option<usize>,
    pub divider_before: bool,
}

/// The glyph box of a tab's icon ([`Tab::icon`]), and its gap to the label.
pub const TAB_ICON_SIZE: f32 = 12.0;
pub const TAB_ICON_GAP: f32 = 6.0;

/// A tab reading `label`.
pub fn tab<'a, T>(value: T, label: impl Into<Cow<'a, str>>) -> Tab<'a, T> {
    Tab {
        value,
        label: label.into(),
        icon: None,
        count: None,
        divider_before: false,
    }
}

impl<T> Tab<'_, T> {
    /// A line glyph before the label, in the label's colour.
    pub fn icon(mut self, glyph: Glyph) -> Self {
        self.icon = Some(glyph);
        self
    }

    /// A count after the label.
    pub fn count(mut self, count: usize) -> Self {
        self.count = Some(count);
        self
    }

    /// A group divider before it (the dock's groups).
    pub fn divided(mut self) -> Self {
        self.divider_before = true;
        self
    }
}

/// A strip of text tabs (`DESIGN.md`, Tabs): the selected one on a
/// `CONTROL_ACTIVE` fill in `TEXT_PRIMARY` medium, the others transparent in
/// `TEXT_SECONDARY` (`TEXT_PRIMARY` under the pointer), 2 px apart; a
/// divider is 1 × 14 `BORDER_STRONG` with 6 px either side. A tab's glyph
/// ([`Tab::icon`]) sits 6 px before its label, in the label's colour. A
/// press on a tab sends `on_select` with its value (the selected one too: a
/// caller may toggle).
pub fn tab_strip<'a, T, M>(
    tabs: Vec<Tab<'a, T>>,
    selected: Option<T>,
    size: TabSize,
    on_select: impl Fn(T) -> M + 'a,
) -> Element<'a, M>
where
    T: Copy + PartialEq + 'a,
    M: Clone + 'a,
{
    let (tall, text_size, corner, pad) = size.metrics();
    let mut strip = row![].spacing(2).align_y(Vertical::Center);
    for tab in tabs {
        if tab.divider_before {
            strip = strip.push(
                container(container(Space::new()).width(1).height(14).style(|_| {
                    crate::ui::core::theme::boxed(Some(Studio::BORDER_STRONG), 0.0, None)
                }))
                .padding(Padding::from([0, 6])),
            );
        }
        let on = selected == Some(tab.value);
        let mut label = row![].spacing(4).align_y(Vertical::Center);
        if let Some(glyph) = tab.icon {
            label = label.push(container(line_icon_inherit(glyph, TAB_ICON_SIZE)).padding(
                Padding {
                    right: TAB_ICON_GAP - 4.0,
                    ..Padding::ZERO
                },
            ));
        }
        label = label.push(choice_label(tab.label, text_size, on));
        if let Some(count) = tab.count {
            label = label.push(
                studio_text(count.to_string())
                    .size(text_size)
                    .line_height(iced::Pixels(type_scale::LINE))
                    .tabular()
                    .color(Studio::TEXT_FAINT),
            );
        }
        strip = strip.push(
            button(container(label).center_y(Length::Fill))
                .padding(Padding::from([0.0, pad]))
                .height(tall)
                .on_press(on_select(tab.value))
                .style(move |_, status| {
                    if on {
                        styled(
                            Some(Studio::CONTROL_ACTIVE),
                            Studio::TEXT_PRIMARY,
                            corner,
                            None,
                        )
                    } else {
                        styled(
                            None,
                            if is_hovered(status) {
                                Studio::TEXT_PRIMARY
                            } else {
                                Studio::TEXT_SECONDARY
                            },
                            corner,
                            None,
                        )
                    }
                }),
        );
    }
    strip.into()
}

// --------------------------------------------------------------- the slider

/// The thin slider's hit row.
pub const SLIDER_HEIGHT: f32 = 12.0;
/// Its track (2 px).
pub const SLIDER_TRACK: Color = Studio::CONTROL_ACTIVE;
/// The part of the track before the knob.
pub const SLIDER_FILL: Color = Color::from_rgb8(0x8A, 0x8A, 0x96);
/// That part when the slider's owner is off (a bypassed effect).
pub const SLIDER_FILL_OFF: Color = Color::from_rgb8(0x3A, 0x3A, 0x43);
/// The knob's diameter: 10, or 8 in a track header.
pub const KNOB: f32 = 10.0;
pub const KNOB_SMALL: f32 = 8.0;

/// A thin slider (`DESIGN.md`, Slider): a 12 px tall hit row, a 2 px track
/// in [`SLIDER_TRACK`], filled up to the knob in [`SLIDER_FILL`]
/// ([`SLIDER_FILL_OFF`] when its owner is off), a round `TEXT_PRIMARY` knob
/// with a 1 px drop shadow. `value` is 0 to 1; the knob's centre runs
/// between its radius in from each end.
///
/// A press takes the pointer. On the knob it holds the knob where it was
/// grabbed ([`SliderGrip`]), and the press alone moves nothing; elsewhere it
/// sets the value from the pointer's x. Every move while held sets it from
/// there; the release sends `on_release` once if the press changed the
/// value (where a caller commits). With [`ThinSlider::reset_to`], a double
/// click sets the value given as it ends, as the mixer's faders go back to
/// 0 dB, and sends its release.
/// Build with [`thin_slider`].
pub struct ThinSlider<'a, M> {
    value: f32,
    on_change: Box<dyn Fn(f32) -> M + 'a>,
    on_release: M,
    knob: f32,
    off: bool,
    height: f32,
    /// A bipolar slider's zero, which its fill runs from.
    origin: Option<f32>,
    /// The value a double click sets, if it sets one.
    reset: Option<f32>,
    /// What it is, its tooltip's first line ([`ThinSlider::tip`]).
    tip: Option<String>,
    /// What its tooltip says a double click does, if not [`RESET_HINT`]
    /// ([`ThinSlider::reset_hint`]).
    reset_hint: Option<&'static str>,
    /// Where a key takes its value ([`ThinSlider::by_key`]).
    next: Box<dyn Fn(f64, Step) -> f64 + 'a>,
    /// Where its value can be typed ([`ThinSlider::types`]).
    types: Option<Ask>,
}

/// The line a resettable slider's or knob's tooltip ends with: a double
/// click reset the take offset, a fader or a pan knob, and nothing said so.
pub const RESET_HINT: &str = "Double-click to reset";

/// The line after that: the arrow keys are a slider's while it has the
/// keyboard's ring, and not for the pointer being over it, so it says how it
/// comes by them.
pub const KEYS_HINT: &str = "Tab to it to use the arrow keys";

/// The tooltip of a slider or knob a double click resets: `tip` (what it
/// is, the tooltip's first line), then [`RESET_HINT`] on its own line and
/// [`KEYS_HINT`]. The one way every such control says it, a fader's, a knob's
/// or a send's.
pub fn with_reset_hint(tip: &str) -> String {
    with_reset_and_keys(tip, KEYS_HINT)
}

/// [`with_reset_hint`] for one of a group's, which Tab does not come to:
/// `keys` says how to.
pub fn with_reset_and_keys(tip: &str, keys: &str) -> String {
    with_keys_hint(&format!("{tip}\n{RESET_HINT}"), keys)
}

/// `tip`, then `keys` on its own line where Tab goes to controls: with the
/// system's setting off it would say what is not so.
pub fn with_keys_hint(tip: &str, keys: &str) -> String {
    if focus_ring::navigates() {
        format!("{tip}\n{keys}")
    } else {
        tip.to_string()
    }
}

/// What a control with no number beside it reads in its tooltip while it has the
/// keyboard's ring: its value after what it is, and that it can be typed.
pub fn ring_tip(name: &str, reading: &str) -> String {
    format!("{name}: {reading}\n{TYPE_HINT}")
}

/// [`ring_tip`]'s last line.
pub const TYPE_HINT: &str = "Press Return to type a value";

/// A thin slider at `value` (0 to 1).
pub fn thin_slider<'a, M>(
    value: f32,
    on_change: impl Fn(f32) -> M + 'a,
    on_release: M,
) -> ThinSlider<'a, M> {
    ThinSlider {
        value: value.clamp(0.0, 1.0),
        on_change: Box::new(on_change),
        on_release,
        knob: KNOB,
        off: false,
        height: SLIDER_HEIGHT,
        origin: None,
        reset: None,
        tip: None,
        reset_hint: None,
        next: Box::new(even(0.0, 1.0, 0.01, 0.1)),
        types: None,
    }
}

impl<'a, M> ThinSlider<'a, M> {
    /// Where a key takes its value (0 to 1) while it has the keyboard's ring
    /// (`focus_ring`), if not a hundredth of the way along or a tenth: a
    /// level's steps are in dB.
    pub fn by_key(mut self, next: impl Fn(f64, Step) -> f64 + 'a) -> Self {
        self.next = Box::new(next);
        self
    }

    /// Return, while it has the ring, asks for the field its value is typed in,
    /// which the number beside it turns into (`typed_value`).
    pub fn types(mut self, field: Ask) -> Self {
        self.types = Some(field);
        self
    }

    /// A key moves what it sets, from `least` at its left end to `most`, by
    /// `fine` or `coarse` of it.
    pub fn stepping(self, (least, most): (f64, f64), (fine, coarse): (f64, f64)) -> Self {
        let next = even(least, most, fine, coarse);
        self.by_key(move |at, step| {
            (next(least + at * (most - least), step) - least) / (most - least)
        })
    }

    /// The knob's diameter ([`KNOB`] or [`KNOB_SMALL`]).
    pub fn knob(mut self, diameter: f32) -> Self {
        self.knob = diameter;
        self
    }

    /// Its owner is off: the fill dims to [`SLIDER_FILL_OFF`].
    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    /// A taller hit row (the knob stays centred).
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// A bipolar slider: the fill runs from `origin` (its zero, 0 to 1
    /// along the track) to the knob, either way, not from the left end.
    pub fn origin(mut self, origin: f32) -> Self {
        self.origin = Some(origin.clamp(0.0, 1.0));
        self
    }

    /// A double click sets `value` (a level's 0 dB), as a press would; its
    /// tooltip says so ([`with_reset_hint`]).
    pub fn reset_to(mut self, value: f32) -> Self {
        self.reset = Some(value.clamp(0.0, 1.0));
        self
    }

    /// A tooltip reading `tip` (what the slider is), then, when a double
    /// click resets it, [`RESET_HINT`], and [`KEYS_HINT`].
    pub fn tip(mut self, tip: impl Into<String>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    /// What its tooltip says a double click does, in place of
    /// [`RESET_HINT`], where "reset" would not say where it goes: the
    /// timeline zoom is a view, not saved (every page opens showing the
    /// whole timeline), and its double click shows the whole timeline.
    pub fn reset_hint(mut self, hint: &'static str) -> Self {
        self.reset_hint = Some(hint);
        self
    }
}

/// The value a thin slider `width` wide with a `knob` px knob reads at
/// `dx` from its left edge.
pub fn thin_slider_value(dx: f32, width: f32, knob: f32) -> f32 {
    let r = knob / 2.0;
    let span = (width - knob).max(1.0);
    ((dx - r) / span).clamp(0.0, 1.0)
}

/// Where a thin slider's knob centre sits, from its left edge.
pub fn thin_slider_knob_x(value: f32, width: f32, knob: f32) -> f32 {
    knob / 2.0 + value.clamp(0.0, 1.0) * (width - knob).max(0.0)
}

impl<'a, M: Clone + 'a> From<ThinSlider<'a, M>> for Element<'a, M> {
    fn from(mut s: ThinSlider<'a, M>) -> Self {
        let height = s.height;
        let hint = s.reset_hint.unwrap_or(RESET_HINT);
        let tip = match (s.tip.take(), s.reset) {
            (Some(tip), Some(_)) => Some(format!("{tip}\n{hint}")),
            (None, Some(_)) => Some(hint.to_string()),
            (tip, None) => tip,
        };
        let tip = tip.map(|tip| with_keys_hint(&tip, KEYS_HINT));
        let on_change = Rc::new(s.on_change);
        let by_key = on_change.clone();
        s.on_change = Box::new(move |value| on_change(value));
        let next = std::mem::replace(&mut s.next, Box::new(|value, _| value));
        let steps = Steps::new(f64::from(s.value), next, move |value| by_key(value as f32))
            .on_end(s.on_release.clone());
        let types = s.types.take();
        let slider = each(canvas_widget(s).width(Length::Fill).height(height));
        let slider = stop(slider).steps(steps);
        let slider: Element<'a, M> = match types {
            Some(field) => slider.types(field).into(),
            None => slider.into(),
        };
        match tip {
            Some(tip) => material_tooltip(slider, tip, 6.0).for_pointer().into(),
            None => slider,
        }
    }
}

/// How far past a knob's edge a press still takes the knob.
pub const KNOB_GRAB_SLACK: f32 = 2.0;

/// A horizontal slider's press, shared by [`ThinSlider`] and the track
/// header's fader (`studio_controls::studio_fader`), taken as the mixer's
/// vertical faders take theirs: a press on the knob holds it where it was
/// grabbed, so the press alone moves nothing and a drag moves the level by
/// the pointer's travel; a press elsewhere sets the level where it lands,
/// and a drag goes on from there (both from where it stops being a click:
/// [`drag_from`]);
/// a double click sets the slider's reset value, as its second press is let
/// go where it came down ([`is_reset`]), in place of what the first set.
/// Positions are x from the slider's left edge. (A press on the knob jumped
/// the level by the press's distance from the knob's centre: −8.7 dB read
/// −7.8, then −9.8.)
#[derive(Debug, Default)]
pub struct SliderGrip {
    held: Option<Grip>,
    /// The last click's release: where and when (for a double click).
    last_click: Option<(Point, Instant)>,
}

/// A press in flight.
#[derive(Debug, Clone, Copy)]
struct Grip {
    /// Where it went down.
    at: Point,
    /// How far right of the level's place it holds the knob: 0 off it, and
    /// the pixels its drag counts from more ([`drag_from`]).
    grab: f32,
    /// Whether it has moved the level, and so owes the release.
    changed: bool,
    /// Whether it has travelled, so it is no click.
    dragged: bool,
    /// Whether it is a double click's second, if it does not travel.
    second: bool,
}

/// How a press on a slider, a fader or a knob was let go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Released {
    /// Whether it changed the value.
    pub changed: bool,
    /// Whether it was a double click's second.
    pub second: bool,
}

impl Released {
    /// What it sends: for a double click `reset`, which puts a control that
    /// has one back at its reset, then `end`, the control's release (where a
    /// caller commits), once, if either changed the value.
    pub fn messages<M>(self, reset: Option<M>, end: M) -> Vec<M> {
        let reset = reset.filter(|_| self.second);
        let changed = self.changed || reset.is_some();
        reset.into_iter().chain(changed.then_some(end)).collect()
    }
}

impl SliderGrip {
    /// A primary press at `p`, `x` from the left edge, on a slider whose
    /// knob is drawn at `knob_x` (`reach` either side of it takes it) for a
    /// level placed at `level_x`. The x to set the level from, if the press
    /// sets it.
    pub fn press(
        &mut self,
        p: Point,
        x: f32,
        knob_x: f32,
        level_x: f32,
        reach: f32,
    ) -> Option<f32> {
        let now = tap_time();
        let second = self
            .last_click
            .take()
            .is_some_and(|(at, up)| is_reset(at, up, p, now));
        let (set, grab) = if (x - knob_x).abs() <= reach {
            (None, x - level_x)
        } else {
            (Some(x), 0.0)
        };
        self.held = Some(Grip {
            at: p,
            grab,
            changed: set.is_some(),
            dragged: false,
            second,
        });
        set
    }

    /// Whether a press is held.
    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// The pointer moved to `p`, `x` from the left edge, while held: the x
    /// to set the level from, if it moves the level. Not while the press is
    /// still a click.
    pub fn moved(&mut self, p: Point, x: f32) -> Option<f32> {
        let held = self.held.as_mut()?;
        if !held.dragged {
            held.grab += drag_from(held.at, p)?.x - held.at.x;
            held.dragged = true;
        }
        if !held.changed && p.x == held.at.x {
            // Across the knob only: the level stays.
            return None;
        }
        held.changed = true;
        Some(x - held.grab)
    }

    /// The press let go; `None` when none was held.
    pub fn release(&mut self) -> Option<Released> {
        let held = self.held.take()?;
        let second = held.second && !held.dragged;
        self.last_click = (!held.dragged && !second).then(|| (held.at, tap_time()));
        Some(Released {
            changed: held.changed,
            second,
        })
    }
}

impl<M: Clone> canvas::Program<Vec<M>> for ThinSlider<'_, M> {
    type State = Drawn<SliderGrip, (f32, Option<f32>, f32, bool)>;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Vec<M>>> {
        let (width, knob) = (bounds.width, self.knob);
        let set = |x: f32| {
            let value = thin_slider_value(x, width, knob);
            canvas::Action::publish(vec![(self.on_change)(value)]).and_capture()
        };
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let p = cursor.position_over(bounds)?;
                let knob_x = thin_slider_knob_x(self.value, width, knob);
                let pressed = state.press(
                    p,
                    p.x - bounds.x,
                    knob_x,
                    knob_x,
                    knob / 2.0 + KNOB_GRAB_SLACK,
                );
                Some(pressed.map_or_else(canvas::Action::capture, set))
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) if state.is_held() => {
                let p = pointer(cursor)?;
                let moved = state.moved(p, p.x - bounds.x);
                Some(moved.map_or_else(canvas::Action::capture, set))
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let released = state.release()?;
                let reset = self.reset.map(&self.on_change);
                let messages = released.messages(reset, self.on_release.clone());
                Some(canvas::Action::publish(messages).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        vec![state.cache.draw(
            renderer,
            bounds.size(),
            (self.value, self.origin, self.knob, self.off),
            |frame| {
                draw_thin_slider_from(
                    frame,
                    bounds.size(),
                    self.value,
                    self.origin,
                    self.knob,
                    if self.off {
                        SLIDER_FILL_OFF
                    } else {
                        SLIDER_FILL
                    },
                );
            },
        )]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.is_held() || cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

/// Draws a thin slider at `value` filling `size`: the track, the fill in
/// `fill`, the knob (`knob` across) and its shadow. Shared with the
/// horizontal fader (`studio_controls::studio_fader`).
pub fn draw_thin_slider(frame: &mut Frame, size: Size, value: f32, knob: f32, fill: Color) {
    draw_thin_slider_from(frame, size, value, None, knob, fill);
}

/// [`draw_thin_slider`], the fill from the knob's place at `origin` (a
/// bipolar slider's zero) to the knob when given, else from the left end.
fn draw_thin_slider_from(
    frame: &mut Frame,
    size: Size,
    value: f32,
    origin: Option<f32>,
    knob: f32,
    fill: Color,
) {
    let mid = (size.height / 2.0).round();
    let x = thin_slider_knob_x(value, size.width, knob);
    let track = |from: f32, to: f32| {
        Path::rounded_rectangle(
            Point::new(from, mid - 1.0),
            Size::new((to - from).max(0.0), 2.0),
            Radius::from(1.0),
        )
    };
    frame.fill(&track(0.0, size.width), SLIDER_TRACK);
    let from = origin.map_or(0.0, |o| thin_slider_knob_x(o, size.width, knob));
    frame.fill(&track(from.min(x), from.max(x)), fill);
    let r = knob / 2.0;
    // `0 1px 2px rgba(0,0,0,.6)`: a soft disc a pixel down.
    frame.fill(
        &Path::circle(Point::new(x, mid + 1.0), r + 0.5),
        Color::from_rgba(0.0, 0.0, 0.0, 0.35),
    );
    frame.fill(&Path::circle(Point::new(x, mid), r), Studio::TEXT_PRIMARY);
}

// ----------------------------------------------------------- parameter row

/// The parameter row's label column.
pub const PARAMETER_LABEL_WIDTH: f32 = 62.0;
/// Its value column.
pub const PARAMETER_VALUE_WIDTH: f32 = 54.0;

/// A parameter row (`DESIGN.md`): 22 px; the label in a 62 px column (11 px
/// `TEXT_SECONDARY`), the control, the value right-aligned in a 54 px
/// column (11 px `TEXT_PRIMARY`, tabular figures); 8 px between them.
pub fn parameter_row<'a, M: 'a>(
    label: impl Into<Cow<'a, str>>,
    control: impl Into<Element<'a, M>>,
    value: impl Into<Cow<'a, str>>,
) -> Element<'a, M> {
    parameter_row_of(label, control, parameter_value(value))
}

/// The value of a [`parameter_row`], as wide as its column.
pub fn parameter_value<'a, M: 'a>(value: impl Into<Cow<'a, str>>) -> Element<'a, M> {
    studio_text(value.into())
        .size(type_scale::LABEL)
        .line_height(iced::Pixels(type_scale::LINE))
        .tabular()
        .color(Studio::TEXT_PRIMARY)
        .width(Length::Fill)
        .align_x(Horizontal::Right)
        .into()
}

/// A [`parameter_row`] whose value is more than a text: one that can be typed
/// (`typed_value`).
pub fn parameter_row_of<'a, M: 'a>(
    label: impl Into<Cow<'a, str>>,
    control: impl Into<Element<'a, M>>,
    value: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    row![
        container(
            studio_text(label.into())
                .size(type_scale::LABEL)
                .line_height(iced::Pixels(type_scale::LINE))
                .color(Studio::TEXT_SECONDARY)
                .ellipsis(1),
        )
        .width(PARAMETER_LABEL_WIDTH),
        container(control.into())
            .width(Length::Fill)
            .center_y(height::CONTROL),
        container(value.into()).width(PARAMETER_VALUE_WIDTH),
    ]
    .spacing(8)
    .height(height::CONTROL)
    .align_y(Vertical::Center)
    .into()
}

// ----------------------------------------------------------- power button

/// The power button's diameter.
pub const POWER_SIZE: f32 = 18.0;

/// The power button's `(fill, glyph)` colours.
pub fn power_colors(on: bool, hovered: bool) -> (Color, Color) {
    if on {
        (
            alpha(Studio::ACCENT, if hovered { 0.24 } else { 0.16 }),
            Studio::ACCENT_BRIGHT,
        )
    } else {
        (
            if hovered {
                Studio::CONTROL_ACTIVE
            } else {
                Studio::CONTROL
            },
            if hovered {
                Studio::TEXT_SECONDARY
            } else {
                Studio::TEXT_DISABLED
            },
        )
    }
}

/// An effect's power button (`DESIGN.md`): an 18 px circle with the power
/// glyph; on, `ACCENT` at 16 % behind `ACCENT_BRIGHT`; off, `CONTROL`
/// behind `TEXT_DISABLED` (the effect's body then draws at 55 %, its
/// caller's). A press sends `on_toggle`, a double click's second too (it is
/// no [`view_toggle`]).
pub fn power_button<'a, M: Clone + 'a>(on: bool, on_toggle: M) -> Element<'a, M> {
    let glyph = line_icon_inherit(glyphs::POWER, 10.0).stroke(1.25);
    button(container(glyph).center_x(POWER_SIZE).center_y(POWER_SIZE))
        .padding(0)
        .on_press(on_toggle)
        .style(move |_, status| {
            let (fill, glyph) = power_colors(on, is_hovered(status));
            styled(Some(fill), glyph, POWER_SIZE / 2.0, None)
        })
        .into()
}

// ------------------------------------------------------------------ switch

/// The switch's track.
pub const SWITCH_WIDTH: f32 = 28.0;
pub const SWITCH_HEIGHT: f32 = 16.0;
/// Its knob's diameter (2 px inside the track).
pub const SWITCH_KNOB: f32 = 12.0;

/// The switch's track colour: on, `ACCENT` (`ACCENT_BRIGHT` under the
/// pointer); off, `CONTROL_ACTIVE` (`SEGMENT_SELECTED` under the pointer).
pub fn switch_track(on: bool, hovered: bool) -> Color {
    match (on, hovered) {
        (true, false) => Studio::ACCENT,
        (true, true) => Studio::ACCENT_BRIGHT,
        (false, false) => Studio::CONTROL_ACTIVE,
        (false, true) => Studio::SEGMENT_SELECTED,
    }
}

/// A switch (`DESIGN.md`: a setting that is on or off, such as Settings'
/// "Headphones only"; desktop-sized, not Material's): a 28 × 16 track,
/// radius 8, with an inset `BORDER_STRONG` outline while off, and a 12 px
/// `TEXT_PRIMARY` knob at its left (off) or right (on). A press sends
/// `on_toggle`, a double click's second too (it is no [`view_toggle`]);
/// `None` disables it (the knob at `TEXT_DISABLED`).
pub fn toggle_switch<'a, M: Clone + 'a>(on: bool, on_toggle: Option<M>) -> Element<'a, M> {
    let enabled = on_toggle.is_some();
    let knob = container(Space::new())
        .width(SWITCH_KNOB)
        .height(SWITCH_KNOB)
        .style(move |_| container::Style {
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
                offset: Vector::new(0.0, 1.0),
                blur_radius: 2.0,
            },
            ..crate::ui::core::theme::boxed(
                Some(if enabled {
                    Studio::TEXT_PRIMARY
                } else {
                    Studio::TEXT_DISABLED
                }),
                SWITCH_KNOB / 2.0,
                None,
            )
        });
    let face = container(knob)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(2)
        .align_x(if on {
            Horizontal::Right
        } else {
            Horizontal::Left
        })
        .align_y(Vertical::Center);
    button(face)
        .padding(0)
        .width(SWITCH_WIDTH)
        .height(SWITCH_HEIGHT)
        .on_press_maybe(on_toggle)
        .style(move |_, status| {
            let hovered = is_hovered(status) && status != button::Status::Disabled;
            styled(
                Some(switch_track(on, hovered)),
                Studio::TEXT_PRIMARY,
                SWITCH_HEIGHT / 2.0,
                (!on).then_some(Studio::BORDER_STRONG),
            )
        })
        .into()
}

// ------------------------------------------------------------------- M S R

/// What an M / S / R button toggles: its letter and its "on" colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsrKind {
    /// Mute: `RECORD` at 20 % behind `RECORD_TEXT` when on.
    Mute,
    /// Solo: `WARN` at 22 % behind `WARN_TEXT` when on.
    Solo,
    /// Record arm: `RECORD` at 24 % behind `RECORD_TEXT` when on.
    Record,
}

impl MsrKind {
    /// Its letter.
    pub fn letter(self) -> &'static str {
        match self {
            MsrKind::Mute => "M",
            MsrKind::Solo => "S",
            MsrKind::Record => "R",
        }
    }

    /// The tooltip its letter stands for (none for record arm, whose
    /// buttons say what they start or stop themselves).
    pub fn tip(self) -> Option<&'static str> {
        match self {
            MsrKind::Mute => Some("Mute"),
            MsrKind::Solo => Some("Solo"),
            MsrKind::Record => None,
        }
    }
}

/// An M / S / R button's `(fill, letter)` colours.
pub fn msr_colors(kind: MsrKind, on: bool, hovered: bool) -> (Color, Color) {
    if !on {
        return (
            if hovered {
                Studio::CONTROL_ACTIVE
            } else {
                Studio::CONTROL
            },
            if hovered {
                Studio::TEXT_PRIMARY
            } else {
                Studio::TEXT_SECONDARY
            },
        );
    }
    match kind {
        MsrKind::Mute => (alpha(Studio::RECORD, 0.20), Studio::RECORD_TEXT),
        MsrKind::Record => (alpha(Studio::RECORD, 0.24), Studio::RECORD_TEXT),
        MsrKind::Solo => (alpha(Studio::WARN, 0.22), Studio::WARN_TEXT),
    }
}

/// An M / S / R button (`DESIGN.md`): 22 × 18, radius 4, a 10 px semibold
/// letter; off `CONTROL` / `TEXT_SECONDARY`, on per [`MsrKind`]. A press
/// sends `on_press` (`None`: disabled, drawn off and dimmed), a double
/// click's second too (it is no [`view_toggle`]), but for the one after the
/// click on record arm that ended a take ([`take_toggle`]). M and S say
/// what they are in a tooltip below, as the icon buttons beside them do;
/// a button given another letter, or record arm, says what it is given
/// ([`MsrButton::tip`]). Build with [`msr_button`].
pub struct MsrButton<'a, M> {
    kind: MsrKind,
    label: Option<&'a str>,
    tip: Option<&'a str>,
    on: bool,
    on_press: Option<M>,
    size: Size,
}

/// An M / S / R button of `kind`, on or off.
pub fn msr_button<'a, M>(kind: MsrKind, on: bool, on_press: Option<M>) -> MsrButton<'a, M> {
    MsrButton {
        kind,
        label: None,
        tip: None,
        on,
        on_press,
        size: Size::new(22.0, 18.0),
    }
}

impl<'a, M> MsrButton<'a, M> {
    /// Another letter with the kind's colours (the input strip's "I").
    pub fn label(mut self, label: &'a str) -> Self {
        self.label = Some(label);
        self
    }

    /// What its tooltip says, for a button its kind's letter does not name
    /// (another letter, or record arm, which says what it starts or stops).
    pub fn tip(mut self, tip: &'a str) -> Self {
        self.tip = Some(tip);
        self
    }

    /// Its size (20–22 × 18–20).
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.size = Size::new(width, height);
        self
    }
}

impl<'a, M: Clone + 'a> From<MsrButton<'a, M>> for Element<'a, M> {
    fn from(b: MsrButton<'a, M>) -> Self {
        let (kind, on) = (b.kind, b.on);
        let tip = b.tip.or_else(|| kind.tip().filter(|_| b.label.is_none()));
        let letter = studio_text(b.label.unwrap_or(kind.letter()))
            .size(10)
            .line_height(1.0)
            .font(font::SEMIBOLD);
        let target = button(
            container(letter)
                .center_x(b.size.width)
                .center_y(b.size.height),
        )
        .padding(0)
        .on_press_maybe(b.on_press)
        .style(move |_, status| {
            let (fill, text) = msr_colors(kind, on, is_hovered(status));
            let text = if status == button::Status::Disabled {
                Studio::TEXT_DISABLED
            } else {
                text
            };
            styled(Some(fill), text, radius::SMALL, None)
        });
        let target = match kind {
            // One in the window, and another widget while it is on.
            MsrKind::Record => control(take_toggle(on, target)).named("record arm").into(),
            MsrKind::Mute | MsrKind::Solo => target.into(),
        };
        match tip {
            Some(tip) => material_tooltip(target, tip, 6.0).into(),
            None => target,
        }
    }
}

// -------------------------------------------------------- fader and meters

/// The mixer fader's column width.
pub const FADER_WIDTH: f32 = 22.0;
/// Its cap.
pub const FADER_CAP: Size = Size::new(21.0, 12.0);
/// A channel meter's width, and the gap between two.
pub const METER_WIDTH: f32 = 4.0;
pub const METER_GAP: f32 = 2.0;
/// The gap between the fader's column and its meters.
pub const FADER_METER_GAP: f32 = 8.0;

/// Where a meter's colours change, from its foot (0) to its top (1):
/// `METER_LOW` up to 70 %, `WARN` by 86 %, `RECORD` at the top.
pub const METER_STOPS: [(f32, Color); 4] = [
    (0.0, Studio::METER_LOW),
    (0.70, Studio::METER_LOW),
    (0.86, Studio::WARN),
    (1.0, Studio::RECORD),
];

/// A meter's colour at `level` (0 to 1) of its height.
pub fn meter_color(level: f32) -> Color {
    let level = level.clamp(0.0, 1.0);
    for pair in METER_STOPS.windows(2) {
        let ((a, ca), (b, cb)) = (pair[0], pair[1]);
        if level <= b {
            let t = if b > a { (level - a) / (b - a) } else { 1.0 };
            return Color {
                r: ca.r + (cb.r - ca.r) * t,
                g: ca.g + (cb.g - ca.g) * t,
                b: ca.b + (cb.b - ca.b) * t,
                a: 1.0,
            };
        }
    }
    Studio::RECORD
}

/// Draws the mixer fader (`DESIGN.md`, Fader) in `area` (a [`FADER_WIDTH`]
/// column), its cap at `value` (0 at the foot, 1 at the top): a 3 px
/// `INSET` slot at 9 px from the left, 4 px scale ticks at the right
/// (`ticks`, 0 to 1 from the top, in `GRID_STRONG`), and a 21 × 12 cap
/// (radius 3, a `#4A4A54` → `#34343D` gradient, a 1 px `TEXT_PRIMARY`
/// centre line, a drop shadow).
pub fn draw_fader(frame: &mut Frame, area: Rectangle, value: f32, ticks: &[f32]) {
    let cap_half = FADER_CAP.height / 2.0;
    let top = area.y + cap_half;
    let span = (area.height - FADER_CAP.height).max(0.0);
    for &t in ticks {
        let y = (top + t.clamp(0.0, 1.0) * span).round() + 0.5;
        frame.stroke(
            &Path::line(
                Point::new(area.x + area.width - 4.0, y),
                Point::new(area.x + area.width, y),
            ),
            Stroke::default()
                .with_color(Studio::GRID_STRONG)
                .with_width(1.0),
        );
    }
    frame.fill(
        &Path::rounded_rectangle(
            Point::new(area.x + 9.0, area.y),
            Size::new(3.0, area.height),
            Radius::from(1.5),
        ),
        Studio::INSET,
    );
    let cy = top + (1.0 - value.clamp(0.0, 1.0)) * span;
    let cap = Rectangle::new(Point::new(area.x, cy - cap_half), FADER_CAP);
    frame.fill(
        &Path::rounded_rectangle(
            cap.position() + Vector::new(0.0, 1.0),
            cap.size(),
            Radius::from(3.0),
        ),
        Color::from_rgba(0.0, 0.0, 0.0, 0.45),
    );
    let gradient = Gradient::Linear(
        gradient::Linear::new(
            Point::new(cap.x, cap.y),
            Point::new(cap.x, cap.y + cap.height),
        )
        .add_stop(0.0, Color::from_rgb8(0x4A, 0x4A, 0x54))
        .add_stop(1.0, Studio::SEGMENT_SELECTED),
    );
    frame.fill(
        &Path::rounded_rectangle(cap.position(), cap.size(), Radius::from(3.0)),
        canvas::Fill::from(gradient),
    );
    // `inset 0 1px 0 rgba(255,255,255,.08)`: a highlight along its top.
    frame.fill(
        &Path::rectangle(
            Point::new(cap.x + 2.0, cap.y),
            Size::new(cap.width - 4.0, 1.0),
        ),
        Color::from_rgba(1.0, 1.0, 1.0, 0.08),
    );
    frame.fill(
        &Path::rectangle(
            Point::new(cap.x + 3.0, (cy - 0.5).round()),
            Size::new(cap.width - 6.0, 1.0),
        ),
        Studio::TEXT_PRIMARY,
    );
}

/// Draws a channel meter in `area` (a [`METER_WIDTH`] well, radius 1,
/// `INSET`) lit from its foot to `level` (0 to 1) in [`METER_STOPS`]'
/// colours, each at its own height (a quiet signal is all green).
pub fn draw_meter(frame: &mut Frame, area: Rectangle, level: f32) {
    frame.fill(
        &Path::rounded_rectangle(area.position(), area.size(), Radius::from(1.0)),
        Studio::INSET,
    );
    let lit = area.height * level.clamp(0.0, 1.0);
    if lit <= 0.0 {
        return;
    }
    let foot = area.y + area.height;
    let mut gradient = gradient::Linear::new(Point::new(area.x, foot), Point::new(area.x, area.y));
    for (at, color) in METER_STOPS {
        gradient = gradient.add_stop(at, color);
    }
    frame.fill(
        &Path::rounded_rectangle(
            Point::new(area.x, foot - lit),
            Size::new(area.width, lit),
            Radius::from(1.0f32.min(lit / 2.0)),
        ),
        canvas::Fill::from(Gradient::Linear(gradient)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::core::widgets::animated::testing::{near, Frames, BACKGROUND};
    use crate::ui::core::widgets::confirm_dialog::settle;
    use crate::ui::core::widgets::gesture::testing::assert_goes_on;
    use crate::ui::core::widgets::gesture::testing::hand_in;
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::last_press;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::time::Instant;
    use iced::widget::{center, column};
    use iced::Event;
    use std::time::Duration;

    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        Go,
        Pick(u8),
        Level(f32),
        Done,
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

    /// A toggle shows its state under the pointer, where the click lands: on
    /// and off draw differently while hovered (the icon's colour alone was
    /// the same for both, so a click seemed to do nothing).
    #[test]
    fn a_toggle_on_and_one_off_draw_differently_under_the_pointer() {
        assert_eq!(
            icon_button_fill(button::Status::Hovered, false),
            Some(Studio::HOVER)
        );
        assert_eq!(
            icon_button_fill(button::Status::Hovered, true),
            Some(TOGGLE_ON)
        );
        assert_eq!(
            icon_button_fill(button::Status::Active, true),
            Some(TOGGLE_ON)
        );
        assert_ne!(TOGGLE_ON, Studio::HOVER);
        // In a toolbar group, drawn: hovered, the one on keeps its fill.
        let view = |on: bool| -> Element<'static, Msg> {
            container(ToolbarGroup::new().push(group_toggle(
                glyphs::LOOP,
                "Loop",
                Some(Msg::Go),
                on,
            )))
            .padding(10)
            .into()
        };
        let hovered = |on: bool| {
            let mut window = Frames::new(Size::new(100.0, 80.0));
            window.point_at(Point::new(27.0, 25.0));
            window.frame(view(on), &[move_to(27.0, 25.0)], Instant::now());
            window.frame(view(on), &[], Instant::now());
            // Inside the button, clear of the glyph and the group's outline.
            window.pixel(Point::new(15.0, 15.0))
        };
        let (off, on) = (hovered(false), hovered(true));
        assert!(near(off, Studio::SURFACE_RAISED), "{off:?}");
        assert!(near(on, TOGGLE_ON), "{on:?}");
    }

    /// The tooltip a toggle's click sends away stays away while the pointer
    /// stays on it: the click turned it on or off, which made the button and
    /// its tooltip anew, and the tip faded back in at the next move.
    #[test]
    fn a_toggles_tooltip_stays_away_after_the_click_that_toggles_it() {
        use crate::ui::core::widgets::animated::testing::MS;
        let view = |on: bool| -> Element<'static, Msg> {
            container(ToolbarGroup::new().push(group_toggle(
                glyphs::LOOP,
                "Loop",
                Some(Msg::Go),
                on,
            )))
            .padding(10)
            .into()
        };
        // Under the group, where the tip shows (nothing else is drawn).
        let tip = |window: &Frames| window.ink(Point::new(0.0, 46.0), Point::new(120.0, 100.0));
        for on in [false, true] {
            let mut window = Frames::new(Size::new(120.0, 100.0));
            let t0 = Instant::now();
            window.point_at(Point::new(27.0, 25.0));
            window.frame(view(on), &[], t0);
            window.frame(view(on), &[], t0 + 200 * MS);
            assert!(tip(&window) > 0x40, "on: {on}: the tip is up");
            let (_, sent) = window.frame_messages(view(on), &[press(), release()], t0 + 300 * MS);
            assert_eq!(sent, vec![Msg::Go]);
            // The page toggles it, and the pointer moves on the button.
            window.point_at(Point::new(28.0, 25.0));
            window.frame(view(!on), &[], t0 + 400 * MS);
            window.frame(view(!on), &[], t0 + 600 * MS);
            assert_eq!(tip(&window), 0, "on: {on}: the tip came back");
        }
    }

    /// A control, on or off.
    type Toggle = fn(bool) -> Element<'static, Msg>;

    /// What a click on `toggle`, `from` one state, sends, then what one
    /// `after` it sends on what the first made of it (`to`), drawn between
    /// as the app draws it.
    fn double_click(toggle: Toggle, from: bool, to: bool, after: Duration) -> [Vec<Msg>; 2] {
        use crate::ui::core::widgets::animated::testing::MS;
        last_press::forget();
        let view = |on: bool| track(container(toggle(on)).padding(10));
        let interval = settle();
        let t0 = Instant::now() + interval * 2;
        let mut window = Frames::new(Size::new(120.0, 80.0));
        // Each control at (10, 10), at least 18 px a side: the pointer
        // inside.
        window.point_at(Point::new(16.0, 16.0));
        let _ = window.drawn(|| view(from), t0 - interval, t0 - MS);
        let (_, first) = handled_at(t0, || {
            window.frame_messages(view(from), &[press(), release()], t0)
        });
        let second = t0 + after;
        let _ = window.drawn(|| view(to), t0 + 30 * MS, second - MS);
        let (_, sent) = handled_at(second, || {
            window.frame_messages(view(to), &[press(), release()], second)
        });
        [first, sent]
    }

    /// A double click on a toggle that opens a view left it as it was, as
    /// if it took no click: its first click switched it, its second
    /// switched it back (the lyrics' Edit opened the editor and closed it).
    /// The second goes nowhere; a click once that double click is over
    /// switches it as ever.
    #[test]
    fn a_double_click_leaves_a_view_toggle_as_its_first_click_did() {
        use crate::ui::core::widgets::animated::testing::MS;
        let toggles: [(&str, Toggle); 2] = [
            ("icon button", |on| {
                icon_button(glyphs::PLUS, Msg::Go)
                    .tooltip("Edit lyrics")
                    .view_toggle(on)
                    .into()
            }),
            ("a button of its own", |on| {
                view_toggle(
                    on,
                    button(Space::new().width(30).height(20)).on_press(Msg::Go),
                )
            }),
        ];
        let interval = settle();
        for (name, toggle) in toggles {
            for on in [false, true] {
                for after in [100 * MS, interval * 4 / 5] {
                    assert_eq!(
                        double_click(toggle, on, !on, after),
                        [vec![Msg::Go], vec![]],
                        "{name}, {after:?}"
                    );
                }
                assert_eq!(
                    double_click(toggle, on, !on, interval + 100 * MS),
                    [vec![Msg::Go], vec![Msg::Go]],
                    "{name}: late"
                );
                // A click it ignored (the page did not switch it) leaves no
                // double click to wait out.
                assert_eq!(
                    double_click(toggle, on, on, 100 * MS),
                    [vec![Msg::Go], vec![Msg::Go]],
                    "{name}: same"
                );
            }
        }
    }

    /// A toggle that switches something in place takes both clicks of a
    /// quick double click, as AppKit's and other audio apps' do: a click on
    /// Mute right after one by mistake was dropped, and the backing stayed
    /// muted.
    #[test]
    fn a_toggle_in_place_takes_both_clicks_of_a_double_click() {
        use crate::ui::core::widgets::animated::testing::MS;
        let toggles: [(&str, Toggle); 7] = [
            ("mute", |on| {
                msr_button(MsrKind::Mute, on, Some(Msg::Go)).into()
            }),
            ("solo", |on| {
                msr_button(MsrKind::Solo, on, Some(Msg::Go)).into()
            }),
            ("the input strip's I", |on| {
                msr_button(MsrKind::Solo, on, Some(Msg::Go))
                    .label("I")
                    .tip("Input monitoring")
                    .into()
            }),
            ("group toggle", |on| {
                ToolbarGroup::new()
                    .push(group_toggle(glyphs::LOOP, "Loop", Some(Msg::Go), on))
                    .into()
            }),
            ("power", |on| power_button(on, Msg::Go)),
            ("switch", |on| toggle_switch(on, Some(Msg::Go))),
            ("icon button", |on| {
                icon_button(glyphs::PLUS, Msg::Go).active(on).into()
            }),
        ];
        let mut dropped = Vec::new();
        for (name, toggle) in toggles {
            for on in [false, true] {
                for after in [40 * MS, 100 * MS, settle() * 4 / 5] {
                    if double_click(toggle, on, !on, after) != [[Msg::Go], [Msg::Go]] {
                        dropped.push((name, on, after));
                    }
                }
            }
        }
        assert_eq!(dropped, [], "a click went nowhere");
    }

    /// A double click on Stop recording ended the take and, where it had
    /// landed by the second click, started another. The second goes nowhere,
    /// also one whose press the window hands in with the first (a slow
    /// frame's); a click once that double click is over starts a take, and a
    /// Record clicked by mistake is stopped by the click after it.
    #[test]
    fn a_double_click_on_stop_recording_starts_no_new_take() {
        use crate::ui::core::widgets::animated::testing::MS;
        let interval = settle();
        let record: Toggle = |taking| msr_button(MsrKind::Record, taking, Some(Msg::Go)).into();
        let toggles: [(&str, Toggle); 2] = [
            ("the strip's R", record),
            ("a button of its own", |taking| {
                take_toggle(
                    taking,
                    button(Space::new().width(30).height(20)).on_press(Msg::Go),
                )
            }),
        ];
        for (name, toggle) in toggles {
            for after in [40 * MS, 100 * MS, interval * 4 / 5] {
                assert_eq!(
                    double_click(toggle, true, false, after),
                    [vec![Msg::Go], vec![]],
                    "{name}, {after:?}"
                );
                assert_eq!(
                    double_click(toggle, false, true, after),
                    [vec![Msg::Go], vec![Msg::Go]],
                    "{name}: stopped {after:?} after it started"
                );
            }
            assert_eq!(
                double_click(toggle, true, false, interval + 100 * MS),
                [vec![Msg::Go], vec![Msg::Go]],
                "{name}: late"
            );
            // The second press in with the first click, its release after
            // the take ended.
            last_press::forget();
            let view = |on: bool| track(container(toggle(on)).padding(10));
            let t0 = Instant::now() + interval * 2;
            let mut window = Frames::new(Size::new(120.0, 80.0));
            window.point_at(Point::new(16.0, 16.0));
            let _ = window.drawn(|| view(true), t0 - interval, t0 - MS);
            let (_, sent) = handled_at(t0, || {
                window.frame_messages(view(true), &[press(), release(), press()], t0)
            });
            assert_eq!(sent, [Msg::Go]);
            let (_, sent) = handled_at(t0 + 50 * MS, || {
                window.frame_messages(view(false), &[release()], t0 + 50 * MS)
            });
            assert_eq!(sent, [], "{name}: in one batch");
        }
    }

    /// The mixer's R is another widget while a take records (`take_toggle`),
    /// and has the keyboard's ring through it.
    #[test]
    fn the_key_that_starts_a_take_on_the_strips_r_stops_it() {
        use super::super::focus_ring::testing::key;
        use super::super::focus_traversal::{page_scope, testing::Window};
        use iced::keyboard::key::Named;
        let taking = std::cell::Cell::new(false);
        let mut window = Window::new(Size::new(120.0, 80.0), || {
            page_scope(msr_button(MsrKind::Record, taking.get(), Some(Msg::Go)))
        });
        window.does(key(Named::Tab));
        for on in [true, false, true] {
            assert_eq!(window.does(key(Named::Space)), [Msg::Go]);
            taking.set(on);
        }
    }

    #[test]
    fn an_icon_button_is_transparent_until_hovered_and_its_icon_follows() {
        assert_eq!(
            icon_button_color(button::Status::Active, false, false),
            Studio::TEXT_SECONDARY
        );
        assert_eq!(
            icon_button_color(button::Status::Hovered, false, false),
            Studio::TEXT_PRIMARY
        );
        assert_eq!(
            icon_button_color(button::Status::Active, true, true),
            Studio::ACCENT_BRIGHT
        );
        assert_eq!(
            icon_button_color(button::Status::Disabled, true, false),
            Studio::TEXT_DISABLED
        );
        // Drawn: nothing at rest, the hover fill under the pointer.
        let view = || -> Element<'static, Msg> {
            container(icon_button(glyphs::PLUS, Msg::Go).tooltip("New practice"))
                .padding(10)
                .into()
        };
        let mut window = Frames::new(Size::new(100.0, 80.0));
        window.frame(view(), &[], Instant::now());
        // Inside the 28 px button, clear of the glyph.
        let corner = Point::new(13.0, 13.0);
        assert!(near(window.pixel(corner), BACKGROUND));
        let glyph = (Point::new(22.0, 22.0), Point::new(26.0, 26.0));
        let rest = window.ink(glyph.0, glyph.1);
        window.point_at(Point::new(24.0, 24.0));
        window.frame(view(), &[move_to(24.0, 24.0)], Instant::now());
        window.frame(view(), &[], Instant::now());
        assert!(
            near(window.pixel(corner), Studio::HOVER),
            "{:?}",
            window.pixel(corner)
        );
        // The glyph takes the hover's text colour: lighter than at rest.
        let hovered = window.ink(glyph.0, glyph.1);
        assert!(
            rest > 0x40 && hovered > rest + 0x20,
            "{rest:#x} {hovered:#x}"
        );
    }

    #[test]
    fn an_icon_button_presses_and_a_disabled_one_does_not() {
        let mut ui = iced_test::simulator(Element::from(center(
            icon_button(glyphs::SETTINGS, Msg::Go).tooltip("Settings"),
        )));
        ui.point_at(Point::new(512.0, 384.0));
        let _ = ui.simulate(iced_test::simulator::click());
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), vec![Msg::Go]);
        let mut ui = iced_test::simulator(Element::from(center(
            icon_button(glyphs::SETTINGS, Msg::Go).enabled(false),
        )));
        ui.point_at(Point::new(512.0, 384.0));
        let _ = ui.simulate(iced_test::simulator::click());
        assert!(ui.into_messages().next().is_none());
    }

    #[test]
    fn the_buttons_are_their_design_sizes() {
        let mut ui = iced_test::simulator::<Msg, _, _>(column![
            ghost_button("New take", Some(glyphs::PLUS), Some(Msg::Go)),
            Element::from(popup_button("Interpretation 1", Some(Msg::Go))),
            primary_button("Create", Some(Msg::Go)),
            secondary_button("Cancel", Some(Msg::Go)),
            Element::from(msr_button(MsrKind::Mute, false, Some(Msg::Go))),
            power_button(true, Msg::Go),
        ]);
        let tall = |ui: &mut iced_test::Simulator<'_, Msg>, label: &str| {
            ui.find(label).expect(label).bounds().height
        };
        assert!(tall(&mut ui, "New take") <= height::CONTROL);
        assert!(tall(&mut ui, "Interpretation 1") <= height::CONTROL);
        assert!(tall(&mut ui, "Create") <= height::TOOLBAR_BUTTON);
        ui.click("Cancel").expect("the secondary button");
        ui.click("M").expect("the mute button");
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Msg::Go, Msg::Go]
        );
    }

    #[test]
    fn dialog_buttons_paint_primary_secondary_and_destructive() {
        use button::Status::{Active, Disabled, Hovered};
        assert_eq!(
            dialog_button_colors(DialogButton::Primary, Active),
            (Some(Studio::ACCENT), Studio::ON_ACCENT, None)
        );
        assert_eq!(
            dialog_button_colors(DialogButton::Primary, Hovered).0,
            Some(Studio::ACCENT_BRIGHT)
        );
        assert_eq!(
            dialog_button_colors(DialogButton::Secondary, Active),
            (None, Studio::TEXT_PRIMARY, Some(Studio::BORDER_STRONG))
        );
        assert_eq!(
            dialog_button_colors(DialogButton::Destructive, Active).0,
            Some(Studio::RECORD)
        );
        assert_eq!(
            dialog_button_colors(DialogButton::Primary, Disabled).1,
            Studio::TEXT_DISABLED
        );
    }

    #[test]
    fn a_pop_up_button_with_a_long_label_keeps_to_its_max_width() {
        let long = "Powerful belt, second verse, with the key change";
        let mut ui = iced_test::simulator(Element::from(row![
            popup_button(long, Some(Msg::Go)).max_width(140.0)
        ]));
        let label = ui.find(long).expect("the label").bounds();
        assert!(
            label.x + label.width <= 140.0 - POPUP_CHROME_WIDTH + 8.0 + 0.5,
            "ellipsized inside the button: {label:?}"
        );
        // A short one stays as wide as its label.
        let mut ui =
            iced_test::simulator(Element::from(row![
                popup_button("Tender", Some(Msg::Go)).max_width(140.0)
            ]));
        let label = ui.find("Tender").expect("the label").bounds();
        assert!(label.width < 60.0, "{label:?}");
    }

    #[test]
    fn a_segmented_control_selects_the_others_only() {
        let options = [(1u8, "Backing track"), (2u8, "Original")];
        let mut ui = iced_test::simulator(Element::from(segmented(&options, 1, Msg::Pick)));
        ui.click("Backing track").expect("the selected segment");
        ui.click("Original").expect("the other segment");
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), vec![Msg::Pick(2)]);
        // The selected segment's fill, 2 px in.
        let mut window = Frames::new(Size::new(300.0, 40.0));
        window.frame(
            Element::from(segmented(&options, 1, Msg::Pick)),
            &[],
            Instant::now(),
        );
        assert!(near(
            window.pixel(Point::new(4.0, 11.0)),
            Studio::SEGMENT_SELECTED
        ));
        assert!(near(window.pixel(Point::new(1.0, 11.0)), Studio::SEGMENTED));
    }

    // The segment a key chose was no button any more: the ring went off it,
    // and the next Space was the page's.
    #[test]
    fn a_segment_chosen_from_the_keyboard_keeps_the_ring() {
        use crate::ui::core::widgets::focus_ring::testing::key;
        use crate::ui::core::widgets::focus_traversal::{page_scope, testing::Window};
        use iced::keyboard::key::Named;

        let on = std::cell::Cell::new(1);
        let options = [(1u8, "Backing track"), (2u8, "Original")];
        let view = || page_scope(segmented(&options, on.get(), Msg::Pick));
        let mut window = Window::new(Size::new(300.0, 40.0), view);
        let first = window.to(key(Named::Tab)).expect("the segment that is on");
        let second = window.to(key(Named::Tab)).expect("the other");
        assert!(second.x > first.x);
        assert_eq!(window.does(key(Named::Space)), [Msg::Pick(2)]);
        on.set(2);
        assert_eq!(window.does(key(Named::Space)), [], "it is on");
        // (Drawn bolder, it is a hair wider.)
        let near = |ring: Option<Rectangle>, x: f32| ring.is_some_and(|r| (r.x - x).abs() < 2.0);
        let ring = window.ring();
        assert!(near(ring, second.x), "{ring:?}");
        let ring = window.to(key(Named::Tab));
        assert!(near(ring, first.x), "and round: {ring:?}");
    }

    // The labels of a dock's tabs moved a pixel with each tab chosen.
    #[test]
    fn the_labels_of_a_row_of_choices_stay_where_they_are_as_one_is_chosen() {
        let labels = ["Summary", "Vocal tract", "Register", "Spectrogram"];
        let options: Vec<(usize, &str)> = labels.into_iter().enumerate().collect();
        let strip = |on: usize| {
            let tabs = options.iter().map(|&(i, label)| tab(i, label)).collect();
            tab_strip(tabs, Some(on), TabSize::Dock, |i| i)
        };
        let choices: [&dyn Fn(usize) -> Element<'static, usize>; 2] =
            [&strip, &|on| segmented(&options, on, |i| i).into()];
        for (i, row) in choices.into_iter().enumerate() {
            let at = |on: usize| {
                let mut ui = iced_test::simulator(row(on));
                labels.map(|label| ui.find(label).expect(label).bounds().x)
            };
            let first = at(0);
            assert!((1..labels.len()).all(|on| at(on) == first), "row {i}");
        }
    }

    #[test]
    fn a_tab_strip_reads_sentence_case_with_counts_and_selects() {
        let tabs = vec![
            tab(1u8, "Lyrics"),
            tab(2u8, "Notes").count(4),
            tab(3u8, "Techniques").divided(),
        ];
        let mut ui = iced_test::simulator(tab_strip(tabs, Some(1), TabSize::Panel, Msg::Pick));
        assert!(ui.find("Notes").is_ok() && ui.find("4").is_ok());
        assert!(ui.find("NOTES").is_err());
        ui.click("Techniques").expect("a tab");
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), vec![Msg::Pick(3)]);
    }

    #[test]
    fn a_tab_with_a_glyph_draws_it_before_its_label_and_still_selects() {
        let strip = || -> Element<'static, Msg> {
            container(tab_strip(
                vec![tab(1u8, "Mixer").icon(glyphs::MIXER)],
                Some(1),
                TabSize::Dock,
                Msg::Pick,
            ))
            .padding(4)
            .into()
        };
        let mut ui = iced_test::simulator(strip());
        let label = ui.find("Mixer").expect("the label").bounds();
        // The 8 px padding, the 12 px glyph and its 6 px gap.
        assert_eq!(label.x, 4.0 + 8.0 + TAB_ICON_SIZE + TAB_ICON_GAP);
        ui.click("Mixer").expect("the tab");
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), vec![Msg::Pick(1)]);
        // The selected tab's fill, and the glyph drawn left of the label in
        // its text colour.
        let mut window = Frames::new(Size::new(120.0, 30.0));
        window.frame(strip(), &[], Instant::now());
        let fill = window.pixel(Point::new(6.0, 6.0));
        assert!(near(fill, Studio::CONTROL_ACTIVE), "{fill:?}");
        let ink = window.ink(Point::new(12.0, 9.0), Point::new(24.0, 21.0));
        assert!(ink > 0x60, "{ink:#x}");
    }

    #[test]
    fn a_thin_slider_sets_on_press_and_drag_and_commits_on_release() {
        assert_eq!(thin_slider_value(5.0, 110.0, 10.0), 0.0);
        assert_eq!(thin_slider_value(105.0, 110.0, 10.0), 1.0);
        assert!((thin_slider_value(55.0, 110.0, 10.0) - 0.5).abs() < 1e-6);
        assert_eq!(thin_slider_knob_x(0.5, 110.0, 10.0), 55.0);
        let view = || -> Element<'static, Msg> {
            container(thin_slider(0.25, Msg::Level, Msg::Done))
                .width(110)
                .into()
        };
        let mut ui = iced_test::simulator(view());
        ui.point_at(Point::new(55.0, 6.0));
        let _ = hand_in(&mut ui, [press(), move_to(109.0, 6.0), release()]);
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Msg::Level(0.5), Msg::Level(1.0), Msg::Done]
        );
    }

    // Down a scrolled page, a slider moved from the first pixel and a double
    // click that wobbled reset nothing.
    #[test]
    fn a_scrolled_thin_slider_answers_as_at_rest() {
        use crate::ui::core::widgets::gesture::testing::assert_same_when_scrolled;
        let size = Size::new(110.0, SLIDER_HEIGHT);
        let presses = [Point::new(56.0, 6.0), Point::new(20.0, 6.0)];
        let sent = assert_same_when_scrolled(size, &presses, || {
            thin_slider(0.5, Msg::Level, Msg::Done)
                .reset_to(0.25)
                .into()
        });
        assert!(sent.contains(&Msg::Level(0.25)), "{sent:?}");
    }

    // A slow drag did nothing for the 4 px of a click and then jumped by
    // them all: a threshold went from -34 to -31.4 dB at once.
    #[test]
    fn a_thin_sliders_drag_goes_on_from_where_it_stands_pixel_by_pixel() {
        // 200 px of travel for a 10 px knob.
        let drag = |value: f32, at: f32, path: &[iced::Vector]| {
            let slider = thin_slider(value, Msg::Level, Msg::Done);
            let view: Element<'static, Msg> = container(slider).width(210).into();
            let mut ui = iced_test::simulator(view);
            ui.point_at(Point::new(at, 6.0));
            let moves = path.iter().map(|by| move_to(at + by.x, 6.0 + by.y));
            let _ = hand_in(
                &mut ui,
                [press()].into_iter().chain(moves).chain([release()]),
            );
            let mut sent: Vec<_> = ui.into_messages().collect();
            assert_eq!(sent.pop(), Some(Msg::Done));
            sent.into_iter()
                .map(|m| match m {
                    Msg::Level(v) => f64::from(v),
                    other => panic!("{other:?}"),
                })
                .collect::<Vec<_>>()
        };
        let across = iced::Vector::new(1.0, 0.0);
        for value in [0.2, 0.5, 0.8] {
            let knob = thin_slider_knob_x(value, 210.0, KNOB);
            let far = if value == 0.5 { 100 } else { 30 };
            // Held off its centre.
            for off in [0.0, 3.0, -3.0] {
                assert_goes_on(f64::from(value), across, 0.005, far, |path| {
                    drag(value, knob + off, path)
                });
            }
        }
        // Pressed beside the knob, it goes on from where that set it.
        assert_goes_on(0.5, across, 0.005, 100, |path| {
            let mut sent = drag(0.1, 105.0, path);
            assert_eq!(sent.remove(0), 0.5, "the press");
            sent
        });
    }

    // A double click reset a slider, a fader or a knob, and nothing said
    // so. Each says it in its tooltip, the same way, and then how the arrow
    // keys move it, where Tab goes to it.
    #[test]
    fn a_resettable_thin_slider_says_a_double_click_resets_it() {
        use crate::ui::core::widgets::material_tooltip::testing::tip_reads;
        let keys = "\nTab to it to use the arrow keys";
        let reset = "Volume\nDouble-click to reset";
        assert_eq!(with_reset_hint("Volume"), format!("{reset}{keys}"));
        let size = Size::new(200.0, 120.0);
        let at = Point::new(100.0, 20.0);
        let view = |reset: bool, tip: bool| -> Element<'static, Msg> {
            let mut slider = thin_slider(0.25, Msg::Level, Msg::Done);
            if reset {
                slider = slider.reset_to(1.0);
            }
            if tip {
                slider = slider.tip("Volume");
            }
            container(slider).padding(10).width(200).into()
        };
        assert!(tip_reads(
            size,
            at,
            view(true, true),
            &format!("{reset}{keys}")
        ));
        // Untold what it is, it says that alone.
        let untold = format!("{RESET_HINT}{keys}");
        assert!(tip_reads(size, at, view(true, false), &untold));
        // A slider a double click does not reset says nothing of it.
        assert!(tip_reads(
            size,
            at,
            view(false, true),
            &format!("Volume{keys}")
        ));
        assert!(!tip_reads(size, at, view(false, false), &untold));
        // Where the system keeps Tab to text fields, it names no key.
        focus_ring::set_navigates(false);
        assert!(tip_reads(size, at, view(true, true), reset));
        assert_eq!(with_reset_hint("Volume"), reset);
        focus_ring::set_navigates(true);
    }

    // The inspector's volume: a press a little off the knob's centre jumped
    // the level (−8.7 dB read −7.8, then −9.8), and a double click did not
    // reset it.
    #[test]
    fn a_thin_slider_holds_its_knob_where_grabbed_and_resets_on_a_double_click() {
        use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
        // 110 px, a 10 px knob: at 0.25 the knob's centre is at x 30.
        let view = |reset: bool| -> Element<'static, Msg> {
            let slider = thin_slider(0.25, Msg::Level, Msg::Done);
            container(if reset { slider.reset_to(1.0) } else { slider })
                .width(110)
                .into()
        };
        let mut ui = iced_test::simulator(view(true));
        ui.point_at(Point::new(33.0, 6.0));
        let _ = hand_in(&mut ui, [press(), move_to(47.0, 6.0), release()]);
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Msg::Level(0.35), Msg::Done],
            "moved by its travel alone, past the 4 px of a click"
        );
        let mut ui = iced_test::simulator(view(true));
        ui.point_at(Point::new(27.0, 6.0));
        let _ = hand_in(&mut ui, [press(), move_to(30.0, 6.0), release()]);
        let sent: Vec<_> = ui.into_messages().collect();
        assert!(sent.is_empty(), "a click on it holds, wobble and all");
        // The clicks 400 ms apart on the clock the slider times them by: a
        // double click however busy the machine.
        let double = |ui: &mut iced_test::Simulator<'_, Msg>| {
            let _ = handled_at(tick(), || ui.simulate([press(), release()]));
            let _ = handled_at(unhurried_tick(), || ui.simulate([press(), release()]));
        };
        let mut ui = iced_test::simulator(view(true));
        ui.point_at(Point::new(30.0, 6.0));
        double(&mut ui);
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Msg::Level(1.0), Msg::Done]
        );
        // As its second press is let go, not before: a click on the knob,
        // then a drag of it, moves it by the pointer's travel, from where it
        // was, not from the reset.
        let mut ui = iced_test::simulator(view(true));
        ui.point_at(Point::new(33.0, 6.0));
        let _ = handled_at(tick(), || ui.simulate([press(), release()]));
        let _ = handled_at(unhurried_tick(), || {
            hand_in(&mut ui, [press(), move_to(47.0, 6.0), release()])
        });
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Msg::Level(0.35), Msg::Done],
            "a click, then a drag"
        );
        // Off the knob, the first click sets the level there, which the
        // reset takes the place of, saved once more.
        let mut ui = iced_test::simulator(view(true));
        ui.point_at(Point::new(65.0, 6.0));
        double(&mut ui);
        let sent: Vec<_> = ui.into_messages().collect();
        assert_eq!(sent[..2], [Msg::Level(0.6), Msg::Done], "{sent:?}");
        assert!(sent.ends_with(&[Msg::Level(1.0), Msg::Done]), "{sent:?}");
        // With no reset value, a double click is two clicks on the knob.
        let mut ui = iced_test::simulator(view(false));
        ui.point_at(Point::new(30.0, 6.0));
        double(&mut ui);
        assert!(ui.into_messages().next().is_none());
    }

    /// Two clicks near each other on a slider, meant for two values (the
    /// second a correction), put it at its reset: a volume jumped to 0 dB,
    /// its loudest.
    #[test]
    fn two_clicks_apart_on_a_thin_slider_set_two_values() {
        use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
        for on in [7.0, 12.0, 18.0, 23.0] {
            for second_at in [tick, unhurried_tick] {
                let slider = thin_slider(0.25, Msg::Level, Msg::Done).reset_to(1.0);
                let view: Element<'static, Msg> = container(slider).width(110).into();
                let mut ui = iced_test::simulator(view);
                ui.point_at(Point::new(60.0, 6.0));
                let _ = handled_at(tick(), || ui.simulate([press(), release()]));
                ui.point_at(Point::new(60.0 + on, 6.0));
                let _ = handled_at(second_at(), || ui.simulate([press(), release()]));
                let sent: Vec<_> = ui.into_messages().collect();
                assert!(
                    matches!(sent[..], [Msg::Level(a), Msg::Done, Msg::Level(b), Msg::Done]
                        if (a - 0.55).abs() < 1e-6 && (b - a - on / 100.0).abs() < 1e-6),
                    "{on} px on: {sent:?}"
                );
            }
        }
    }

    #[test]
    fn a_thin_slider_draws_its_track_fill_and_knob() {
        let mut window = Frames::new(Size::new(110.0, 12.0));
        window.frame(
            container(thin_slider(0.5, Msg::Level, Msg::Done)).width(110),
            &[],
            Instant::now(),
        );
        // The track (2 px at the middle) before and after the knob.
        assert!(near(window.pixel(Point::new(20.0, 5.0)), SLIDER_FILL));
        assert!(near(window.pixel(Point::new(90.0, 5.0)), SLIDER_TRACK));
        // The knob's middle.
        assert!(near(
            window.pixel(Point::new(55.0, 6.0)),
            Studio::TEXT_PRIMARY
        ));
        // Off the track: nothing.
        assert!(near(window.pixel(Point::new(20.0, 1.0)), BACKGROUND));
    }

    #[test]
    fn the_power_and_msr_buttons_take_their_on_colours() {
        assert_eq!(
            power_colors(true, false),
            (alpha(Studio::ACCENT, 0.16), Studio::ACCENT_BRIGHT)
        );
        assert_eq!(
            power_colors(false, false),
            (Studio::CONTROL, Studio::TEXT_DISABLED)
        );
        assert_eq!(
            msr_colors(MsrKind::Mute, true, false),
            (alpha(Studio::RECORD, 0.20), Studio::RECORD_TEXT)
        );
        assert_eq!(
            msr_colors(MsrKind::Solo, true, false),
            (alpha(Studio::WARN, 0.22), Studio::WARN_TEXT)
        );
        assert_eq!(
            msr_colors(MsrKind::Record, true, true),
            (alpha(Studio::RECORD, 0.24), Studio::RECORD_TEXT)
        );
        assert_eq!(
            msr_colors(MsrKind::Solo, false, false),
            (Studio::CONTROL, Studio::TEXT_SECONDARY)
        );
    }

    #[test]
    fn a_switch_toggles_and_draws_its_knob_on_its_side() {
        // A press toggles; a disabled switch takes none.
        let mut ui =
            iced_test::simulator(Element::from(center(toggle_switch(false, Some(Msg::Go)))));
        ui.point_at(Point::new(512.0, 384.0));
        let _ = ui.simulate(iced_test::simulator::click());
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), vec![Msg::Go]);
        let mut ui = iced_test::simulator(Element::from(center(toggle_switch::<Msg>(true, None))));
        ui.point_at(Point::new(512.0, 384.0));
        let _ = ui.simulate(iced_test::simulator::click());
        assert!(ui.into_messages().next().is_none());

        // Its track and knob: the knob at the left while off, the right
        // while on; the track the accent while on.
        let mut window = Frames::new(Size::new(SWITCH_WIDTH, SWITCH_HEIGHT));
        let (left, right) = (Point::new(8.0, 8.0), Point::new(20.0, 8.0));
        window.frame(toggle_switch(false, Some(Msg::Go)), &[], Instant::now());
        assert!(
            near(window.pixel(left), Studio::TEXT_PRIMARY),
            "off: the knob"
        );
        assert!(near(window.pixel(right), switch_track(false, false)));
        window.frame(toggle_switch(true, Some(Msg::Go)), &[], Instant::now());
        assert!(
            near(window.pixel(right), Studio::TEXT_PRIMARY),
            "on: the knob"
        );
        assert!(near(window.pixel(left), Studio::ACCENT));
    }

    #[test]
    fn a_parameter_row_lays_out_label_control_and_value() {
        let mut ui = iced_test::simulator::<Msg, _, _>(
            container(parameter_row(
                "Threshold",
                thin_slider(0.5, Msg::Level, Msg::Done),
                "−28 dB",
            ))
            .width(264),
        );
        let label = ui.find("Threshold").expect("the label").bounds();
        let value = ui.find("−28 dB").expect("the value").bounds();
        assert_eq!(label.x, 0.0);
        // Right-aligned in the last 54 px.
        assert!((value.x + value.width - 264.0).abs() < 0.5, "{value:?}");
        assert!(value.x >= 264.0 - PARAMETER_VALUE_WIDTH);
    }

    #[test]
    fn a_meter_is_green_low_warn_high_and_red_at_the_top() {
        assert_eq!(meter_color(0.3), Studio::METER_LOW);
        assert_eq!(meter_color(0.70), Studio::METER_LOW);
        assert!(near(meter_color(0.86), Studio::WARN));
        assert!(near(meter_color(1.0), Studio::RECORD));
    }

    #[test]
    fn the_fader_and_meters_draw_in_their_column() {
        struct Strip;
        impl canvas::Program<Msg> for Strip {
            type State = ();
            fn draw(
                &self,
                _: &(),
                renderer: &Renderer,
                _: &Theme,
                bounds: Rectangle,
                _: mouse::Cursor,
            ) -> Vec<Geometry> {
                let mut frame = Frame::new(renderer, bounds.size());
                draw_fader(
                    &mut frame,
                    Rectangle::new(Point::ORIGIN, Size::new(FADER_WIDTH, 100.0)),
                    0.5,
                    &[0.0, 0.5, 1.0],
                );
                draw_meter(
                    &mut frame,
                    Rectangle::new(Point::new(30.0, 0.0), Size::new(METER_WIDTH, 100.0)),
                    0.5,
                );
                vec![frame.into_geometry()]
            }
        }
        let mut window = Frames::new(Size::new(40.0, 100.0));
        window.frame(
            Element::<Msg>::from(canvas_widget(Strip).width(40).height(100)),
            &[],
            Instant::now(),
        );
        // The cap's centre line at the middle, the slot above it.
        assert!(
            near(window.pixel(Point::new(10.0, 49.0)), Studio::TEXT_PRIMARY)
                || near(window.pixel(Point::new(10.0, 50.0)), Studio::TEXT_PRIMARY)
        );
        assert!(near(window.pixel(Point::new(10.0, 20.0)), Studio::INSET));
        // The meter: lit green at its foot, dark above its level.
        assert!(near(
            window.pixel(Point::new(32.0, 95.0)),
            Studio::METER_LOW
        ));
        assert!(near(window.pixel(Point::new(32.0, 20.0)), Studio::INSET));
    }

    // M and S had no tooltip while the icon buttons beside them did.
    #[test]
    fn m_and_s_say_what_they_are_in_a_tooltip() {
        use crate::ui::core::widgets::material_tooltip::testing::shows_tip;
        fn view(kind: MsrKind, label: Option<&'static str>) -> impl Fn() -> Element<'static, Msg> {
            move || {
                let b = msr_button(kind, false, Some(Msg::Go));
                let b = match label {
                    Some(label) => b.label(label),
                    None => b,
                };
                container(b).padding(20).into()
            }
        }
        let (size, at) = (Size::new(200.0, 120.0), Point::new(31.0, 29.0));
        assert!(shows_tip(size, at, view(MsrKind::Mute, None)), "M");
        assert!(shows_tip(size, at, view(MsrKind::Solo, None)), "S");
        // One given another letter (the input strip's "I") says only what
        // it is given.
        assert!(!shows_tip(size, at, view(MsrKind::Solo, Some("I"))));
        let tipped = |kind: MsrKind, label: Option<&'static str>| {
            move || -> Element<'static, Msg> {
                let b = msr_button(kind, false, Some(Msg::Go)).tip("Input monitoring");
                let b = match label {
                    Some(label) => b.label(label),
                    None => b,
                };
                container(b).padding(20).into()
            }
        };
        assert!(shows_tip(size, at, tipped(MsrKind::Solo, Some("I"))), "I");
        assert!(shows_tip(size, at, tipped(MsrKind::Record, None)), "R");
    }
}
