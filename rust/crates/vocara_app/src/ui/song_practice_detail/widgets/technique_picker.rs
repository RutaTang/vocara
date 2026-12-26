//! Port of `ui/song_practice_detail/widgets/technique_picker.dart`: the
//! picker that chooses a technique from the user's library, to drop on a
//! take's technique track (`showTechniquePicker`). It closes with the chosen
//! [`Technique`], or nothing if cancelled; its title says where the technique
//! lands (a playhead point or a drawn range).
//!
//! The library loads lazily (from the repository): the picker opens with a
//! spinner and the screen hands it the list when the read completes
//! ([`TechniquePicker::loaded`]; `None` when it could not be read — said so,
//! not "no techniques yet"). Dart tied that read to the dialog it opened and
//! dropped a result that came back after the dialog closed (`mounted`); here
//! the screen holds the open picker, and a result for a picker that is gone
//! has nowhere to land.
//!
//! The screen draws [`TechniquePicker::view`] over its page (as Home draws
//! its "Loading practice" dialog: under the window's toolbar, which Dart's
//! dialog route covered), runs [`TechniquePicker::focus`] when it opens
//! (`autofocus`), and feeds it its messages until
//! [`TechniquePicker::update`] says it closed. It is modal like the studio
//! dialogs (`confirm_dialog::modal`): the same barrier, a tap on it or
//! Escape cancels, and nothing beneath sees a key. It comes in and goes as
//! they do, drawn at a fade ([`TechniquePicker::view_at`]) by the screen,
//! which keeps its `DialogMotion`.
//!
//! An empty library says so with a button to the technique library, as the
//! app's other empty states offer their next step: the picker closes and
//! the screen opens the library over the page ([`TechniquePicker::opens_library`]).
//!
//! A technique already marked where this one lands (the same take, the
//! same time or range) shows a check and "Added" and cannot be picked
//! again ([`TechniquePicker::marked`]): picked twice, it stacked two
//! identical markers that read as one in the lane and twice in the list.
//!
//! The keyboard picks too, as a macOS search list does: one row is
//! highlighted (the first match, while the search changes), Up and Down
//! move the highlight, and Return picks it. The pointer moves the same
//! highlight to the row it comes to ([`Message::Point`]). Like a menu's
//! disabled items, the rows already added are passed over. The card's top
//! stays put while the list grows and shrinks under the search, so the
//! field does not move under the caret as the user types.

use crate::ui::core::text;
use crate::ui::core::text::isolated;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::scrollable::AbsoluteOffset;
use iced::widget::{center, column, container, row, stack, Column, Space};
use iced::{
    keyboard, mouse, widget, window, Element, Event, Length, Padding, Pixels, Rectangle, Renderer,
    Size, Task, Theme, Vector,
};
use vocara_model::models::technique::Technique;
use vocara_model::util::name::{NameOrder, Search};

use crate::ui::core::icons::{self, Icon};
use crate::ui::core::theme::{self, font, Studio};
use crate::ui::core::widgets::button::{self, button};
use crate::ui::core::widgets::confirm_dialog::{self, barrier, settling, Fade};
use crate::ui::core::widgets::fading_scrollbar::{scrollable, Fading};
use crate::ui::core::widgets::focus_ring::{self, control};
use crate::ui::core::widgets::focus_traversal::{column_of, focus_scope};
use crate::ui::core::widgets::material_tooltip::{material_tooltip, name_tooltip};
use crate::ui::core::widgets::studio_button::studio_button;
use crate::ui::core::widgets::studio_hint::spinner;
use crate::ui::core::widgets::studio_text::{line_width, studio_text};
use crate::ui::core::widgets::text_field::text_input;
use crate::ui::core::widgets::wrap::Wrap;
use crate::ui::technique_library::technique_library_screen::{
    with_whole_tag, MAX_CHIPS, WHOLE_TAG_TIP_WIDTH,
};

/// `showTechniquePicker`'s default title.
pub const DEFAULT_TITLE: &str = "Add technique at playhead";

/// An empty library's line, and its button to the library.
pub const EMPTY_LIBRARY: &str = "No techniques yet. Add some in the technique library first.";
pub const OPEN_LIBRARY: &str = "Open technique library";

/// The card's width.
pub const WIDTH: f32 = 420.0;

/// The list's height cap; a longer library scrolls inside it.
pub const LIST_MAX_HEIGHT: f32 = 360.0;

/// What the user did in the picker.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// The search text changed.
    Query(String),
    /// A technique (its id) was tapped.
    Pick(String),
    /// Up: the highlight moves to the row above.
    Previous,
    /// Down: the highlight moves to the row below.
    Next,
    /// The pointer came to this row: the highlight goes to it.
    Point(usize),
    /// Return: the highlighted technique is picked.
    PickHighlighted,
    /// A tap on the barrier, or Escape.
    Cancel,
    /// The list scrolled to this offset.
    Scrolled(f32),
    /// An empty library's button: close, and open the library.
    OpenLibrary,
}

/// An open picker: its title, the search as typed, and the library once it
/// has loaded.
#[derive(Debug, Clone)]
pub struct TechniquePicker {
    title: String,
    query: String,
    /// The library: `None` while it loads.
    all: Option<Vec<Technique>>,
    /// The library could not be read: said so, not "no techniques yet".
    failed: bool,
    /// The highlighted row, in the list as filtered (Return picks it).
    highlight: usize,
    /// How often the keyboard has moved the highlight (a new search does
    /// too): a wheel turned before that no longer moves it.
    keyed: usize,
    search: widget::Id,
    /// The list, its scroll offset, and where it is to scroll next so the
    /// highlight shows ([`Self::take_reveal`]).
    list: widget::Id,
    list_offset: f32,
    reveal: Option<f32>,
    /// Whether an empty library offers its button to the library (not while
    /// the page may not be left: a take holds it).
    library_button: bool,
    /// The picker closed to open the library.
    opens_library: bool,
    /// The techniques (their ids) already marked where this one lands.
    marked: Vec<String>,
}

impl TechniquePicker {
    /// A picker titled `title`, its library still loading.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            query: String::new(),
            all: None,
            failed: false,
            highlight: 0,
            keyed: 0,
            search: widget::Id::unique(),
            list: widget::Id::unique(),
            list_offset: 0.0,
            reveal: None,
            library_button: true,
            opens_library: false,
            marked: Vec::new(),
        }
    }

    /// The techniques (their ids) already marked where the picked one
    /// lands: shown as added, and not picked again.
    pub fn marked(mut self, ids: impl IntoIterator<Item = String>) -> Self {
        self.marked = ids.into_iter().collect();
        self
    }

    /// Whether `t` is already marked where the picked one lands.
    fn is_marked(&self, t: &Technique) -> bool {
        self.marked.contains(&t.id)
    }

    /// The row a highlight at `from` moves to, as the filtered list stands:
    /// the nearest one below it (`down`) or above it that can be picked,
    /// or `from` when there is none.
    fn step_from(&self, from: usize, down: bool) -> usize {
        let filtered = self.filtered();
        let addable = |i: &usize| !self.is_marked(filtered[*i]);
        let next = if down {
            (from + 1..filtered.len()).find(addable)
        } else {
            (0..from.min(filtered.len())).rev().find(addable)
        };
        next.unwrap_or(from)
    }

    /// The row highlighted as a list appears: its first that can be picked.
    fn first_highlight(&self) -> usize {
        let filtered = self.filtered();
        filtered
            .iter()
            .position(|t| !self.is_marked(t))
            .unwrap_or(0)
    }

    /// Whether an empty library offers its button to the library (it does
    /// unless told otherwise).
    pub fn library_button(mut self, shown: bool) -> Self {
        self.library_button = shown;
        self
    }

    /// Whether it closed to open the technique library (its empty state's
    /// button): the screen opens it.
    pub fn opens_library(&self) -> bool {
        self.opens_library
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// The search as typed.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// The search field's id.
    pub fn search_id(&self) -> widget::Id {
        self.search.clone()
    }

    /// The library read completed: `None` when it could not be read. The
    /// list reads by name ([`NameOrder`]): in the library's order, the one
    /// changed last first, it read as no order at all in a list one picks a
    /// name from, and a technique moved each time it was edited. The search
    /// finds one just made.
    pub fn loaded(&mut self, list: Option<Vec<Technique>>) {
        self.failed = list.is_none();
        let mut all = list.unwrap_or_default();
        all.sort_by_cached_key(|t| (NameOrder::of(&t.name), t.id.clone()));
        self.all = Some(all);
        self.highlight = self.first_highlight();
    }

    /// Whether the library is still loading.
    pub fn is_loading(&self) -> bool {
        self.all.is_none()
    }

    /// The task that puts the keyboard in the search field when the picker
    /// opens (`autofocus: true`).
    pub fn focus<T: Send + 'static>(&self) -> Task<T> {
        iced::widget::operation::focus(self.search.clone())
    }

    /// The techniques the search lets through: those whose name, an alias or
    /// a tag it finds ([`Search`]); all of them for an empty query.
    pub fn filtered(&self) -> Vec<&Technique> {
        let all = self.all.as_deref().unwrap_or_default();
        let search = Search::of(&self.query);
        let matches = |t: &Technique| {
            search.finds(&t.name)
                || t.aliases.iter().any(|a| search.finds(a))
                || t.tags.iter().any(|tag| search.finds(tag))
        };
        all.iter().filter(|t| matches(t)).collect()
    }

    /// The highlighted technique: the first match that can be picked until
    /// Up, Down or the pointer moves the highlight; none when every match is
    /// added.
    pub fn highlighted(&self) -> Option<&Technique> {
        let filtered = self.filtered();
        let last = filtered.len().checked_sub(1)?;
        filtered
            .get(self.highlight.min(last))
            .copied()
            .filter(|t| !self.is_marked(t))
    }

    /// Where the list scrolls so the highlighted row shows whole, if it does
    /// not already.
    fn reveal_highlight(&self) -> Option<f32> {
        let heights: Vec<f32> = self.filtered().into_iter().map(row_height).collect();
        reveal(&heights, self.highlight, self.list_offset, LIST_MAX_HEIGHT)
    }

    /// The scroll that brings the highlighted row into view, once: Up and
    /// Down moved the highlight past the list's edge (or a search started
    /// over), so the list follows it.
    pub fn take_reveal<T: Send + 'static>(&mut self) -> Task<T> {
        match self.reveal.take() {
            Some(y) => iced::widget::operation::scroll_to(
                self.list.clone(),
                AbsoluteOffset {
                    x: None,
                    y: Some(y),
                },
            ),
            None => Task::none(),
        }
    }

    /// Handles `message`; `Some` when the picker closes: `Some(technique)`
    /// picked, `None` cancelled.
    pub fn update(&mut self, message: Message) -> Option<Option<Technique>> {
        match message {
            Message::Query(query) => {
                // A new search highlights its first match, at the top.
                self.query = query;
                self.highlight = self.first_highlight();
                self.keyed += 1;
                self.reveal = Some(0.0);
                // Not reported of a list that now fits: the pointer's row was
                // looked for where the longer one had been scrolled to.
                self.list_offset = 0.0;
                None
            }
            Message::Previous => {
                self.highlight = self.step_from(self.highlight, false);
                self.keyed += 1;
                self.reveal = self.reveal_highlight();
                None
            }
            Message::Next => {
                let last = self.filtered().len().saturating_sub(1);
                self.highlight = self.step_from(self.highlight.min(last), true);
                self.keyed += 1;
                self.reveal = self.reveal_highlight();
                None
            }
            // As the list lies: a row shown in part is not scrolled into view
            // under the pointer on it.
            Message::Point(row) => {
                if self.filtered().get(row).is_some_and(|t| !self.is_marked(t)) {
                    self.highlight = row;
                }
                None
            }
            Message::Scrolled(y) => {
                self.list_offset = y;
                None
            }
            Message::PickHighlighted => self.highlighted().map(|t| Some(t.clone())),
            Message::Cancel => Some(None),
            Message::OpenLibrary => {
                self.opens_library = self.library_button;
                Some(None)
            }
            // One already added stays as it is: the picker stays open.
            Message::Pick(id) => self
                .all
                .as_ref()
                .and_then(|all| all.iter().find(|t| t.id == id))
                .filter(|t| !self.is_marked(t))
                .map(|t| Some(t.clone())),
        }
    }

    /// The picker over the page, all in: the barrier and the centred card.
    pub fn view(&self) -> Element<'_, Message> {
        self.view_at(Fade::SHOWN)
    }

    /// The picker at `fade` (`confirm_dialog`'s module docs: its host keeps
    /// its `DialogMotion`).
    pub fn view_at(&self, fade: Fade) -> Element<'_, Message> {
        let header = container(column![
            confirm_dialog::title(self.title.as_str()),
            Space::new().height(12),
            search_field(&self.query, self.search.clone()),
        ])
        .padding(Padding {
            top: confirm_dialog::CARD_PADDING,
            right: confirm_dialog::CARD_PADDING,
            bottom: 12.0,
            left: confirm_dialog::CARD_PADDING,
        });
        let card = container(
            column![
                header,
                container(Space::new())
                    .width(Length::Fill)
                    .height(1)
                    .style(theme::fill(Studio::BORDER)),
                self.body(),
            ]
            .width(Length::Fill),
        )
        .width(WIDTH)
        .style(theme::dialog_card)
        // The rows' hover keeps inside the card's rounded corners.
        .clip(true);
        modal(container(card).padding(CARD_MARGIN).into(), fade)
    }

    fn body(&self) -> Element<'_, Message> {
        let Some(all) = &self.all else {
            return container(spinner(18.0, 2.0, Studio::TEXT_SECONDARY))
                .width(Length::Fill)
                .height(120)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .into();
        };
        if self.failed {
            return hint("Couldn\u{2019}t open the technique library. Try again in a moment.");
        }
        if all.is_empty() {
            if !self.library_button {
                return hint(EMPTY_LIBRARY);
            }
            return column![
                hint(EMPTY_LIBRARY),
                container(studio_button(OPEN_LIBRARY, Message::OpenLibrary).icon(Icon::Library))
                    .width(Length::Fill)
                    .align_x(Horizontal::Center)
                    .padding(Padding {
                        bottom: 24.0,
                        ..Padding::ZERO
                    }),
            ]
            .into();
        }
        let filtered = self.filtered();
        if filtered.is_empty() {
            return hint("No techniques match.");
        }
        let highlight = self.highlight.min(filtered.len() - 1);
        let heights: Vec<f32> = filtered.iter().map(|t| row_height(t)).collect();
        let (offset, keyed) = (self.list_offset, self.keyed);
        let rows = Column::with_children(filtered.into_iter().enumerate().map(|(i, t)| {
            // A row Return cannot pick is never drawn as the one it
            // would: with every match added, the first one stood
            // highlighted while Return did nothing.
            let added = self.is_marked(t);
            let highlighted = i == highlight && !added;
            // The ring is on the highlighted row, or on none: Tab comes to
            // it, and it goes where the highlight does. Left behind, it was
            // on one row while the other lit up, and Return picked the first.
            let name = match highlighted {
                true => "highlighted".to_string(),
                false => format!("technique {}", t.id),
            };
            control(technique_row(t, highlighted, added))
                .named(name)
                .current(highlighted)
                .into()
        }))
        .width(Length::Fill)
        .padding(LIST_PADDING);
        let list = scrollable(column_of("techniques", rows))
            .id(self.list.clone())
            .on_scroll(|viewport| Message::Scrolled(viewport.absolute_offset().y))
            .fading();
        // The pointer moves the one highlight, as in the Mac's lists: a row
        // under it lit up by itself beside the one Return picks, in the same
        // shade, and the two read as both chosen. Only a pointer that moves,
        // or that the wheel scrolls the list under: at rest, it leaves the
        // highlight to Up and Down.
        let pointed = Wrap::<Message, Wheel>::new(
            list,
            Box::new(move |wheel, event, bounds, cursor, shell| {
                let looks = match event {
                    Event::Mouse(mouse::Event::CursorMoved { .. }) => true,
                    Event::Mouse(mouse::Event::WheelScrolled { .. }) => {
                        wheel.turned = Some(keyed);
                        false
                    }
                    // The list says where the wheel left it a frame later.
                    Event::Window(window::Event::RedrawRequested(_)) => {
                        let scrolled = std::mem::replace(&mut wheel.offset, offset) != offset;
                        scrolled && wheel.turned == Some(keyed)
                    }
                    _ => false,
                };
                let row = cursor
                    .position_over(bounds)
                    .filter(|_| looks)
                    .and_then(|at| row_at(&heights, at.y - bounds.y + offset));
                if let Some(row) = row.filter(|row| *row != highlight) {
                    shell.publish(Message::Point(row));
                }
            }),
        );
        container(pointed)
            .width(Length::Fill)
            .max_height(LIST_MAX_HEIGHT)
            .into()
    }
}

/// The list's inset inside the card, under the search.
const LIST_PADDING: f32 = 6.0;

/// The card at its tallest: the header (the padding, an 18 px title, 12,
/// the field, 12), the rule and the list at its cap. The card hangs from
/// the top of a box this tall centred in the window, where a full list's
/// card is centred, and keeps its top there however short the list.
const CARD_MAX_HEIGHT: f32 =
    confirm_dialog::CARD_PADDING + 18.0 + 12.0 + theme::FIELD_HEIGHT + 12.0 + 1.0 + LIST_MAX_HEIGHT;

/// `_SearchField`: `DESIGN.md`'s text field (28 px, `WELL`, radius 6, an
/// inset outline, the accent at 60 % while focused, 12 px text) with a
/// 14 px search glyph inside its left end: the field's text starts past it.
fn search_field(query: &str, id: widget::Id) -> Element<'_, Message> {
    let field = text_input("Search techniques", query)
        .id(id)
        .on_input(Message::Query)
        .size(theme::FIELD_TEXT_SIZE)
        .line_height(Pixels(theme::type_scale::LINE))
        .padding(Padding {
            left: SEARCH_TEXT_INSET,
            ..theme::FIELD_PADDING
        })
        .caret_color(Studio::ACCENT)
        .style(theme::field);
    stack![
        field,
        container(icons::icon(Icon::Search, 14.0, Studio::TEXT_FAINT))
            .padding(Padding {
                left: 9.0,
                ..Padding::ZERO
            })
            .height(theme::FIELD_HEIGHT)
            .align_y(Vertical::Center),
    ]
    .width(Length::Fill)
    .into()
}

/// Where the search field's text starts: past the glyph's 9 px inset, the
/// 14 px glyph and a 7 px gap.
pub const SEARCH_TEXT_INSET: f32 = 9.0 + 14.0 + 7.0;

/// A row's height, as [`technique_row`] lays it out: its 6 px padding above
/// and below, the name's line, and the tags' line when it has tags.
fn row_height(t: &Technique) -> f32 {
    12.0 + theme::type_scale::LINE + if t.tags.is_empty() { 0.0 } else { 14.0 }
}

/// The offset a list scrolled to `offset`, `viewport` tall, scrolls to so
/// row `index` of rows `heights` tall shows whole (the list's padding
/// included at its ends); `None` when it already does, or the list fits.
fn reveal(heights: &[f32], index: usize, offset: f32, viewport: f32) -> Option<f32> {
    let content = 2.0 * LIST_PADDING + heights.iter().sum::<f32>();
    if content <= viewport || index >= heights.len() {
        return None;
    }
    let top = LIST_PADDING + heights[..index].iter().sum::<f32>();
    let bottom = top + heights[index];
    let first = index == 0;
    let last = index + 1 == heights.len();
    if top < offset {
        Some(if first { 0.0 } else { top })
    } else if bottom > offset + viewport {
        Some(if last {
            content - viewport
        } else {
            bottom - viewport
        })
    } else {
        None
    }
}

/// What the list knows of the wheel turned over it.
#[derive(Default)]
struct Wheel {
    /// How far the list was scrolled at the last frame.
    offset: f32,
    /// [`TechniquePicker::keyed`] as the wheel was last turned.
    turned: Option<usize>,
}

/// The row of rows `heights` tall that lies `y` down their list, or `None`
/// over the list's padding.
fn row_at(heights: &[f32], y: f32) -> Option<usize> {
    let mut bottom = LIST_PADDING;
    if y < bottom {
        return None;
    }
    heights.iter().position(|height| {
        bottom += height;
        y < bottom
    })
}

/// `_TechniqueRow`: a list row (`HOVER` while `highlighted`, radius 4),
/// 10 px in: a 14 px `TEXT_SECONDARY` waypoints glyph, the name (12 px
/// medium) and, when it has tags, the first of them and how many more
/// ([`tag_line`]) under it (11 px `TEXT_FAINT`), one line each. One already
/// `added` here ends in a check and "Added" (11 px `TEXT_FAINT`) and takes
/// no tap.
fn technique_row(t: &Technique, highlighted: bool, added: bool) -> Element<'_, Message> {
    let mut labels = column![name_tooltip(
        studio_text(t.name.as_str())
            .size(theme::type_scale::BODY)
            .line_height(Pixels(theme::type_scale::LINE))
            .font(font::MEDIUM)
            .color(Studio::TEXT_PRIMARY)
            .ellipsis_middle(),
        t.name.as_str(),
    )]
    .width(Length::Fill);
    if !t.tags.is_empty() {
        labels = labels.push(tag_line(&t.tags));
    }
    let mut content = row![
        icons::icon(Icon::Waypoints, 14.0, Studio::TEXT_SECONDARY),
        labels,
    ]
    .spacing(10)
    .align_y(Vertical::Center);
    if added {
        content = content.push(
            row![
                icons::icon(Icon::Check, 12.0, Studio::TEXT_FAINT),
                text(ADDED)
                    .size(theme::type_scale::LABEL)
                    .line_height(Pixels(14.0))
                    .color(Studio::TEXT_FAINT),
            ]
            .spacing(4)
            .align_y(Vertical::Center),
        );
    }
    button(content)
        .width(Length::Fill)
        .padding([6, 10])
        .style(move |_, _| row_style(highlighted))
        .on_press_maybe((!added).then(|| Message::Pick(t.id.clone())))
        .into()
}

/// `tags` on one line, one after the other from the left, whichever way
/// each of them reads.
fn in_order(tags: &[String]) -> String {
    match tags {
        [tag] => tag.clone(),
        tags => {
            let tags: Vec<_> = tags.iter().map(|tag| isolated(tag)).collect();
            tags.join(" · ")
        }
    }
}

/// A row's line of a technique's `tags`: the first [`MAX_CHIPS`] joined by
/// " · ", then how many more ("Belt · Twang · Cry +19"), as a library card
/// shows them; every tag in a tooltip where the line leaves some out. Tags
/// too long for the row are cut at their end, before the count, which
/// keeps its room: cut in the middle, the start of one tag and the end of
/// another read as one ("Estill Voice Training · Contem…ech-level singing
/// +19"). A tag alone is cut in the middle, as a tag is everywhere
/// ([`with_whole_tag`]).
fn tag_line(tags: &[String]) -> Element<'_, Message> {
    let line = |content: String| {
        studio_text(content)
            .size(theme::type_scale::LABEL)
            .line_height(Pixels(14.0))
            .font(font::REGULAR)
            .color(Studio::TEXT_FAINT)
    };
    let whole = in_order(tags);
    let first = in_order(&tags[..tags.len().min(MAX_CHIPS)]);
    let first = if tags.len() == 1 {
        line(first).ellipsis_middle()
    } else {
        line(first).ellipsis(1)
    };
    let more = tags.len().saturating_sub(MAX_CHIPS);
    if more == 0 {
        return with_whole_tag(first, &whole);
    }
    // The count stands over the end of the tags' own padding: in a row, laid
    // out after them, it had what they left it.
    let more = format!("+{more}");
    let room = TAG_COUNT_GAP + line_width(&more, theme::type_scale::LABEL, font::REGULAR).ceil();
    let line = stack![
        container(first).padding(Padding::ZERO.right(room)),
        container(line(more)).align_right(Length::Fill),
    ];
    material_tooltip(line, whole, 6.0)
        .max_width(WHOLE_TAG_TIP_WIDTH)
        .into()
}

/// The space between a row's tags and how many more there are.
const TAG_COUNT_GAP: f32 = 4.0;

/// What a row already marked where the picked one lands says.
pub const ADDED: &str = "Added";

/// A list row's face: `HOVER` while it is the highlighted row, radius 4.
fn row_style(highlighted: bool) -> button::Style {
    button::Style {
        background: highlighted.then_some(Studio::HOVER.into()),
        text_color: Studio::TEXT_PRIMARY,
        border: iced::Border {
            radius: theme::radius::SMALL.into(),
            ..iced::Border::default()
        },
        shadow: iced::Shadow::default(),
        snap: true,
    }
}

/// `_Hint`: a faint centred message (12 px `TEXT_FAINT`), 20 / 28 padding.
fn hint(label: &str) -> Element<'_, Message> {
    container(
        text(label)
            .size(theme::type_scale::BODY)
            .line_height(1.5)
            .align_x(Horizontal::Center)
            .width(Length::Fill)
            .color(Studio::TEXT_FAINT),
    )
    .width(Length::Fill)
    .padding([28, 20])
    .into()
}

/// `content` over the studio dialogs' dismissible barrier
/// (`Color(0xB0000000)`), as `confirm_dialog::modal` draws it: a tap on the
/// barrier cancels, the card takes its own taps (neither while it settles,
/// `confirm_dialog::settling`), Escape cancels and no key reaches what lies
/// beneath. Both at `fade` (the card as one layer).
/// Centred across; down, hung from the top of a box as tall as the card at
/// its tallest ([`CARD_MAX_HEIGHT`]), centred, so it keeps its place as the
/// list filters. Up and Down move the highlight ([`ArrowKeys`]) and Return
/// picks it.
fn modal(content: Element<'_, Message>, fade: Fade) -> Element<'_, Message> {
    let barrier = barrier(theme::DIALOG_BARRIER, fade.barrier, Some(Message::Cancel));
    let card = container(confirm_dialog::modal_card(fade.card(content)))
        .height(CARD_MAX_HEIGHT + 2.0 * CARD_MARGIN)
        .align_y(Vertical::Top);
    let layers = settling(stack![barrier, center(card)], fade);
    let modal = Wrap::<Message, ()>::new(
        // A dialog route's scope: Tab goes round its fields.
        focus_scope(layers),
        Box::new(|_, event, _, _, shell| {
            if let Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(named),
                ..
            }) = event
            {
                match named {
                    keyboard::key::Named::Escape => shell.publish(Message::Cancel),
                    keyboard::key::Named::Enter if !shell.is_event_captured() => {
                        shell.publish(Message::PickHighlighted);
                    }
                    _ => {}
                }
            }
            if let Event::Keyboard(_) = event {
                // The picker holds the keyboard (its search field has
                // already had its turn).
                shell.capture_event();
            }
        }),
    );
    Element::new(ArrowKeys {
        content: modal.into(),
    })
}

/// The space around the card ([`TechniquePicker::view_at`]'s padding).
const CARD_MARGIN: f32 = 24.0;

/// Takes Up and Down (with no modifier) before its content sees them, as
/// [`Message::Previous`] and [`Message::Next`]: the search field's own Up
/// and Down move its caret to the ends of the text, under the typing. With
/// Shift they are still the field's, selecting. Home and End are the field's
/// alone: on a row of the list's, whose ring keeps to the highlight, they do
/// nothing.
struct ArrowKeys<'a> {
    content: Element<'a, Message>,
}

impl Widget<Message, Theme, Renderer> for ArrowKeys<'_> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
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

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
        viewport: &Rectangle,
    ) {
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(named),
            modifiers,
            ..
        }) = event
        {
            let step = match named {
                keyboard::key::Named::ArrowUp => Some(Message::Previous),
                keyboard::key::Named::ArrowDown => Some(Message::Next),
                _ => None,
            };
            let to_an_end = matches!(
                named,
                keyboard::key::Named::Home | keyboard::key::Named::End
            );
            if let Some(step) = step.filter(|_| modifiers.is_empty()) {
                shell.publish(step);
                shell.capture_event();
                return;
            }
            if to_an_end && focus_ring::shows() {
                shell.capture_event();
                return;
            }
        }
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
        tree: &Tree,
        layout: Layout<'_>,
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
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests;
