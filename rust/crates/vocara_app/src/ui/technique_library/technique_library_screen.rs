//! Port of `ui/technique_library/technique_library_screen.dart`: the
//! technique library home — a flat pool of vocal techniques browsed by a tag
//! filter plus search. Framework agnostic: tags (including framework tags
//! like EVT/CVT) are the only organizing axis, and a technique can carry
//! many.
//!
//! The page, drawn as the library is (`DESIGN.md`, the approved
//! `Home.dc.html`): its unified toolbar (back, the title, then — once there
//! is something to search — the search field, and the New technique icon
//! button at its right end); below it the spinner, the read error with
//! Retry, the empty state, or the "Techniques" heading with its count and
//! the tag filter (a pop-up button) over the grid of cards, or a line
//! saying nothing matches the search or the filter ([`no_match`]). A card
//! opens its technique; hovered, it
//! lifts and shows its trash (delete, after a confirmation); a right click
//! on it opens its menu (Open, Edit…, Delete…); its tags filter the
//! library.
//!
//! The view model's work runs off the UI thread ([`task`]); what it reports
//! comes back as [`Message::Landed`]. The Dart screen's own `await`s keep
//! their order: a create that finished opens its technique (or says it
//! could not), a delete that finished says whether it failed and lets the
//! next confirmed one run, and the return from a technique's page reloads
//! the list and opens card taps again.
//!
//! A card is the library's (`DESIGN.md`, Cards): radius 8, `#18181C` with
//! an inset `Studio::BORDER` outline; under the pointer it lifts to
//! `#1C1C21` with a `#3A3A43` outline and a soft shadow, over 120 ms,
//! linear (the Dart `AnimatedContainer`'s timing).
//!
//! The page draws its snack bars itself, over its bottom edge, while
//! it is on top; once it leaves (or is covered) the app keeps them up over
//! the page on top (`app::messenger`), as Dart's `ScaffoldMessenger`, above
//! every page, did. A new one waits behind the ones up, as `showSnackBar`
//! queued it; each slides up and back down as Material's fixed snack bar
//! did, its time counted from the end of its entrance (`ui::snack`); the
//! timer is a subscription.

mod anchored;
/// The page's message for what its snack bars report.
fn snack_message(event: SnackEvent) -> Message {
    match event {
        SnackEvent::Expired(seq) => Message::SnackExpired(seq),
        SnackEvent::Frame(at) => Message::SnackFrame(at),
        SnackEvent::Swiped(seq) => Message::SnackSwiped(seq),
    }
}

#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::alignment::{Horizontal, Vertical};
use iced::keyboard::key::Named;
use iced::widget::{center, column, container, hover, responsive, row, stack, Column, Row, Space};
use iced::{Element, Length, Padding, Task};
use vocara_model::models::technique::Technique;
use vocara_model::util::dart_string;
use vocara_store::sync::sync_engine::RemoteApplied;

use crate::app::library::{Library, RemoteAppliedBroadcast};

use self::anchored::Anchored;
use super::view_model::technique_library_view_model::{
    delete_body, CreateError, Done, Effect, TechniqueLibraryViewModel, UNTAGGED_FILTER,
};
use super::widgets::technique_dialogs::NewTechniqueDialog;
use crate::router::{Navigation, Route};
use crate::services::Services;
use crate::ui::core::icons::{self, Icon};
use crate::ui::core::theme::{self, bare_button, boxed, font, height, radius, type_scale, Studio};
use crate::ui::core::widgets::animated::animated_container;
use crate::ui::core::widgets::button::{self, button};
use crate::ui::core::widgets::confirm_dialog::ConfirmDialog;
use crate::ui::core::widgets::controls::{icon_button, popup_button};
use crate::ui::core::widgets::fading_scrollbar::{fading_scrollbar, scrollable, Fading};
use crate::ui::core::widgets::fatal_open_screen::{LIBRARY_UNREADABLE, REVEAL_LIBRARY};
use crate::ui::core::widgets::focus_ring::{opened_by_key, Opener, DELETE_KEYS};
use crate::ui::core::widgets::focus_traversal::card_grid;
use crate::ui::core::widgets::just_placed::just_placed;
use crate::ui::core::widgets::keyed::keyed;
use crate::ui::core::widgets::line_icon::glyphs;
use crate::ui::core::widgets::material_tooltip::{material_tooltip, name_tooltip};
use crate::ui::core::widgets::on_escape::on_escape_back;
use crate::ui::core::widgets::studio_button::studio_button;
use crate::ui::core::widgets::studio_hint::spinner;
use crate::ui::core::widgets::studio_text::{line_width, studio_text};
use crate::ui::core::widgets::text_field::text_input;
use crate::ui::core::widgets::toolbar;
use crate::ui::home::widgets::practice_project_card::{
    card_id, card_look, with_card_menu, DELETE, DELETE_KEY, FILL_HOVERED, RENAME_KEY,
};
use crate::ui::snack::{self, fixed_bar, SnackEvent, SnackQueue, SnackStyle};
use crate::ui::song_practice_detail::widgets::mixer_shared::current_row;
use crate::ui::song_practice_detail::widgets::track_context_menu::StudioMenuItem;
use crate::ui::{Screen, SnackBar, Update};
use crate::util::finder::open_in_finder;
use crate::util::ActionError;

/// The snack bar after a create that did not happen.
pub const CREATE_FAILED: &str = "Couldn\u{2019}t create the technique.";
/// The snack bar after a delete that did not happen.
pub const DELETE_FAILED: &str = "Couldn\u{2019}t delete the technique.";

/// How long a snack bar shows (Material's default, 4 s).
pub const SNACK_DURATION: Duration = Duration::from_millis(4000);

/// The library's padding, as Home's: 28 above the heading, 32 at the sides
/// and the bottom.
pub const LIBRARY_PADDING: Padding = Padding {
    top: 28.0,
    right: 32.0,
    bottom: 32.0,
    left: 32.0,
};
/// The space between the heading and the first row of cards.
pub const HEADING_GAP: f32 = 16.0;
/// The heading row's height (the 15 px heading's 20 px line; the 22 px
/// tag filter beside it).
pub const HEADING_HEIGHT: f32 = 22.0;
/// How long a card takes to lift (`AnimatedContainer`).
pub const CARD_ANIMATION: Duration = Duration::from_millis(120);

/// The widest a card gets (`maxCrossAxisExtent`, Home's).
pub const CARD_MAX_WIDTH: f32 = 280.0;
/// Every card's height (`mainAxisExtent`): the name, two lines of summary
/// and the tag row in the card's padding (10 + 18 + 4 + 32 + 10 + 18 + 12).
pub const CARD_HEIGHT: f32 = 104.0;
/// The space between cards, both ways.
pub const CARD_SPACING: f32 = 16.0;
/// At most this many tags show on a card, then a "+N" marker.
pub const MAX_CHIPS: usize = 3;
/// The space between a card's tags, and before their "+N".
const TAG_SPACING: f32 = 4.0;
/// A tag's padding, at each side of its text.
const TAG_PADDING: f32 = 6.0;
/// The padding at each side of a card's "+N".
const TAG_COUNT_PADDING: f32 = 2.0;

/// How far a card's name stops short of its padding, for the trash its
/// hover shows at the top right: 6 px in, a panel button wide, 4 px clear
/// of the name, less the card's 12 px padding.
pub const TRASH_ROOM: f32 = 6.0 + height::PANEL_BUTTON + 4.0 - 12.0;

/// The trash button's tooltip, on a card and on the technique's page: the
/// page's said "Delete", the card's "Delete technique".
pub const DELETE_TIP: &str = "Delete technique";
/// The card menu's first two rows (then [`DELETE`], as a practice's).
pub const OPEN: &str = "Open";
pub const EDIT: &str = "Edit\u{2026}";
/// The tag row's height.
pub const TAG_HEIGHT: f32 = 18.0;

/// The search field's width in the toolbar.
pub const SEARCH_WIDTH: f32 = 220.0;
/// The widest the tag filter's pop-up button gets.
pub const TAG_FILTER_MAX_WIDTH: f32 = 200.0;
/// The tag menu's width.
pub const MENU_WIDTH: f32 = 220.0;

/// The search field's clear button's tooltip.
pub const CLEAR_SEARCH: &str = "Clear search";

/// The tooltip of the chip of the tag the library is filtered by, which a
/// tap clears.
pub const SHOW_ALL_TIP: &str = "Show all techniques";

/// The empty library's button.
pub const NEW_TECHNIQUE: &str = "New technique";

/// The search field's id.
pub const SEARCH: iced::widget::Id = iced::widget::Id::new("technique-library-search");

/// The technique library page.
#[derive(Debug)]
pub struct TechniqueLibraryScreen {
    /// The view model (boxed: every page sits in one enum, and its state
    /// is large).
    vm: Box<TechniqueLibraryViewModel>,
    /// Guards against a double-tap pushing the detail route twice (two
    /// stacked identical screens the user must back out of twice). Released
    /// when the pushed page comes back.
    opening: bool,
    /// The grid's scrollable, and how far down it was last scrolled: the
    /// technique page pushed over the library takes its widgets with it
    /// (the pages beneath are not drawn), so its pop puts the offset back.
    grid_id: iced::widget::Id,
    grid_scroll: f32,
    /// The card a key opened last, which has the ring again once its page is
    /// left.
    opener: Option<Opener>,
    /// What the sync engine announces after applying remote rows (the
    /// library's broadcast): a freshness reload.
    remote_applied: Arc<RemoteAppliedBroadcast>,
    library: Arc<Library>,
    /// The name typed for a new technique, until there is one.
    typed: Option<String>,
    /// Whether the tag filter's menu is open.
    tag_menu: bool,
    /// The technique whose Delete is counting its markers. The question
    /// waits for the count, so it no longer covered the cards at once: a
    /// second press stacked a second question.
    counting: Option<String>,
    /// Deletes confirmed while another still ran, in order: each runs once
    /// the one before it is done (Dart's `while (running) await
    /// _nextChange(...)`).
    queued_deletes: VecDeque<String>,
    /// The snack bars: the first shows, the rest wait their turn (the
    /// `ScaffoldMessenger` queue).
    snacks: SnackQueue,
}

/// What the library reacts to.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// The header's back chevron (`popOrGo(context, Routes.home)`).
    Back,
    /// The search text changed.
    Query(String),
    /// The technique grid scrolled to this offset (kept, to put the grid
    /// back where it was when the technique opened over it is popped).
    GridScrolled(f32),
    /// The tag filter: open its menu, close it, or pick an entry (`None`
    /// for "All tags", [`UNTAGGED_FILTER`] for "Untagged").
    OpenTagMenu,
    DismissTagMenu,
    PickTag(Option<String>),
    /// A card's tag chip: filter to that tag, or, the tag the library is
    /// filtered by, show every technique again.
    TapTag(String),
    /// The empty result's Clear: the search and the tag filter cleared.
    ClearFilters,
    /// "New technique": ask for a name.
    NewTechnique,
    /// The new-technique dialog closed: the name to create, or `None`.
    NewTechniqueNamed(Option<String>),
    /// A card was tapped, or its menu's Open: open its technique.
    Open(String),
    /// A card menu's Edit…: open its technique on the edit form.
    Edit(String),
    /// A card's trash: confirm, then delete.
    Delete {
        id: String,
        name: String,
    },
    /// The delete confirmation closed.
    DeleteConfirmed {
        id: String,
        confirmed: bool,
    },
    /// The read error's Retry.
    Retry,
    /// The read error's way to the library folder.
    RevealLibrary,
    /// A view model effect reported.
    Landed(Done),
    /// Sync applied remote changes (`Persistence.remoteApplied`).
    ///
    /// SEAM: nothing sends it until the library exposes the remote-applied
    /// stream (`vocara_services::persistence`); then the screen's
    /// subscription forwards each event here. With no sync configured the
    /// Dart stream never fired either.
    RemoteApplied(RemoteApplied),
    /// The showing snack bar's time is up.
    SnackExpired(u64),
    /// A frame while a snack bar enters or leaves.
    SnackFrame(Instant),
    /// Snack bar `n` was swiped away.
    SnackSwiped(u64),
}

/// What handling one message asked for: the view model's work, to run off
/// the UI thread, and the rest of the update.
struct Step {
    effects: Vec<Effect>,
    update: Update<Message>,
}

impl Step {
    fn none() -> Self {
        Update::none().into()
    }

    fn effect(effect: Option<Effect>) -> Self {
        Self {
            effects: effect.into_iter().collect(),
            update: Update::none(),
        }
    }

    fn into_update(self) -> Update<Message> {
        self.effects
            .into_iter()
            .fold(self.update, |update, effect| update.and_task(task(effect)))
    }
}

impl From<Update<Message>> for Step {
    fn from(update: Update<Message>) -> Self {
        Self {
            effects: Vec::new(),
            update,
        }
    }
}

impl From<Task<Message>> for Step {
    fn from(task: Task<Message>) -> Self {
        Update::task(task).into()
    }
}

/// Runs a view model effect on a blocking thread; what it reports comes
/// back as [`Message::Landed`] — a delete's media cleanup after its rows,
/// in that order, whether or not the page is still there to hear it.
pub fn task(effect: Effect) -> Task<Message> {
    let lost = effect.lost("the worker was lost");
    Task::perform(crate::util::blocking(move || effect.run()), move |joined| {
        joined.unwrap_or((lost, None))
    })
    .then(|(done, cleanup)| {
        let landed = Task::done(Message::Landed(done));
        match cleanup {
            None => landed,
            Some(cleanup) => {
                let lost = cleanup.lost();
                landed.chain(Task::perform(
                    crate::util::blocking(move || cleanup.run()),
                    move |joined| Message::Landed(joined.unwrap_or(lost)),
                ))
            }
        }
    })
}

impl TechniqueLibraryScreen {
    /// The page over the shared repositories, its first load started.
    pub fn new(services: &Services) -> (Self, Task<Message>) {
        let (screen, load) = Self::open(services);
        (screen, Step::effect(load).into_update().task)
    }

    fn open(services: &Services) -> (Self, Option<Effect>) {
        let (vm, load) = TechniqueLibraryViewModel::new(
            services.technique_repo.clone(),
            services.technique_media.clone(),
        );
        let screen = Self {
            vm: Box::new(vm),
            opening: false,
            opener: None,
            grid_id: iced::widget::Id::unique(),
            grid_scroll: 0.0,
            remote_applied: services.library.remote_applied.clone(),
            library: Arc::clone(&services.library),
            typed: None,
            tag_menu: false,
            counting: None,
            queued_deletes: VecDeque::new(),
            snacks: SnackQueue::new(),
        };
        (screen, load)
    }

    /// The view model.
    pub fn view_model(&self) -> &TechniqueLibraryViewModel {
        &self.vm
    }

    /// The snack bar showing, if any.
    pub fn snack(&self) -> Option<&str> {
        self.snacks.current().map(|s| s.text.as_str())
    }

    /// Whether the tag filter's menu is open.
    pub fn tag_menu_open(&self) -> bool {
        self.tag_menu
    }

    fn handle(&mut self, message: Message) -> Step {
        match message {
            Message::Back => Update::pop_or_go(Route::Home).into(),
            Message::GridScrolled(y) => {
                self.grid_scroll = y;
                Step::none()
            }
            Message::Query(q) => {
                self.vm.set_query(q);
                Step::none()
            }
            Message::OpenTagMenu => {
                self.tag_menu = true;
                Step::none()
            }
            Message::DismissTagMenu => {
                self.tag_menu = false;
                Step::none()
            }
            Message::PickTag(tag) => {
                self.vm.set_tag(tag);
                self.tag_menu = false;
                Step::none()
            }
            // The active tag's chip, highlighted, reads as a toggle: a second
            // tap shows every technique again (it did nothing, and only the
            // filter's menu cleared it).
            Message::TapTag(tag) => {
                let active = self.vm.is_tag_active(&tag);
                self.vm.set_tag((!active).then_some(tag));
                Step::none()
            }
            Message::ClearFilters => {
                self.vm.set_query(String::new());
                self.vm.set_tag(None);
                Step::none()
            }
            Message::NewTechnique => self.show_new_technique_dialog().into(),
            Message::NewTechniqueNamed(name) => self.create(name),
            Message::Open(id) => self.open_page(Route::Technique { id }),
            Message::Edit(id) => self.open_page(Route::TechniqueEdit { id }),
            // The markers on takes that use it counted first, which the
            // question gives.
            Message::Delete { id, name } => {
                if self.counting.is_some() {
                    return Step::none();
                }
                self.counting = Some(id.clone());
                Step::effect(Some(self.vm.count_markers(id, name)))
            }
            Message::Landed(Done::MarkersCounted { id, name, markers }) => {
                if self.counting.as_ref() != Some(&id) {
                    return Step::none();
                }
                self.counting = None;
                // Not over the technique's page opened meanwhile, nor for a
                // technique deleted meanwhile (on another device, say).
                if self.opening {
                    return Step::none();
                }
                let Some(technique) = self.vm.all().iter().find(|t| t.id == id) else {
                    return Step::none();
                };
                let body = delete_body(technique.media.len(), markers);
                Update::dialog(
                    ConfirmDialog::new(format!("Delete \u{201c}{name}\u{201d}?")).body(body),
                    move |result| Message::DeleteConfirmed {
                        id,
                        confirmed: result.confirmed(),
                    },
                )
                .into()
            }
            Message::DeleteConfirmed { id, confirmed } => {
                if !confirmed {
                    return Step::none();
                }
                // One delete at a time, and the command drops a second as
                // re-entry: one confirmed while another still cleaned up its
                // media was ignored, then reported as failed. It runs once
                // that one is done instead.
                if self.vm.delete_technique().running() {
                    self.queued_deletes.push_back(id);
                    return Step::none();
                }
                Step::effect(self.vm.execute_delete(id))
            }
            Message::Retry => Step::effect(self.vm.execute_load()),
            // The library's, which `update` has.
            Message::RevealLibrary => Step::none(),
            Message::Landed(done) => self.landed(done),
            Message::RemoteApplied(event) => Step::effect(self.vm.on_remote_applied(&event)),
            Message::SnackExpired(seq) => {
                self.snacks.expired(seq, snack::now());
                Step::none()
            }
            Message::SnackFrame(at) => {
                self.snacks.frame(at);
                Step::none()
            }
            Message::SnackSwiped(seq) => {
                self.snacks.swiped(seq, snack::now());
                Step::none()
            }
        }
    }

    /// `showNewTechniqueDialog(context)`, on the app's dialog stack; the
    /// name comes back as [`Message::NewTechniqueNamed`].
    fn show_new_technique_dialog(&mut self) -> Update<Message> {
        // The name of one that couldn't be created is still there.
        let typed = match self.vm.create_technique().running() {
            true => None,
            false => self.typed.take(),
        };
        self.new_technique_dialog(|dialog| match typed {
            Some(name) => dialog.named(&name),
            None => dialog,
        })
    }

    /// The new-technique dialog, refusing the library's names, on the app's
    /// dialog stack; `over` the name of a create that failed, or that
    /// refused the name.
    fn new_technique_dialog(
        &self,
        over: impl FnOnce(NewTechniqueDialog) -> NewTechniqueDialog,
    ) -> Update<Message> {
        let taken = self.vm.all().iter().map(|t| t.name.clone());
        let dialog = over(NewTechniqueDialog::new().taken(taken));
        Update::dialog(dialog, |result| Message::NewTechniqueNamed(result.text()))
    }

    /// `_createTechnique` once the dialog gave a name: create it; the rest
    /// follows when the create lands.
    fn create(&mut self, name: Option<String>) -> Step {
        let Some(name) = name else {
            return Step::none();
        };
        match self.vm.execute_create(name.clone()) {
            Some(effect) => {
                self.typed = Some(name);
                Step::effect(Some(effect))
            }
            // Dropped as re-entry: the `await` returned at once, with no
            // created technique to open.
            None => {
                self.show_snack(CREATE_FAILED);
                Step::none()
            }
        }
    }

    /// `_openDetail`: pushes the technique's page, `route`, unless an open
    /// is already in flight (a rapid second tap is ignored).
    fn open_detail(&mut self, route: Route) -> Option<Navigation> {
        if self.opening {
            return None;
        }
        self.opening = true;
        self.opener = match &route {
            Route::Technique { id } | Route::TechniqueEdit { id } => opened_by_key(card_id(id)),
            _ => None,
        };
        Some(Navigation::Push(route))
    }

    /// [`Self::open_detail`], as all a message asked for.
    fn open_page(&mut self, route: Route) -> Step {
        match self.open_detail(route) {
            Some(navigation) => Update::navigate(navigation).into(),
            None => Step::none(),
        }
    }

    /// A view model effect reported: land it, then carry on where the Dart
    /// screen's `await` of a create or delete resumed.
    fn landed(&mut self, done: Done) -> Step {
        let creating = self.vm.create_technique().running();
        let deleting = self.vm.delete_technique().running();
        let mut step = Step::effect(self.vm.land(done));
        // The menu hangs under the tag filter, which shows only while there
        // is something to filter: with the library emptied it closes (Dart's
        // popup route stayed up, offering "All tags 0").
        if self.vm.all().is_empty() {
            self.tag_menu = false;
        }
        if creating && !self.vm.create_technique().running() {
            match self.vm.create_technique().result() {
                Some(Ok(technique)) => {
                    let id = technique.id.clone();
                    self.typed = None;
                    if let Some(navigation) = self.open_detail(Route::Technique { id }) {
                        step.update = step.update.and_navigate(navigation);
                    }
                }
                // Another technique has the name after all: the dialog
                // again, its field marked and focused, as Create refuses a
                // name the list has.
                Some(Err(ActionError::Failed(CreateError::NameTaken(name)))) => {
                    let name = name.clone();
                    self.typed = None;
                    step.update.dialog = self.new_technique_dialog(|d| d.refused(&name)).dialog;
                }
                _ => self.show_not_saved(CREATE_FAILED),
            }
        }
        if deleting && !self.vm.delete_technique().running() {
            if !self.vm.delete_technique().completed() {
                self.show_not_saved(DELETE_FAILED);
            }
            // The next confirmed delete, which waited for this one.
            if let Some(id) = self.queued_deletes.pop_front() {
                step.effects.extend(self.vm.execute_delete(id));
            }
        }
        step
    }

    /// Shows [said], what wasn't saved, with why when that is known.
    fn show_not_saved(&mut self, said: &str) {
        let message = self.library.not_saved(said, "");
        self.show_snack(&message);
    }

    /// `showSnackBar(SnackBar(content: Text(text)))`: shown now, or after
    /// the ones before it.
    fn show_snack(&mut self, text: &str) {
        let bar = SnackBar::new(text, SNACK_DURATION, false, SnackStyle::Fixed, fixed_bar);
        self.snacks.show(bar, snack::now());
    }

    // ---------------------------------------------------------------- view

    /// The page's toolbar (`widgets::toolbar`, as the library's): the back
    /// button and the title, then — once there is something to search — the
    /// search field, and the New technique icon button at its right end.
    fn header(&self) -> Element<'_, Message> {
        let mut bar = row![
            toolbar::back_button(Message::Back),
            Space::new().width(4),
            toolbar::title("Technique library"),
            Space::new().width(Length::Fill),
        ]
        .height(Length::Fill)
        .align_y(Vertical::Center);
        // The search only appears once there's something to search.
        if !self.vm.all().is_empty() {
            bar = bar
                .push(search_field(self.vm.query()))
                .push(Space::new().width(10));
        }
        bar = bar.push(icon_button(glyphs::PLUS, Message::NewTechnique).tooltip("New technique"));
        toolbar::page_toolbar(bar)
    }

    /// The tag filter: a pop-up button naming the active filter, which
    /// opens an anchored, scrollable menu of all tags. Scales to any number
    /// of tags without widening the row.
    fn tag_filter(&self) -> Element<'_, Message> {
        let label = match self.vm.active_tag() {
            None => "All tags",
            Some(UNTAGGED_FILTER) => "Untagged",
            Some(tag) => tag,
        };
        // The button's own cap, which cuts the label and keeps the chevron:
        // a container's squeezed the chevron of a long tag to a dot.
        let trigger = popup_button(label, Some(Message::OpenTagMenu))
            .placeholder(self.vm.active_tag().is_none())
            .max_width(TAG_FILTER_MAX_WIDTH);
        let menu = self.tag_menu.then(|| self.tag_menu());
        Anchored::new(trigger, menu, Message::DismissTagMenu).into()
    }

    /// The tag filter's menu (`DESIGN.md`, Menus): "All tags", "Untagged"
    /// when some technique has no tag, then every tag with its count; the
    /// active filter checked. A long one scrolls as the app's other menus
    /// do: under the app's scrollbar, cut half a row into a row, and opened
    /// scrolled to the checked row (`anchored`). It showed no sign that it
    /// scrolled, and opened at its top, the checked tag out of sight.
    fn tag_menu(&self) -> Element<'_, Message> {
        let vm = &self.vm;
        let mut items = Column::new().width(Length::Fill).push(menu_item(
            "All tags".into(),
            vm.all().len(),
            vm.active_tag().is_none(),
            Message::PickTag(None),
        ));
        let untagged = vm.untagged_count();
        if untagged > 0 {
            items = items.push(menu_item(
                "Untagged".into(),
                untagged,
                vm.active_tag() == Some(UNTAGGED_FILTER),
                Message::PickTag(Some(UNTAGGED_FILTER.into())),
            ));
        }
        let facets = vm.tag_facets();
        let above = if untagged > 0 { 2 } else { 1 };
        // The checked row, which the menu opens scrolled to.
        let checked = match vm.active_tag() {
            Some(UNTAGGED_FILTER) if untagged > 0 => 1,
            Some(_) => facets
                .iter()
                .position(|facet| vm.is_tag_active(&facet.tag))
                .map_or(0, |i| above + i),
            None => 0,
        };
        let cap = tag_menu_cap(above, facets.len(), checked);
        if !facets.is_empty() {
            // A 1 px separator, 4 above and below.
            items = items.push(container(rule()).padding([4, 6]));
        }
        for facet in facets {
            let active = vm.is_tag_active(&facet.tag);
            items = items.push(menu_item(
                facet.tag.clone(),
                facet.count,
                active,
                Message::PickTag(Some(facet.tag)),
            ));
        }
        container(fading_scrollbar(scrollable(items.padding(MENU_PADDING))))
            .width(MENU_WIDTH)
            .max_height(cap)
            .style(theme::menu)
            .clip(true)
            .into()
    }

    /// The heading over the cards, as the library's "Practices": the 15 px
    /// "Techniques" and how many there are in `TEXT_FAINT` ("3 of 9" while
    /// a filter or a search narrows them), the tag filter at its right.
    fn heading(&self) -> Element<'_, Message> {
        let vm = &self.vm;
        let (shown, all) = (vm.filtered().len(), vm.all().len());
        let count = if shown == all {
            all.to_string()
        } else {
            format!("{shown} of {all}")
        };
        row![
            studio_text("Techniques")
                .size(type_scale::HEADING)
                .font(font::SEMIBOLD)
                .line_height(iced::Pixels(20.0))
                .color(Studio::TEXT_PRIMARY),
            Space::new().width(8),
            studio_text(count)
                .size(type_scale::BODY)
                .line_height(iced::Pixels(type_scale::LINE))
                .tabular()
                .color(Studio::TEXT_FAINT),
            Space::new().width(Length::Fill),
            self.tag_filter(),
        ]
        .height(HEADING_HEIGHT)
        .align_y(Vertical::Center)
        .into()
    }

    /// The cards, or what stands in for them. Each swaps in place for
    /// another as a click changes it (the cards where the empty result's
    /// Clear or Retry was, or where the tag menu's row was), and takes no
    /// second click of that click's double click: it opened a technique.
    fn body(&self) -> Element<'_, Message> {
        let vm = &self.vm;
        let filter = (vm.active_tag().map(str::to_owned), self.tag_menu);
        let (kind, body) = self.body_now();
        just_placed((kind, filter), body)
    }

    /// [`Self::body`], with what it shows.
    fn body_now(&self) -> (&'static str, Element<'_, Message>) {
        let vm = &self.vm;
        if vm.load().running() && vm.all().is_empty() {
            return (
                "loading",
                center(spinner(36.0, 4.0, Studio::TEXT_SECONDARY)).into(),
            );
        }
        // A failed list read must read as an error (with Retry), never
        // collapse into the empty state — otherwise a load failure looks
        // like "Build your technique library" over a library that still
        // exists. Mirrors the home screen's practice list. Only when nothing
        // is cached: with techniques already on screen, a failed refresh
        // shouldn't blank them out.
        if vm.load().error() && vm.all().is_empty() {
            return ("error", error_state());
        }
        if vm.all().is_empty() {
            return ("empty", empty_state());
        }
        if vm.filtered().is_empty() {
            let searching = !dart_string::trim(vm.query()).is_empty();
            let filtering = vm.active_tag().is_some();
            // The heading stays, so the filter can still be changed, and a
            // Clear under the line gives every technique back: the way out
            // was the search field's x or the tag menu.
            return (
                "no match",
                column![
                    container(self.heading()).padding(Padding {
                        bottom: 0.0,
                        ..LIBRARY_PADDING
                    }),
                    center(
                        column![
                            studio_text(no_match(searching, filtering))
                                .size(type_scale::BODY)
                                .line_height(iced::Pixels(18.0))
                                .color(Studio::TEXT_FAINT),
                            Space::new().height(14),
                            studio_button(
                                clear_label(searching, filtering),
                                Message::ClearFilters,
                            ),
                        ]
                        .align_x(Horizontal::Center),
                    ),
                ]
                .into(),
            );
        }
        ("cards", grid(self))
    }
}
impl Screen for TechniqueLibraryScreen {
    type Message = Message;

    /// Freshness reloads when sync applies remote rows (with no sync
    /// configured the stream simply never fires), and the showing snack
    /// bar's timer.
    fn subscription(&self, _on_top: bool) -> iced::Subscription<Message> {
        let applied = self
            .remote_applied
            .subscription()
            .map(Message::RemoteApplied);
        let snacks = self.snacks.subscription().map(snack_message);
        iced::Subscription::batch([applied, snacks])
    }

    fn update(&mut self, message: Message, services: &Services) -> Update<Message> {
        if matches!(message, Message::RevealLibrary) {
            return open_in_finder(services.library.folder().to_path_buf()).into();
        }
        self.handle(message).into_update()
    }

    fn view(&self) -> Element<'_, Message> {
        let page = column![
            self.header(),
            container(self.body())
                .width(Length::Fill)
                .height(Length::Fill)
        ];
        // The arrow keys go from card to card.
        let page = card_grid(page);
        // Escape is the back button's, once the search field and the tag
        // menu have had theirs: it did nothing.
        let page = on_escape_back(page, Message::Back);
        let mut layers = stack![container(page)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::page)];
        if let Some(snacks) = self.snacks.view() {
            layers = layers.push(snacks.map(snack_message));
        }
        layers.into()
    }

    /// The technique's page came back: reload for its edits and deletes
    /// (not awaited: card taps are open again while it loads).
    fn returned(&mut self, _services: &Services) -> Update<Message> {
        let reload = self.vm.refresh();
        self.opening = false;
        // Back where it was, and the card a key opened with the ring: the
        // technique page took the grid's widgets.
        let ring = self.opener.take().map_or_else(Task::none, Opener::back);
        let restore = iced::widget::operation::scroll_to(
            self.grid_id.clone(),
            iced::widget::scrollable::AbsoluteOffset {
                x: None,
                y: Some(self.grid_scroll),
            },
        );
        Step::effect(reload)
            .into_update()
            .and_task(restore.chain(ring))
    }

    fn dispose(&mut self, _services: &Services) {
        self.vm.dispose();
    }

    /// The snack bar showing, for the time it has left, then the ones
    /// waiting, for all of theirs; each queued behind the ones before it.
    fn take_snack_bars(&mut self) -> Vec<SnackBar> {
        self.snacks.take(snack::now())
    }
}

/// A full-width 1 px line in `Studio::BORDER`.
fn rule<'a>() -> Element<'a, Message> {
    container(Space::new())
        .width(Length::Fill)
        .height(1)
        .style(theme::fill(Studio::BORDER))
        .into()
}

/// What the page says when nothing passes the search and the tag filter:
/// worded for whichever of them narrows the list.
pub fn no_match(searching: bool, filtering: bool) -> &'static str {
    match (searching, filtering) {
        (true, false) => "No techniques match your search.",
        (true, true) => "No techniques match your search and filter.",
        (false, _) => "No techniques match this filter.",
    }
}

/// The empty result's Clear, named for what it clears.
pub fn clear_label(searching: bool, filtering: bool) -> &'static str {
    match (searching, filtering) {
        (true, false) => "Clear search",
        (true, true) => "Clear search and filter",
        (false, _) => "Clear filter",
    }
}

/// The search field (`DESIGN.md`, Text fields): 28 px, the field's own
/// well (its outline the accent at 60 % while focused), a 13 px search
/// glyph in `TEXT_FAINT` inside it at the left, 12 px text. While it holds
/// a search, a clear button sits inside its right end, and Escape in it
/// clears it too, as in a macOS search field.
fn search_field(query: &str) -> Element<'_, Message> {
    let input = text_input("Search techniques", query)
        .id(SEARCH)
        .on_input(Message::Query)
        .on_escape(Message::Query(String::new()))
        .size(theme::FIELD_TEXT_SIZE)
        .line_height(iced::Pixels(type_scale::LINE))
        .padding(Padding {
            left: 28.0,
            right: 28.0,
            ..theme::FIELD_PADDING
        })
        .caret_color(Studio::ACCENT)
        .style(theme::field);
    // The glyph over the field's left inset; it takes no input, so a press
    // on it lands on the field.
    let glyph = container(icons::icon(Icon::Search, 13.0, Studio::TEXT_FAINT))
        .padding(Padding {
            left: 9.0,
            ..Padding::ZERO
        })
        .center_y(theme::FIELD_HEIGHT);
    let mut field = stack![input, glyph];
    if !query.is_empty() {
        field = field.push(
            container(
                icon_button(Icon::X, Message::Query(String::new()))
                    .panel()
                    .icon_size(12.0)
                    .tooltip(CLEAR_SEARCH),
            )
            .width(Length::Fill)
            .align_x(Horizontal::Right)
            .padding(Padding {
                right: 2.0,
                ..Padding::ZERO
            })
            .center_y(theme::FIELD_HEIGHT),
        );
    }
    field.width(SEARCH_WIDTH).into()
}

/// One row of the tag menu (`DESIGN.md`, Menus): 24 px, radius 4, a
/// `HOVER` fill under the pointer; the label at 12 px with a check before
/// the active filter, its count in `TEXT_FAINT` pinned to the right so
/// every row's count lines up. A label cut with "…" (in the middle, as
/// every tag is) reads whole in a tooltip, as a chip's does: a long tag
/// could be read nowhere in the menu.
fn menu_item<'a>(
    label: String,
    count: usize,
    active: bool,
    on_tap: Message,
) -> Element<'a, Message> {
    let check: Element<'a, Message> = if active {
        icons::icon(Icon::Check, 12.0, Studio::TEXT_PRIMARY).into()
    } else {
        Space::new().width(12).into()
    };
    let row = button(
        row![
            check,
            Space::new().width(6),
            with_whole_tag(
                studio_text(label.clone())
                    .size(type_scale::BODY)
                    .line_height(iced::Pixels(type_scale::LINE))
                    .font(if active { font::MEDIUM } else { font::REGULAR })
                    .color(Studio::TEXT_PRIMARY)
                    .width(Length::Fill)
                    .ellipsis_middle(),
                &label,
            ),
            Space::new().width(10),
            studio_text(count.to_string())
                .size(type_scale::LABEL)
                .line_height(iced::Pixels(type_scale::LINE))
                .tabular()
                .color(Studio::TEXT_FAINT),
        ]
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .width(Length::Fill)
    .height(height::PANEL_BUTTON)
    .padding([0, 8])
    .style(|t, status| button::Style {
        border: iced::Border {
            radius: radius::SMALL.into(),
            ..iced::Border::default()
        },
        ..theme::menu_item(t, status)
    })
    .on_press(on_tap);
    // The menu opens scrolled to the checked row.
    if active {
        current_row(row)
    } else {
        row.into()
    }
}

/// The tag menu's list padding, all round.
const MENU_PADDING: f32 = 4.0;
/// The tallest the tag menu gets.
const MENU_MAX_HEIGHT: f32 = 440.0;
/// The separator under "All tags" (and "Untagged"): 4, 1 and 4 px.
const MENU_SEPARATOR: f32 = 9.0;

/// How tall the tag menu is allowed to be, with `above` rows over the
/// separator, `tags` rows under it, and the row at `checked` (counted from
/// the top) checked: at most [`MENU_MAX_HEIGHT`], and, when its rows go
/// past that, cut into a row at each end that hides more, as near that
/// row's middle as it can be, so a menu that scrolls reads as one where it
/// is cut (`track_context_menu`'s `scrolling_list_cap`). It opens scrolled
/// to the checked row, centred where the list allows (`anchored`), so the
/// ends it shows depend on that row: cut only at its bottom, a menu opened
/// scrolled to its end showed a whole row at its top, and nothing said
/// that "All tags" lay above it.
fn tag_menu_cap(above: usize, tags: usize, checked: usize) -> f32 {
    let row = height::PANEL_BUTTON;
    let separator = if tags > 0 { MENU_SEPARATOR } else { 0.0 };
    let whole = 2.0 * MENU_PADDING + (above + tags) as f32 * row + separator;
    if whole <= MENU_MAX_HEIGHT {
        return MENU_MAX_HEIGHT;
    }
    // The top of each row, the tags' after the separator.
    let tops: Vec<f32> = (0..above + tags)
        .map(|i| MENU_PADDING + i as f32 * row + if i >= above { separator } else { 0.0 })
        .collect();
    let checked = tops.get(checked).copied().unwrap_or(MENU_PADDING);
    // How far an edge at `y` is from the middle of the row it cuts; `None`
    // where it cuts no row (in the separator or the padding).
    let off_middle = |y: f32| {
        tops.iter()
            .find(|&&top| top <= y && y < top + row)
            .map(|&top| (y - top - row / 2.0).abs())
    };
    // Each height from the most down by half pixels, over two rows: how
    // far its ends that hide more cut from their rows' middles (the worse
    // of the two), where the menu opens scrolled.
    let cut = |height: f32| {
        let y = (checked + row / 2.0 - height / 2.0).clamp(0.0, whole - height);
        let mut worst = 0.0_f32;
        for (hides, edge) in [(y > 0.0, y), (y + height < whole, y + height)] {
            if hides {
                worst = worst.max(off_middle(edge)?);
            }
        }
        Some(worst)
    };
    (0..=(4.0 * row) as usize)
        .map(|i| MENU_MAX_HEIGHT - i as f32 / 2.0)
        .filter_map(|height| cut(height).map(|worst| (height, worst)))
        // The nearest the middle; of those, the tallest (the first).
        .fold(
            None,
            |best: Option<(f32, f32)>, (height, worst)| match best {
                Some((_, best_worst)) if best_worst <= worst => best,
                _ => Some((height, worst)),
            },
        )
        .map_or(MENU_MAX_HEIGHT, |(height, _)| height)
}

/// How the grid lays out at a content `width` (the page's, its padding
/// included): the column count and the card width
/// (`SliverGridDelegateWithMaxCrossAxisExtent`: as many columns as keep
/// each card at most 280 wide, as Home's).
pub fn grid_columns(width: f32) -> (usize, f32) {
    let extent = (width - LIBRARY_PADDING.left - LIBRARY_PADDING.right).max(0.0);
    let columns = ((extent / (CARD_MAX_WIDTH + CARD_SPACING)).ceil() as usize).max(1);
    let usable = (extent - CARD_SPACING * (columns - 1) as f32).max(0.0);
    (columns, usable / columns as f32)
}

/// The heading, then the cards in rows of [`grid_columns`], all in the
/// library's padding, scrolling vertically.
fn grid(screen: &TechniqueLibraryScreen) -> Element<'_, Message> {
    let vm = &*screen.vm;
    responsive(move |size| {
        let (columns, width) = grid_columns(size.width);
        let filtered = vm.filtered();
        let mut rows = Column::new().spacing(CARD_SPACING);
        for chunk in filtered.chunks(columns) {
            let mut cells = Row::new().spacing(CARD_SPACING);
            for technique in chunk {
                // Its own widgets (its open menu, say) for as long as it is
                // there: with another card in its place, after a sync, the
                // menu would have acted on that one.
                let card = keyed(technique.id.as_str(), card(technique, vm));
                cells = cells.push(container(card).width(width).height(CARD_HEIGHT));
            }
            rows = rows.push(cells);
        }
        let content = column![screen.heading(), Space::new().height(HEADING_GAP), rows];
        scrollable(
            container(content)
                .padding(LIBRARY_PADDING)
                .width(Length::Fill),
        )
        .id(screen.grid_id.clone())
        .on_scroll(|viewport| Message::GridScrolled(viewport.absolute_offset().y))
        .width(Length::Fill)
        .height(Length::Fill)
        .fading()
        .into()
    })
    .into()
}

/// A technique's card (`DESIGN.md`, Cards, as the library's): its name,
/// its summary and its tags, lifting under the pointer over 120 ms, its
/// trash at the top right while hovered, its menu on a right click. The
/// keyboard has the same (`focus_ring`): on the card the arrow keys chose,
/// Return or Space opens it, F2 its edit form, where it is renamed, and ⌫
/// asks to delete it.
fn card<'a>(t: &'a Technique, vm: &'a TechniqueLibraryViewModel) -> Element<'a, Message> {
    let delete = Message::Delete {
        id: t.id.clone(),
        name: t.name.clone(),
    };
    let tap = button(card_face(t, vm))
        .padding(0)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(bare_button)
        .on_press(Message::Open(t.id.clone()))
        .card(card_id(&t.id))
        .key([Named::F2], Message::Edit(t.id.clone()))
        .key(DELETE_KEYS, delete.clone())
        .ring_radius(radius::CARD);
    // The outline over the face: drawn above the content.
    let card = animated_container(tap, CARD_ANIMATION)
        .border_above()
        .style(card_look);
    // The trash at the top right, on the lifted card's fill so a long name
    // runs under it.
    let trash = container(
        container(
            icon_button(Icon::Trash2, delete.clone())
                .panel()
                .tooltip(DELETE_TIP),
        )
        .style(|_| boxed(Some(FILL_HOVERED), radius::CONTROL, None)),
    )
    .padding(6)
    .width(Length::Fill)
    .align_x(Horizontal::Right);
    with_card_menu(
        &t.id,
        hover(card, trash),
        vec![
            StudioMenuItem::new(OPEN, Message::Open(t.id.clone()))
                .icon(Icon::Waypoints)
                .key("\u{21A9}"),
            StudioMenuItem::new(EDIT, Message::Edit(t.id.clone()))
                .icon(Icon::Pencil)
                .key(RENAME_KEY),
            StudioMenuItem::new(DELETE, delete)
                .icon(Icon::Trash2)
                .key(DELETE_KEY)
                .danger(true),
        ],
        vec![Named::Enter, Named::F2],
    )
}

/// The card's content: the name (13 px semibold), the summary (12 px
/// `TEXT_SECONDARY`, two lines at most), then the tags and, at the right,
/// the examples it has (an audio or video glyph and their count).
fn card_face<'a>(t: &'a Technique, vm: &'a TechniqueLibraryViewModel) -> Element<'a, Message> {
    // Short of the trash the hovered card shows at its top right (6 in,
    // a panel button wide, 4 clear of the name), so a long name keeps its
    // "…": it ran on under the trash, cut through a letter.
    let name = row![
        name_tooltip(
            studio_text(t.name.as_str())
                .size(type_scale::TITLE)
                .font(font::SEMIBOLD)
                .line_height(iced::Pixels(18.0))
                .color(Studio::TEXT_PRIMARY)
                .width(Length::Fill)
                .ellipsis_middle(),
            t.name.as_str(),
        ),
        Space::new().width(TRASH_ROOM),
    ];
    let subtitle = dart_string::trim(&t.summary);
    let summary: Element<'a, Message> = if subtitle.is_empty() {
        Space::new().into()
    } else {
        // Two lines at most, the second ellipsized.
        studio_text(subtitle)
            .size(type_scale::BODY)
            .line_height(iced::Pixels(type_scale::LINE))
            .color(Studio::TEXT_SECONDARY)
            .prose()
            .ellipsis(2)
            .into()
    };
    let mut meta = Row::new()
        .push(
            responsive(move |room| tag_row(&t.tags, vm, room.width))
                .width(Length::Fill)
                .height(TAG_HEIGHT),
        )
        .height(TAG_HEIGHT)
        .align_y(Vertical::Center);
    if !t.media.is_empty() {
        let kind = if t.media.iter().any(|m| m.is_video()) {
            Icon::Video
        } else {
            Icon::Music2
        };
        meta = meta
            .push(Space::new().width(8))
            .push(icons::icon(kind, 12.0, Studio::TEXT_FAINT));
        if t.media.len() > 1 {
            meta = meta.push(Space::new().width(3)).push(
                studio_text(t.media.len().to_string())
                    .size(type_scale::LABEL)
                    .line_height(iced::Pixels(type_scale::LINE))
                    .tabular()
                    .color(Studio::TEXT_FAINT),
            );
        }
    }
    container(column![
        name,
        Space::new().height(4),
        // The summary absorbs the slack and is clipped, so the card's
        // content never overflows its fixed grid-cell height.
        container(summary)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true),
        Space::new().height(10),
        meta,
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(Padding {
        top: 10.0,
        right: 12.0,
        bottom: 12.0,
        left: 12.0,
    })
    .clip(true)
    .into()
}

/// How many of `tags` a card shows whole in a row `room` wide, at most
/// [`MAX_CHIPS`]: the first ones, as many as leave a "+N" for the rest its
/// place.
fn whole_tags(tags: &[&String], room: f32) -> usize {
    let mut chips = 0.0;
    let mut fit = 0;
    for (i, tag) in tags.iter().take(MAX_CHIPS).enumerate() {
        let text = line_width(tag, type_scale::LABEL, font::REGULAR);
        chips += text + 2.0 * TAG_PADDING;
        let count = count_width(tags.len() - (i + 1));
        // The row sums its widths in `f32`.
        if chips + i as f32 * TAG_SPACING + count <= room + 0.01 {
            fit = i + 1;
        }
    }
    fit
}

/// The room a card's "+N" for `hidden` tags takes, the space before it
/// included; none with nothing hidden.
fn count_width(hidden: usize) -> f32 {
    if hidden == 0 {
        return 0.0;
    }
    let text = line_width(&format!("+{hidden}"), type_scale::LABEL, font::REGULAR);
    TAG_SPACING + 2.0 * TAG_COUNT_PADDING + text.ceil()
}

/// The tags on a card, in a row `room` wide: the first ones that fit whole
/// ([`whole_tags`]), then a "+N" counting the rest. The first shows even
/// where it does not fit, cut to the row ([`tag_chip`]). Laid out one after
/// the other, long tags left the last chip a sliver and the "+N" no room.
/// Tapping one filters the library to it; tapping the one it is filtered by
/// shows every technique, which that chip's tooltip says. The tag it is
/// filtered by comes first: fourth or later, it was hidden in "+N", and the
/// card showed neither why it matched nor the chip that clears the filter.
fn tag_row<'a>(
    tags: &'a [String],
    vm: &TechniqueLibraryViewModel,
    room: f32,
) -> Element<'a, Message> {
    let mut row = Row::new().spacing(TAG_SPACING).align_y(Vertical::Center);
    let mut tags: Vec<&String> = tags.iter().collect();
    if let Some(at) = tags.iter().position(|tag| vm.is_tag_active(tag)) {
        let active = tags.remove(at);
        tags.insert(0, active);
    }
    let shown = whole_tags(&tags, room).max(1).min(tags.len());
    let hidden = tags.len() - shown;
    let widest = (room - count_width(hidden)).max(0.0);
    for tag in tags.into_iter().take(shown) {
        let active = vm.is_tag_active(tag);
        let chip = container(tag_chip(tag, active)).max_width(widest);
        row = row.push(if active {
            // While it cuts its tag, the tip reads the tag whole as well,
            // as every other chip's does: "Show all techniques" alone
            // left a long tag unread anywhere on its card.
            material_tooltip(chip, SHOW_ALL_TIP, 6.0)
                .max_width(WHOLE_TAG_TIP_WIDTH)
                .or_while_cut(format!("{tag}\n{SHOW_ALL_TIP}"))
                .into()
        } else {
            with_whole_tag(chip, tag)
        });
    }
    if hidden > 0 {
        row = row.push(
            container(
                studio_text(format!("+{hidden}"))
                    .size(type_scale::LABEL)
                    .line_height(iced::Pixels(type_scale::LINE))
                    .font(font::REGULAR)
                    .color(Studio::TEXT_FAINT),
            )
            .padding([0.0, TAG_COUNT_PADDING]),
        );
    }
    row.into()
}

/// A tag `chip` reading `label`, with the whole label in a tooltip while
/// the chip cuts it short with "…" (as laid out: `when_cut`): a long tag
/// could not be read whole anywhere.
///
/// A tag's text is cut in the middle wherever it shows (a card's chips,
/// the filter's button and menu, the technique page, the picker), as a
/// name is: its end still tells two tags that start alike apart. The chips
/// and the menu cut at the end and the button in the middle, so one tag
/// read two ways.
pub(crate) fn with_whole_tag<'a, M: 'a>(
    chip: impl Into<Element<'a, M>>,
    label: &str,
) -> Element<'a, M> {
    material_tooltip(chip, label.to_string(), 6.0)
        .max_width(WHOLE_TAG_TIP_WIDTH)
        .when_cut()
        .into()
}

/// How wide a tip reading a whole tag grows before it wraps.
pub(crate) const WHOLE_TAG_TIP_WIDTH: f32 = 320.0;

/// A tag (`DESIGN.md`: small, neutral): 18 px, radius 4, 11 px
/// `TEXT_SECONDARY` on `CONTROL` (`TEXT_PRIMARY` under the pointer); the
/// tag the library is filtered by on `SEGMENT_SELECTED` in `TEXT_PRIMARY`.
/// One line: a long tag is cut in the middle ([`with_whole_tag`]).
fn tag_chip(label: &str, active: bool) -> Element<'_, Message> {
    button(
        container(
            studio_text(label)
                .size(type_scale::LABEL)
                .line_height(iced::Pixels(type_scale::LINE))
                .font(font::REGULAR)
                .ellipsis_middle(),
        )
        .center_y(Length::Fill),
    )
    .height(TAG_HEIGHT)
    .padding([0.0, TAG_PADDING])
    .clip(true)
    .style(move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(iced::Background::Color(if active {
                Studio::SEGMENT_SELECTED
            } else if hovered {
                Studio::CONTROL_ACTIVE
            } else {
                Studio::CONTROL
            })),
            text_color: if active || hovered {
                Studio::TEXT_PRIMARY
            } else {
                Studio::TEXT_SECONDARY
            },
            border: iced::Border {
                radius: radius::SMALL.into(),
                ..iced::Border::default()
            },
            shadow: iced::Shadow::default(),
            snap: true,
        }
    })
    // The tag takes the tap: it does not also open the card.
    .on_press(Message::TapTag(label.to_string()))
    .into()
}

/// A centred icon, heading and line (the empty and error states, as the
/// library's), with an optional action under them.
fn state_message<'a>(
    icon: Icon,
    heading: &'a str,
    line: &'a str,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut content = column![
        icons::icon(icon, 32.0, Studio::TEXT_DISABLED),
        Space::new().height(14),
        studio_text(heading)
            .size(type_scale::HEADING)
            .line_height(iced::Pixels(20.0))
            .font(font::SEMIBOLD)
            .color(Studio::TEXT_PRIMARY),
        Space::new().height(6),
        studio_text(line)
            .size(type_scale::BODY)
            .line_height(iced::Pixels(18.0))
            .color(Studio::TEXT_SECONDARY)
            .width(380)
            .align_x(Horizontal::Center),
    ]
    .align_x(Horizontal::Center);
    if let Some(action) = action {
        content = content.push(Space::new().height(18)).push(action);
    }
    center(content).into()
}

/// Shown when the technique list fails to load — distinct from the empty
/// state so a read error is never mistaken for a lost library. Offers a
/// Retry that re-runs the load, and the library folder, as Home's does.
fn error_state<'a>() -> Element<'a, Message> {
    state_message(
        Icon::TriangleAlert,
        "Couldn\u{2019}t load your techniques",
        LIBRARY_UNREADABLE,
        Some(
            row![
                studio_button(REVEAL_LIBRARY, Message::RevealLibrary),
                studio_button("Retry", Message::Retry).icon(Icon::RefreshCw),
            ]
            .spacing(8)
            .into(),
        ),
    )
}

/// No techniques yet, with a New technique button under the line (the
/// toolbar's + is easy to miss on an empty page).
fn empty_state<'a>() -> Element<'a, Message> {
    state_message(
        Icon::Library,
        "Build your technique library",
        "Collect the techniques you train, in your own words. Add a technique, tag it \
         however your method does, and attach audio or video examples.",
        Some(
            studio_button(NEW_TECHNIQUE, Message::NewTechnique)
                .icon(Icon::Plus)
                .into(),
        ),
    )
}
