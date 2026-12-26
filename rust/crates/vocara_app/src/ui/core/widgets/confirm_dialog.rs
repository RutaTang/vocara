//! Port of `ui/core/widgets/confirm_dialog.dart`: the studio-themed modals
//! (dark card, coral accent) that replaced the forui adaptive dialog —
//! [`ConfirmDialog`] (`showConfirmDialog`: confirm/cancel, returns whether
//! the user confirmed) and [`StudioPrompt`] (`showStudioPrompt`: a single
//! line of text, returns the trimmed text, or nothing on cancel; its
//! confirm button waits for some text).
//!
//! A dialog is a modal over the whole window, the page toolbars included, as a
//! Flutter dialog route sat above every page: the screen asks the app to show
//! it (`ui::Update::dialog`), the app draws it over the page and routes the
//! [`DialogResult`] back to the screen as one of its messages. The pieces are
//! public too, for a screen that draws a modal of its own.
//!
//! Dismissal is Flutter `showDialog`'s: a tap on the barrier or Escape
//! cancels (the barrier is dismissible; its tap is `ModalBarrier`'s — any
//! button, landing on the release within `kTouchSlop` of the press, see
//! [`barrier`]); Enter in the prompt's field
//! submits, as its `onSubmitted` did, once it holds some text. Return
//! anywhere in a dialog presses the button drawn as its default, as a macOS
//! alert takes it, once the dialog could have been read ([`settling`]). A
//! destructive one (Delete, Discard, Clear, Remove) is not drawn so, and
//! there Return does nothing: a stray one never deletes. Tab goes round the
//! dialog's own fields and buttons (`focus_traversal`), and one that has the
//! ring takes Return and Space from the default: it presses that. While a
//! dialog is up it holds the keyboard: nothing beneath sees a key.
//!
//! A prompt opened with text in its field selects that text, as a macOS
//! rename sheet does: typing replaces it.
//!
//! The app's custom modals go through the same stack, so they too cover the
//! page toolbar as a Flutter dialog route did: the update download dialog
//! ([`Dialog::UpdateDownload`], Home's banner and Settings), the new
//! technique dialog ([`Dialog::NewTechnique`], the technique library) and
//! the example rename ([`Dialog::RenameExample`], a technique page). They
//! speak the same [`Message`]s; [`DialogState::step`] says what a message did
//! — the update dialog's "Open download page" keeps it open and asks the app
//! to open the browser ([`DialogStep::OpenUrl`]).
//!
//! A dialog comes in and goes as `DialogRoute` did, over 150 ms each way
//! ([`DialogMotion`]): its barrier's color on `Curves.ease` (the route's
//! `barrierCurve`), its card fading on `Curves.easeOut`, no scale. Its host
//! (the app's dialog stack, or the page that draws it) keeps the motion,
//! draws the dialog at its [`Fade`] and keeps drawing a closed one, taking
//! no input, until it has gone. The card fades as one layer
//! (`widgets::opacity_layer`, the route's `FadeTransition`): where its
//! parts overlap (a field on its well, a label on its button) the topmost
//! shows at the fade's opacity; the barrier's color fades on its own.

use std::path::PathBuf;
use std::time::Duration;

use crate::ui::core::text;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{center, column, container, opaque, row, stack, Space};
use iced::{
    keyboard, mouse, widget, window, Background, Color, Element, Event, Length, Padding, Pixels,
    Rectangle, Renderer, Size, Theme, Vector,
};
use iced_winit::occlusion;
use vocara_model::util::name::{is_blank, same_name};

use super::controls::{dialog_button, secondary_button, DialogButton};
use super::ends_in_view::ends_in_view;
use super::fading_scrollbar::{scrollable, Fading};
use super::focus_traversal::focus_scope;
use super::gesture::{any_tap_event, tap_time, AnyTap, DOUBLE_TAP_TIMEOUT};
use super::last_press::{self, pressed, Pointer, Settle, Shown};
use super::material_tooltip::name_tooltip;
use super::studio_text::{quoted, studio_text};
use super::toolbar::{is_band_press, let_band_press_through, window_backdrop};
use super::wrap::Wrap;
use crate::ui::core::icons::{self, Icon};
use crate::ui::core::motion::{Controller, Curve, Status};
use crate::ui::core::theme::{self, faded, font, type_scale, Studio};
use crate::ui::core::widgets::opacity_layer::opacity_layer;
use crate::ui::home::widgets::update_notice::{DialogOutcome, UpdateDownloadDialog};
use crate::ui::technique_library::widgets::media::technique_media_section::RenameExampleDialog;
use crate::ui::technique_library::widgets::technique_dialogs::NewTechniqueDialog;
use crate::util::finder::SHOW_IN_FINDER;

/// `showConfirmDialog(title: ..., body: ..., ...)`. Defaults as in Dart:
/// "Delete" / "Cancel", destructive (a red confirm button), no icon. The
/// title is held to two lines so a long song name can't blow up the
/// dialog, cut inside the name so the question stays whole ([`title`]); an
/// optional icon renders in an accent-tinted badge before it.
/// Drawn as `DESIGN.md`'s dialogs: a 13 px semibold title, a 12 px
/// `TEXT_SECONDARY` body, the buttons right-aligned (secondary, then the
/// primary or destructive one).
#[derive(Debug, Clone)]
pub struct ConfirmDialog {
    pub title: String,
    pub body: Option<String>,
    pub confirm_label: String,
    pub cancel_label: String,
    pub icon: Option<Icon>,
    /// Whether its confirm button is a red one, which Return leaves alone.
    pub destructive: bool,
    /// Whether what it confirms is done for good, or destroys something: the
    /// button then takes no press of the run of clicks that brought it up,
    /// red or not (`last_press`).
    pub for_good: bool,
    /// Only its buttons answer it ([`ConfirmDialog::answered_by_buttons`]).
    pub buttons_only: bool,
    /// The files it asks about, which a button of their own shows in Finder,
    /// leaving it open ([`ConfirmDialog::shows`]).
    pub files: Vec<PathBuf>,
    /// The folder that a button of its own opens in Finder, and what that
    /// reads, where it asks about no files ([`ConfirmDialog::opens`]).
    pub folder: Option<(&'static str, PathBuf)>,
}

/// The same question, asked the same way (an icon is its glyph: the icon
/// set's type has no `==`).
impl PartialEq for ConfirmDialog {
    fn eq(&self, other: &Self) -> bool {
        self.title == other.title
            && self.body == other.body
            && self.confirm_label == other.confirm_label
            && self.cancel_label == other.cancel_label
            && self.icon.map(Icon::unicode) == other.icon.map(Icon::unicode)
            && self.destructive == other.destructive
            && self.for_good == other.for_good
            && self.buttons_only == other.buttons_only
            && self.files == other.files
            && self.folder == other.folder
    }
}

impl ConfirmDialog {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: None,
            confirm_label: "Delete".to_string(),
            cancel_label: "Cancel".to_string(),
            icon: None,
            destructive: true,
            for_good: true,
            buttons_only: false,
            files: Vec::new(),
            folder: None,
        }
    }

    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    pub fn confirm_label(mut self, label: impl Into<String>) -> Self {
        self.confirm_label = label.into();
        self
    }

    pub fn cancel_label(mut self, label: impl Into<String>) -> Self {
        self.cancel_label = label.into();
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Its confirm button plain, if not `destructive`: what it does cannot be
    /// undone all the same, unless it is [`harmless`](Self::harmless). The
    /// question whether to merge two takes lost its guard against a run of
    /// clicks along with its red, and the third click on the menu's row
    /// merged them for good.
    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    /// Its confirm button plain, and what it does no loss: it can be undone,
    /// done again, or only shows something.
    pub fn harmless(mut self) -> Self {
        self.destructive = false;
        self.for_good = false;
        self
    }

    /// Only its buttons answer it: a tap on the barrier or Escape closes it
    /// with [`DialogResult::Closed`], no answer, where otherwise they answer
    /// "no" as its cancel button does. For a question a stray click must
    /// not answer (the first launch's update check).
    pub fn answered_by_buttons(mut self) -> Self {
        self.buttons_only = true;
        self
    }

    /// Offers to show `files`, if any, in Finder before it is answered.
    pub fn shows(mut self, files: Vec<PathBuf>) -> Self {
        self.files = files;
        self
    }

    /// Offers to open `folder` in Finder before it is answered, by a button
    /// reading `label`.
    pub fn opens(mut self, label: &'static str, folder: PathBuf) -> Self {
        self.folder = Some((label, folder));
        self
    }

    /// Its second action, beside its answers: what the button for it reads,
    /// and what that does.
    fn aside(&self) -> Option<(&'static str, DialogStep)> {
        match &self.folder {
            _ if !self.files.is_empty() => {
                Some((SHOW_IN_FINDER, DialogStep::Show(self.files.clone())))
            }
            Some((label, folder)) => Some((label, DialogStep::OpenFolder(folder.clone()))),
            None => None,
        }
    }
}

/// `showStudioPrompt(title: ..., ...)`. Defaults as in Dart: no label, no
/// hint, empty field, "Create" / "Cancel".
#[derive(Debug, Clone, PartialEq)]
pub struct StudioPrompt {
    pub title: String,
    pub label: String,
    pub hint: String,
    pub initial: Option<String>,
    pub confirm_label: String,
    pub cancel_label: String,
    /// Names the field may not take ([`StudioPrompt::taken`]), each with
    /// why.
    pub taken: Vec<(String, String)>,
}

impl StudioPrompt {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            label: String::new(),
            hint: String::new(),
            initial: None,
            confirm_label: "Create".to_string(),
            cancel_label: "Cancel".to_string(),
            taken: Vec::new(),
        }
    }

    /// Names the field may not take, each with why (another
    /// interpretation's, another bus's): while the field holds one
    /// ([`same_name`]), the confirm button waits for another, Return does
    /// nothing, and the field says why under it, as the new technique's
    /// name does. A name another already had was accepted, and the menu
    /// then listed two rows alike.
    pub fn taken(mut self, names: impl IntoIterator<Item = (String, String)>) -> Self {
        self.taken = names.into_iter().collect();
        self
    }

    /// Why the field may not hold `text`, if it may not.
    pub fn refusal(&self, text: &str) -> Option<&str> {
        self.taken
            .iter()
            .find(|(taken, _)| same_name(taken, text))
            .map(|(_, why)| why.as_str())
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn initial(mut self, initial: impl Into<String>) -> Self {
        self.initial = Some(initial.into());
        self
    }

    pub fn confirm_label(mut self, label: impl Into<String>) -> Self {
        self.confirm_label = label.into();
        self
    }

    pub fn cancel_label(mut self, label: impl Into<String>) -> Self {
        self.cancel_label = label.into();
        self
    }
}

/// Which studio dialog to show.
#[derive(Debug, Clone)]
pub enum Dialog {
    Confirm(ConfirmDialog),
    Prompt(StudioPrompt),
    /// `showUpdateDownloadDialog`: closes with [`DialogResult::Closed`].
    UpdateDownload(UpdateDownloadDialog),
    /// `showNewTechniqueDialog`: closes with [`DialogResult::Text`] (the
    /// trimmed name, or `None` cancelled).
    NewTechnique(NewTechniqueDialog),
    /// A technique example's rename (`_promptLabel`): closes with
    /// [`DialogResult::Text`] (the trimmed caption, empty to clear it, or
    /// `None` cancelled).
    RenameExample(RenameExampleDialog),
}

impl Dialog {
    /// Whether `other` asks what this one asks: the same request made
    /// again (the app opens it once, `app::apply`). A custom modal's
    /// request is its kind and what it shows in its field.
    pub fn asks_the_same_as(&self, other: &Dialog) -> bool {
        match (self, other) {
            (Dialog::Confirm(a), Dialog::Confirm(b)) => a == b,
            (Dialog::Prompt(a), Dialog::Prompt(b)) => a == b,
            (Dialog::UpdateDownload(a), Dialog::UpdateDownload(b)) => a == b,
            (Dialog::NewTechnique(a), Dialog::NewTechnique(b)) => a.name() == b.name(),
            (Dialog::RenameExample(a), Dialog::RenameExample(b)) => a.text() == b.text(),
            _ => false,
        }
    }
}

impl From<ConfirmDialog> for Dialog {
    fn from(d: ConfirmDialog) -> Self {
        Dialog::Confirm(d)
    }
}

impl From<StudioPrompt> for Dialog {
    fn from(d: StudioPrompt) -> Self {
        Dialog::Prompt(d)
    }
}

impl From<UpdateDownloadDialog> for Dialog {
    fn from(d: UpdateDownloadDialog) -> Self {
        Dialog::UpdateDownload(d)
    }
}

impl From<NewTechniqueDialog> for Dialog {
    fn from(d: NewTechniqueDialog) -> Self {
        Dialog::NewTechnique(d)
    }
}

impl From<RenameExampleDialog> for Dialog {
    fn from(d: RenameExampleDialog) -> Self {
        Dialog::RenameExample(d)
    }
}

/// How a dialog closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogResult {
    /// A [`ConfirmDialog`]: whether the user confirmed.
    Confirmed(bool),
    /// A [`StudioPrompt`]: the trimmed text, or `None` on cancel / empty.
    /// (A [`NewTechniqueDialog`] too: the trimmed name, or `None`
    /// cancelled.)
    Text(Option<String>),
    /// A dialog that answers nothing closed ([`UpdateDownloadDialog`]'s
    /// "Later", a barrier tap or Escape; a barrier tap or Escape on a
    /// [`ConfirmDialog::answered_by_buttons`]).
    Closed,
}

impl DialogResult {
    /// The confirm dialog's answer (`false` for a prompt).
    pub fn confirmed(&self) -> bool {
        matches!(self, DialogResult::Confirmed(true))
    }

    /// The prompt's text (`None` for a confirm dialog).
    pub fn text(self) -> Option<String> {
        match self {
            DialogResult::Text(t) => t,
            DialogResult::Confirmed(_) | DialogResult::Closed => None,
        }
    }
}

/// What the user did in a dialog.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// The cancel button, a barrier tap or Escape.
    Cancel,
    /// The cancel button of a [`ConfirmDialog::answered_by_buttons`]: its
    /// "no", where a barrier tap or Escape ([`Message::Cancel`]) closes it
    /// unanswered. The other dialogs never send it.
    Decline,
    /// The confirm button (or Enter in the prompt's field).
    Confirm,
    /// The prompt's text changed.
    Input(String),
    /// A dialog's second action beside its confirm button, which keeps it
    /// open: the update dialog's Cancel while its download runs, and its
    /// Open download page after an update failed. (Its Later, a barrier tap
    /// and Escape are [`Message::Cancel`], which close it and leave the
    /// download running.) And the Show in Finder of a
    /// [`ConfirmDialog::shows`]. The other dialogs have none.
    Secondary,
}

/// What a [`Message`] did to an open dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogStep {
    /// It stays open, as it is (or with its text edited).
    Stay,
    /// It stays open and asks for `url` to be opened in the browser (the
    /// update dialog's "Open download page": it stays open on purpose, so
    /// the URL it shows is the fallback if the launch fails).
    OpenUrl(String),
    /// It stays open and asks for these files to be shown in Finder.
    Show(Vec<PathBuf>),
    /// It stays open and asks for this folder to be opened in Finder.
    OpenFolder(PathBuf),
    /// It stays open, refusing what was typed in its field `id`, which takes
    /// the keyboard back (the press on the button took it).
    Refocus(widget::Id),
    /// It closed with this result.
    Closed(DialogResult),
}

/// An open dialog: what it shows, and the prompt's text as typed.
#[derive(Debug, Clone)]
pub struct DialogState {
    dialog: Dialog,
    text: String,
    input: widget::Id,
}

impl DialogState {
    pub fn new(dialog: impl Into<Dialog>) -> Self {
        let dialog = dialog.into();
        let text = match &dialog {
            Dialog::Prompt(p) => p.initial.clone().unwrap_or_default(),
            _ => String::new(),
        };
        Self {
            dialog,
            text,
            input: widget::Id::unique(),
        }
    }

    pub fn dialog(&self) -> &Dialog {
        &self.dialog
    }

    /// The task that puts the keyboard in the dialog's field when it opens
    /// (`autofocus: true`: the prompt's, the new technique's name), the
    /// prompt's text selected (see the module docs); nothing for a dialog
    /// without one.
    pub fn focus<T: Send + 'static>(&self) -> iced::Task<T> {
        match &self.dialog {
            Dialog::Prompt(_) => focus_selecting_all(self.input.clone()),
            Dialog::NewTechnique(d) => d.focus(),
            Dialog::RenameExample(d) => d.focus(),
            Dialog::Confirm(_) | Dialog::UpdateDownload(_) => iced::Task::none(),
        }
    }

    /// Handles `message`; `Some` when the dialog closes, with its result.
    pub fn update(&mut self, message: Message) -> Option<DialogResult> {
        match self.step(message) {
            DialogStep::Closed(result) => Some(result),
            DialogStep::Stay
            | DialogStep::OpenUrl(_)
            | DialogStep::Show(_)
            | DialogStep::OpenFolder(_)
            | DialogStep::Refocus(_) => None,
        }
    }

    /// Handles `message`: whether the dialog stays, asks for the browser, or
    /// closes (with its result).
    pub fn step(&mut self, message: Message) -> DialogStep {
        let closed =
            |result: Option<DialogResult>| result.map_or(DialogStep::Stay, DialogStep::Closed);
        match (message, &mut self.dialog) {
            (message, Dialog::UpdateDownload(d)) => match d.update(message) {
                Some(DialogOutcome::Close) => DialogStep::Closed(DialogResult::Closed),
                Some(DialogOutcome::OpenUrl(url)) => DialogStep::OpenUrl(url),
                None => DialogStep::Stay,
            },
            (Message::Secondary, Dialog::Confirm(d)) => {
                d.aside().map_or(DialogStep::Stay, |(_, step)| step)
            }
            // The others have no second action.
            (Message::Secondary, _) => DialogStep::Stay,
            (message, Dialog::NewTechnique(d)) => {
                let confirm = message == Message::Confirm;
                match d.update(message) {
                    Some(result) => DialogStep::Closed(result),
                    // Another technique's name: refused, the field marked.
                    None if confirm && d.error().is_some() => DialogStep::Refocus(d.input_id()),
                    None => DialogStep::Stay,
                }
            }
            (message, Dialog::RenameExample(d)) => closed(d.update(message)),
            (Message::Input(text), _) => {
                self.text = text;
                DialogStep::Stay
            }
            (Message::Cancel, Dialog::Confirm(d)) if d.buttons_only => {
                DialogStep::Closed(DialogResult::Closed)
            }
            (Message::Cancel | Message::Decline, Dialog::Confirm(_)) => {
                DialogStep::Closed(DialogResult::Confirmed(false))
            }
            (Message::Confirm, Dialog::Confirm(_)) => {
                DialogStep::Closed(DialogResult::Confirmed(true))
            }
            (Message::Cancel | Message::Decline, Dialog::Prompt(_)) => {
                DialogStep::Closed(DialogResult::Text(None))
            }
            // An empty field, or a name it may not take, confirms nothing:
            // the button is disabled and Return does nothing, the dialog
            // staying open.
            (Message::Confirm, Dialog::Prompt(p)) => match prompt_text(&self.text) {
                Some(t) if p.refusal(t).is_none() => {
                    DialogStep::Closed(DialogResult::Text(Some(t.to_string())))
                }
                _ => DialogStep::Stay,
            },
        }
    }

    /// The dialog over the whole window, all in: the barrier and the
    /// centred card.
    pub fn view(&self) -> Element<'_, Message> {
        self.view_at(Fade::SHOWN)
    }

    /// The dialog at `fade` (see the module docs).
    pub fn view_at(&self, fade: Fade) -> Element<'_, Message> {
        let (card, on_return) = match &self.dialog {
            // Return presses a confirm dialog's button unless it is
            // destructive.
            Dialog::Confirm(d) => (
                confirm_card(d),
                (!d.destructive).then_some(Message::Confirm),
            ),
            // As it does in the field.
            Dialog::Prompt(p) => (
                prompt_card(p, &self.text, self.input.clone()),
                Some(Message::Confirm),
            ),
            // The custom modals draw their own barrier and card.
            Dialog::UpdateDownload(d) => return d.view_at(fade),
            Dialog::NewTechnique(d) => return d.view_at(fade),
            Dialog::RenameExample(d) => return d.view_at(fade),
        };
        modal(card, fade, on_return)
    }
}

/// The prompt's trimmed text, when there is some to confirm: every prompt
/// asks for a name, and one with nothing to read in it is none.
fn prompt_text(text: &str) -> Option<&str> {
    (!is_blank(text)).then(|| text.trim())
}

/// The task that focuses the field `id` and selects all its text, so typing
/// replaces what it was opened with (a rename's current name).
pub fn focus_selecting_all<T: Send + 'static>(id: widget::Id) -> iced::Task<T> {
    iced::widget::operation::focus(id.clone()).chain(iced::widget::operation::select_all(id))
}

/// A dialog card's width.
pub const CARD_WIDTH: f32 = 400.0;

/// The card's padding inside its inset outline.
pub const CARD_PADDING: f32 = 20.0;

/// The card (`DESIGN.md`, Dialogs: `theme::dialog_card`, a `SURFACE` card,
/// radius 10, an inset `BORDER_STRONG` outline, a soft shadow): 400 wide,
/// 20 of padding, inside a 24 margin.
pub fn card<'a, M: 'a>(content: Element<'a, M>) -> Element<'a, M> {
    container(
        container(content)
            .width(CARD_WIDTH)
            .padding(CARD_PADDING)
            .style(theme::dialog_card),
    )
    .padding(24)
    .into()
}

/// The height of a line of what a dialog says.
const BODY_LINE: f32 = 18.0;

/// [`card`] of a dialog that has more to say than a window may be tall, `width`
/// wide: its `title` and its `buttons` are in view in any window, and what it
/// `says` between them scrolls where there is no room for all of it. A question
/// about many files was taller than the smallest window, and its buttons, last
/// on the card, had no room at all. The scrollbar, up for as long as there is
/// something to scroll, stands in the card's padding, beside the words.
pub fn tall_card<'a, M: 'a>(
    width: f32,
    title: impl Into<Element<'a, M>>,
    says: impl Into<Element<'a, M>>,
    buttons: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let inset = |top, bottom| Padding {
        top,
        bottom,
        left: CARD_PADDING,
        right: CARD_PADDING,
    };
    let says = container(says).width(Length::Fill).padding(inset(0.0, 0.0));
    container(
        container(ends_in_view(
            container(title).padding(inset(CARD_PADDING, 0.0)),
            scrollable(says).fading().always_shown().width(Length::Fill),
            container(buttons).padding(inset(20.0, CARD_PADDING)),
        ))
        .width(width)
        .style(theme::dialog_card),
    )
    .padding(24)
    .into()
}

/// A dialog's title: 13 px semibold `TEXT_PRIMARY`, two lines at most. The
/// name it quotes ("Delete “Verse two”?") is cut in its middle where it is
/// too long for them, and then reads whole in a tooltip, as every long name
/// does: cut at its end, the question lost its "?", the name its number, and
/// a marker's removal its time.
pub fn title<'a, M: 'a>(text: &'a str) -> Element<'a, M> {
    let title = studio_text(text)
        .size(type_scale::TITLE)
        .font(font::SEMIBOLD)
        .line_height(Pixels(18.0))
        .color(Studio::TEXT_PRIMARY)
        .width(Length::Fill)
        .ellipsis_quoted(2);
    match quoted(text) {
        Some(name) => name_tooltip(title, &text[name]),
        None => title.into(),
    }
}

/// A field's label: sentence case, 11 px `TEXT_SECONDARY`.
pub fn field_label<'a, M: 'a>(text: &'a str) -> Element<'a, M> {
    studio_text(text)
        .size(type_scale::LABEL)
        .line_height(Pixels(type_scale::LINE))
        .color(Studio::TEXT_SECONDARY)
        .into()
}

/// The buttons, right-aligned: the secondary (cancel) then the primary
/// (confirm), 8 apart.
pub fn buttons<'a, M: Clone + 'a>(
    cancel: &'a str,
    on_cancel: M,
    confirm: &'a str,
    on_confirm: Option<M>,
    kind: DialogButton,
) -> Element<'a, M> {
    row![
        Space::new().width(Length::Fill),
        secondary_button(cancel, Some(on_cancel)),
        dialog_button(confirm, on_confirm, kind),
    ]
    .spacing(8)
    .into()
}

/// What a line of a dialog's body begins with that is an item of a list.
pub const LIST_ITEM: &str = "\u{2022} ";

/// What a dialog says: `body`, each item of a list in it ([`LIST_ITEM`]) set in
/// as a whole, so that a song's second line isn't taken for another song.
fn body_text<'a, M: 'a>(body: &'a str) -> Element<'a, M> {
    let words = |s: &'a str| {
        text(s)
            .size(type_scale::BODY)
            .line_height(Pixels(BODY_LINE))
            .color(Studio::TEXT_SECONDARY)
    };
    if !body.lines().any(|line| line.starts_with(LIST_ITEM)) {
        return words(body).into();
    }
    let lines = body
        .split('\n')
        .map(|line| match line.strip_prefix(LIST_ITEM) {
            Some(item) => row![
                words(LIST_ITEM.trim_end()).width(12),
                words(item).width(Length::Fill)
            ]
            .into(),
            None if line.is_empty() => Space::new().height(BODY_LINE).into(),
            None => words(line).into(),
        });
    column(lines).into()
}

fn confirm_card(d: &ConfirmDialog) -> Element<'_, Message> {
    let mut heading = row![].align_y(Vertical::Top);
    if let Some(icon) = d.icon {
        heading = heading.push(
            container(icons::icon(icon, 14.0, Studio::ACCENT_BRIGHT))
                .center_x(28)
                .center_y(28)
                .style(move |_| {
                    theme::boxed(
                        Some(theme::alpha(Studio::ACCENT, 0.14)),
                        theme::radius::WELL,
                        None,
                    )
                }),
        );
        heading = heading.push(Space::new().width(12));
    }
    heading = heading.push(title(d.title.as_str()));
    let mut heading = column![heading];
    let says: Element<'_, Message> = match &d.body {
        Some(body) => {
            heading = heading.push(Space::new().height(8));
            body_text(body)
        }
        None => Space::new().into(),
    };
    let kind = match (d.destructive, d.for_good) {
        (true, _) => DialogButton::Destructive,
        (false, true) => DialogButton::ForGood,
        (false, false) => DialogButton::Primary,
    };
    let on_cancel = if d.buttons_only {
        Message::Decline
    } else {
        Message::Cancel
    };
    let answers = buttons(
        &d.cancel_label,
        on_cancel,
        &d.confirm_label,
        Some(Message::Confirm),
        kind,
    );
    let buttons: Element<'_, Message> = match d.aside() {
        Some((label, _)) => row![secondary_button(label, Some(Message::Secondary)), answers]
            .spacing(8)
            .into(),
        None => answers,
    };
    tall_card(CARD_WIDTH, heading, says, buttons)
}

fn prompt_card<'a>(p: &'a StudioPrompt, value: &str, input: widget::Id) -> Element<'a, Message> {
    let mut content = column![title(p.title.as_str()), Space::new().height(14)];
    if !p.label.is_empty() {
        content = content
            .push(field_label(p.label.as_str()))
            .push(Space::new().height(6));
    }
    let text = prompt_text(value);
    let refusal = text.and_then(|t| p.refusal(t));
    let marked = refusal.is_some();
    let field = super::text_field::text_input(&p.hint, value)
        .id(input)
        .on_input(Message::Input)
        .on_submit(Message::Confirm)
        .size(theme::FIELD_TEXT_SIZE)
        .line_height(Pixels(type_scale::LINE))
        .padding(theme::FIELD_PADDING)
        .caret_color(Studio::ACCENT)
        .style(move |theme: &Theme, status| {
            let style = theme::field(theme, status);
            // A name it may not take: outlined in `RECORD`, focused or
            // not, as a technique's field marks one.
            if marked {
                widget::text_input::Style {
                    border: iced::Border {
                        color: Studio::RECORD,
                        ..style.border
                    },
                    ..style
                }
            } else {
                style
            }
        });
    content = content.push(field);
    if p.taken.is_empty() {
        content = content.push(Space::new().height(20));
    } else {
        // One line, its room kept while there is nothing to say: the card
        // is centred, and the line coming and going as a name was typed
        // moved the field under the typing.
        let why: Element<'_, Message> = match refusal {
            Some(why) => name_tooltip(
                studio_text(why.to_string())
                    .size(type_scale::LABEL)
                    .line_height(Pixels(type_scale::LINE))
                    .color(Studio::RECORD_TEXT)
                    .ellipsis_middle(),
                why,
            ),
            None => Space::new().into(),
        };
        content = content
            .push(Space::new().height(6))
            .push(container(why).height(type_scale::LINE))
            .push(Space::new().height(12));
    }
    content = content.push(buttons(
        &p.cancel_label,
        Message::Cancel,
        &p.confirm_label,
        text.filter(|_| !marked).map(|_| Message::Confirm),
        DialogButton::Primary,
    ));
    card(content.into())
}

/// How long a dialog takes to come in and to go (`DialogRoute`'s
/// `transitionDuration`).
pub const TRANSITION: Duration = Duration::from_millis(150);

/// How far a dialog is in: its barrier's strength and its card's opacity,
/// each 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fade {
    pub barrier: f32,
    pub card: f32,
}

impl Fade {
    /// All in.
    pub const SHOWN: Fade = Fade {
        barrier: 1.0,
        card: 1.0,
    };

    /// `card` as the dialog route drew it: one layer at the card's opacity.
    pub fn card<'a, M: 'a>(self, card: impl Into<Element<'a, M>>) -> Element<'a, M> {
        opacity_layer(self.card, card).into()
    }
}

/// A dialog route's animation (`DialogRoute`): forward over [`TRANSITION`]
/// as it opens, back as it closes; the barrier on `Curves.ease`
/// (`barrierCurve`, a `CurveTween`), the card on `Curves.easeOut` both ways.
#[derive(Debug, Clone)]
pub struct DialogMotion(Controller);

impl DialogMotion {
    /// Coming in from `now`.
    pub fn opening(now: iced::time::Instant) -> Self {
        let mut route = Controller::new(TRANSITION, TRANSITION);
        route.forward(now);
        Self(route)
    }

    /// All in already.
    pub fn shown() -> Self {
        Self(Controller::completed(TRANSITION, TRANSITION))
    }

    /// Going from `now`, from wherever it got.
    pub fn close(&mut self, now: iced::time::Instant) {
        self.0.reverse(now);
    }

    /// How far in it is at `now`.
    pub fn fade(&self, now: iced::time::Instant) -> Fade {
        Fade {
            barrier: self.0.curved(Curve::Ease, None, now),
            card: self.0.curved(Curve::EaseOut, Some(Curve::EaseOut), now),
        }
    }

    /// Whether it comes in or goes at `now`.
    pub fn is_animating(&self, now: iced::time::Instant) -> bool {
        self.0.is_animating(now)
    }

    /// Whether it has gone at `now` (closed, and faded out).
    pub fn is_gone(&self, now: iced::time::Instant) -> bool {
        self.0.status(now) == Status::Dismissed
    }
}

/// A barrier of `color` over everything at `strength` (0 to 1); a tap on it
/// reports `on_tap`, when given (`ModalBarrier(dismissible: true)`). It
/// takes every press either way.
///
/// The tap is the modal barrier's (`gesture::AnyTap`): any button, and it
/// lands on the release, within `kTouchSlop` of the press. A press dragged
/// further, or joined by a second button on the barrier, dismisses
/// nothing; nor does a release whose press went down on the card (or
/// before the barrier was there). (A second button pressed over the card
/// is the card's, which the barrier never sees: in Flutter the pointer,
/// down on the barrier, stayed the barrier's.)
///
/// Its part of the title-bar band is the window's
/// (`toolbar::window_backdrop`): a primary press there moves or zooms the
/// window, as the title bar does under an AppKit sheet, and dismisses
/// nothing.
///
/// A modal puts it, with its card, under [`settling`], so the double click
/// that opened the dialog does not close it, and the card over it as
/// [`modal_card`] does.
pub fn barrier<'a, M: Clone + 'a>(
    color: Color,
    strength: f32,
    on_tap: Option<M>,
) -> Element<'a, M> {
    let fill = container(Space::new())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(faded(color, strength))),
            ..container::Style::default()
        });
    match on_tap {
        Some(on_tap) => window_backdrop(Wrap::<M, AnyTap>::new(
            fill,
            Box::new(move |tap, event, bounds, cursor, shell| {
                if !tap.is_pressed() && is_band_press(event, cursor) {
                    return;
                }
                let (tapped, taken) = any_tap_event(tap, event, |at| bounds.contains(at), cursor);
                if tapped {
                    shell.publish(on_tap.clone());
                }
                if taken {
                    shell.capture_event();
                }
            }),
        )),
        None => window_backdrop(fill),
    }
}

/// How long after the press that opened it a modal takes no press near it
/// ([`settling`]): the system's double-click interval, as the user set it
/// (`vocara_services::double_click`), held to [`SETTLE_RANGE`], else
/// [`SETTLE_DEFAULT`]. A user who means to answer a dialog, or to dismiss
/// it, has read it first; the second press of the double click that opened
/// it has not. (macOS has no tap on a sheet's backdrop to lose: a double
/// click there leaves the sheet up.)
pub fn settle() -> Duration {
    #[cfg(test)]
    if let Some(interval) = testing::system_interval() {
        return settle_for(Some(interval));
    }
    settle_for(vocara_services::double_click::interval())
}

/// [`settle`] where the system's double-click interval is `system`. The
/// app's own double tap's (`gesture::DOUBLE_TAP_TIMEOUT`, 300 ms) was the
/// settle once, and a double click 400 ms apart, well within a Mac's
/// default 0.5 s, closed the dialog its first click opened.
pub fn settle_for(system: Option<Duration>) -> Duration {
    let (shortest, longest) = SETTLE_RANGE;
    system.map_or(SETTLE_DEFAULT, |interval| interval.clamp(shortest, longest))
}

/// The settle where the system does not say: a Mac's default double-click
/// interval.
pub const SETTLE_DEFAULT: Duration = Duration::from_millis(500);

/// What the system's interval is held to: never shorter than Flutter's
/// double tap, nor longer than 1.5 s, past which a dialog deaf to the
/// pointer where it was clicked reads as hung (System Settings goes up to
/// 5 s). Its keys work all the same.
pub const SETTLE_RANGE: (Duration, Duration) = (DOUBLE_TAP_TIMEOUT, Duration::from_millis(1500));

/// How long a modal a click has just asked for must have shown before it
/// takes a press, or a Return ([`settling`]): in less nobody has taken it in,
/// a person needing 200 to 250 ms to do anything about something new. A click
/// 50 to 200 ms after its first frame, on its way to what the window showed
/// before, answered it, wherever it came down. From when the first frame to
/// show any of it is on screen, so with 60 frames a second a click 0.35 s
/// after the one that opened it answers it: 300 ms, from when its card was
/// half in, lost every answer sooner than half a second after that click.
pub const READ_TIME: Duration = Duration::from_millis(200);

/// How long one nobody has just asked for must have, from when its card is
/// clearly in ([`last_press::Read`]): one that came up on its own, long after
/// the last click (a save's or a job's end), or by a key. The user is about
/// something else, a click on its way perhaps, and has it to notice first. It
/// had [`READ_TIME`] too once: an update's download ended over a technique
/// being edited, "Discard unsaved changes?" came up in the middle of the
/// window, and a click meant for a field there a quarter of a second later
/// threw the text away.
pub const UNASKED_READ_TIME: Duration = Duration::from_millis(300);

/// Those two, as [`last_press::Settle`] takes them.
pub const READ: last_press::Read = last_press::Read {
    asked: READ_TIME,
    unasked: UNASKED_READ_TIME,
};

/// `modal` (a barrier over the whole window and the card over it), which
/// takes no press near the one that opened it while that one may still be
/// a double click's first: a dialog a click opens comes up within a double
/// click's interval, and the double click's second press came down on
/// whatever of it lay under the pointer. On the barrier it closed the
/// dialog it had just opened; on the card's Cancel it did the same, and on
/// its Delete it deleted, unasked (a Home card's trash lies under the
/// delete dialog's buttons at some window sizes).
///
/// So it settles around the window's last click (`last_press`, which the
/// app's root takes in), if that click is still held or ended within
/// [`settle`] before the frame that first draws it
/// ([`last_press::Settle`]). A click ends at its release, or at its press
/// while it is still held. The system times a double click from the first
/// press (macOS's `IOHIDSystem` restarts its click timer at a mouse-down
/// only), though classic Mac OS timed it from the first release: either way
/// the second press comes within [`settle`] of the click's end. The dialog
/// takes none that came before it was on screen, however long it took to
/// come up (below): one it takes came after that frame began, so one that
/// began [`settle`] or more after the click ended takes a click at once. It
/// settles until [`settle`] after that frame all the same, or after the
/// click's release where that comes later (a click held while the dialog
/// came up), from the release (it waited on a frame for that, which need
/// not come). It settled from the click's press once, and only if that
/// frame came within [`settle`] of it: the second press of a click held a
/// moment, or of one whose dialog was slow to come up, answered it. It
/// settled, too, while the window had taken nothing in since the click: a
/// dialog that came up on its own long after a window left idle (back from
/// another app, a panel's click) took no click for up to 1.5 s.
///
/// A press within [`DRIFT_SLOP`](super::gesture::DRIFT_SLOP) of the click
/// would be a double click's second, or within
/// [`DOUBLE_TAP_SLOP`](super::gesture::DOUBLE_TAP_SLOP) of a finger's,
/// whose second tap lands further off. A click on a panel over the window
/// (an open panel's "Open") came down nowhere the window knows: the whole
/// dialog settles.
/// A press anywhere else is meant, as is any on a dialog a key opened (or
/// that came up after one, however soon after a click) or one that came up
/// on its own (a sync conflict, a finished job) an interval or more after
/// the last click ended: those settled too, for up to 1.5 s, and a user who
/// had read one lost the click that answered it.
///
/// While it settles, a press near that one reaches nothing in it, and
/// nothing beneath either (one in the title-bar band is still the window's,
/// `toolbar::let_band_press_through`); its release reaches nothing in it,
/// nor does that of a press from before it came, which goes on to whatever
/// beneath that press is held by. Under the pointer there nothing in it
/// looks as if it takes a click (it is given no pointer: no hover, no hand
/// cursor).
///
/// A press it took nothing of may itself be a double click's first (on a
/// word beneath, as the dialog came up on its own), or a second with a
/// quick third behind it: it settles around that press in turn
/// ([`Settle::kept`]). It settled around the click that opened it alone
/// once, and the double click's second on the word answered it. So a run of
/// quick clicks never answers it where it came down, however long it goes on
/// (on a card's trash, it deleted the practice). A short pause does, and
/// clicks 400 ms apart or more ([`last_press::RUN_APART`]): it settled
/// around each for the system's double-click interval once, and clicked once
/// a second never answered. But a red button waits out slower runs too
/// ([`last_press`]). Anywhere else it takes a click as soon as it has been
/// read, run or no run.
///
/// Keys are no double click's, and reach it at once, but for Return, which
/// may confirm: it waits for as long as a press does, and one held since
/// before then is not the dialog's however long it repeats (a dialog that
/// came up on its own as Return went down in a field, or that another's
/// Return opened, was answered unread; a destructive button takes no Return
/// at all). Escape works at once: it only ever says no, and a dialog opened
/// by mistake is best closed as fast as it came. A held Escape closes one
/// dialog, not the next ([`modal`]).
///
/// Nor does it take a press, anywhere, that came before it was on screen,
/// nor that press's release (one in the title-bar band is still the
/// window's): nobody had seen it, and the press was meant for what the
/// window showed. The window hands in a frame before the presses it took
/// while busy: those that came before a frame began reach the dialog once
/// that frame is drawn, and those that came while it was drawn, after the
/// next. On a slow machine an update that opens a dialog, and each frame,
/// take a second or so: a double click's second on a clip menu's Delete clip
/// row, which lies under the dialog's red Delete, came in after the dialog's
/// first frame and deleted the clip unasked, and one on the barrier closed
/// the dialog as it came. So it takes no press until the third frame that
/// shows it clearly (by the second the first was on screen), and asks for
/// those frames at once; until then the pointer is the arrow over it (its
/// look shows at once, over what the window still shows), and nothing in it
/// is given the pointer (a button showed its hover under the arrow). Nor
/// until it has shown for [`READ_TIME`], from when the first frame that drew
/// anything of it was on screen, or, where no click has just asked for it,
/// for [`UNASKED_READ_TIME`], from when one that drew it clearly was: a
/// click that soon was on its way before anyone could have taken it in. The
/// root takes in each press all the same. A press in the title-bar band is
/// the window's then too, and its release may never come (the window's drag
/// takes it): a button or finger pressed again was let go, and the dialog
/// waits on no release of its earlier press (the next click's was taken for
/// it, and the button it pressed stayed down).
///
/// A window minimized or behind another may draw a dialog nobody sees, and
/// the click that brings the window back is taken in with its focus: a
/// dialog that had not been read when the window lost its focus, or came up
/// since, starts afresh as the window gets it back, and takes no press
/// until three more frames have shown it for as long again. A window that
/// nobody can see while it keeps its focus (on a Space swiped away from)
/// draws frames that show nothing to anyone (`iced_winit::occlusion`): they
/// do not count, and as it is uncovered an unread dialog starts afresh.
///
/// One that had been read is as an AppKit sheet is then: the click that
/// brings the window to the front only does that, the next counts wherever
/// it comes down, and Return at once. It started afresh too once: a click a
/// moment after the one that brought the window back did nothing, nor did a
/// Return after ⌘-Tab. On macOS that is so of the first press in a window
/// without the focus too, should it come in before the focus does.
///
/// A frame shows it clearly when it draws its card at least half in (`fade`,
/// as its host draws it, [`SHOWN_FROM`]). Its host's clock is the frames the
/// app has handled, and the app handles a frame's time after the next frame
/// is drawn: its first two frames drew it at nothing, its third barely, and
/// on a slow machine a click a second after the menu went, where nothing new
/// had been drawn yet, was taken by a dialog drawn at nothing (at Delete's
/// spot it deleted the clip).
///
/// Its clock is the window's frames (`RedrawRequested`), as the animated
/// widgets' is, and the press's is the pointer events' (`gesture::tap_time`),
/// so a test sets both. A press it gets after a frame came after the frame
/// before that began (it would have come in with that frame otherwise), so
/// a press is settled at that time: it settles until the frame after the
/// one at which it settles, and asks for both. Where the platform tells
/// when a press came down, it is settled by that time, on frames so slow
/// that clicks more than half a second apart were each taken for one of a
/// run. A test feeds it its first three frames (`testing::shown`) before it
/// can be clicked.
pub fn settling<'a, M: 'a>(modal: impl Into<Element<'a, M>>, fade: Fade) -> Element<'a, M> {
    Element::new(Settling {
        content: modal.into(),
        settle: settle(),
        shown: if fade.card >= SHOWN_FROM {
            Shown::Clearly
        } else if fade.card > 0.0 {
            Shown::Barely
        } else {
            Shown::Nothing
        },
    })
}

/// How far in a modal's card must be drawn for a frame to show it clearly
/// ([`settling`]): drawn fainter, as at its fade's start, nothing in it
/// could be made out.
pub const SHOWN_FROM: f32 = 0.5;

struct Settling<'a, M> {
    content: Element<'a, M>,
    /// How long it settles, from the click that opened it ([`settle`]).
    settle: Duration,
    /// How much of it a frame shows.
    shown: Shown,
}

/// A [`settling`] modal's state.
#[derive(Debug, Default)]
struct Guard {
    /// Its frames, and the click it settles around.
    settle: Settle,
    /// The buttons and fingers pressed away from that click while it
    /// settles, whose press it passed on: their release goes on too.
    passed_on: Vec<Pointer>,
    /// The buttons and fingers pressed before it was on screen, whose press
    /// it took no notice of: nor does it of their release, whenever it comes.
    unseen: Vec<Pointer>,
    /// Whether Return went down since it was on screen: its repeats are
    /// passed on with it.
    returned: bool,
    /// Whether it had been read as the window lost its focus.
    read: bool,
    /// When the window got its focus back, that read, while the click that
    /// brought it to the front may be yet to come.
    fronted: Option<Fronted>,
    /// Whether it has been pressed since the window lost its focus.
    away: bool,
}

/// Whether a press in a window without the focus is the click that brings it
/// to the front, come in before the focus. On macOS a click gives a window
/// the focus; elsewhere one may be clicked without (the focus following the
/// pointer), and that click is meant. A test's window is a Mac's.
const PRESS_FRONTS: bool = cfg!(any(target_os = "macos", test));

/// The window got its focus back ([`Guard::fronted`]).
#[derive(Debug, Clone, Copy)]
struct Fronted {
    /// When it was handled, on the pointer events' clock.
    at: std::time::Instant,
    /// Whether a frame has been drawn since.
    drawn: bool,
}

impl Fronted {
    /// Whether `press`, the first since, is the click that brought the
    /// window to the front: it went down before the window got its focus
    /// (where the platform says when), or came in with it.
    fn brought_by(self, press: Option<last_press::Click>) -> bool {
        !self.drawn || press.is_some_and(|press| press.at <= self.at)
    }
}

impl Guard {
    /// Whether a press it gets now may have come before it settled.
    fn settling(&self) -> bool {
        self.settle.seen() && self.settle.settling()
    }

    /// Whether the pointer, at `cursor`, is where a press may still be a
    /// double click's second, while it settles.
    fn holds(&self, cursor: mouse::Cursor) -> bool {
        self.settle.seen() && self.settle.holds(last_press::in_window(cursor.land()))
    }

    /// Whether nothing in it is given the pointer, at `cursor`: before it
    /// is on screen, anywhere.
    fn blind(&self, cursor: mouse::Cursor) -> bool {
        !self.settle.seen() || self.holds(cursor)
    }
}

impl<M> Widget<M, Theme, Renderer> for Settling<'_, M> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Guard>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Guard::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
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
        let cursor = if tree.state.downcast_ref::<Guard>().blind(cursor) {
            mouse::Cursor::Unavailable
        } else {
            cursor
        };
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
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let guard = tree.state.downcast_mut::<Guard>();
        let mut given = cursor;
        let last = last_press::last_click();
        if let (Event::Window(window::Event::RedrawRequested(_)), Some(fronted)) =
            (event, &mut guard.fronted)
        {
            fronted.drawn = true;
        }
        match event {
            // Nobody can see it: the window is drawn again as it is
            // uncovered.
            Event::Window(window::Event::RedrawRequested(_)) if occlusion::covered() => {
                if !guard.settle.seen() {
                    guard.settle.unseen();
                }
            }
            Event::Window(window::Event::RedrawRequested(at)) => {
                let next = guard.settle.frame(*at, self.settle, READ, last, self.shown);
                shell.request_redraw_at(next);
            }
            Event::Window(window::Event::Unfocused) => {
                guard.read = guard.settle.seen();
                guard.away = false;
            }
            Event::Window(window::Event::Focused) => {
                if std::mem::take(&mut guard.read) {
                    guard.fronted = Some(Fronted {
                        at: tap_time(),
                        drawn: false,
                    });
                } else {
                    // What it drew meanwhile may not have been seen,
                    // whether it lost the focus since it came up or came up
                    // without it.
                    guard.settle.unseen();
                }
                shell.request_redraw();
            }
            // The click it settles around let go since it came up.
            _ => {
                if let Some(settles) = guard.settle.took_in(last) {
                    shell.request_redraw_at(settles);
                }
            }
        }
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Enter),
            repeat,
            ..
        }) = event
        {
            if !repeat {
                guard.returned = guard.settle.seen();
            }
            if !guard.returned {
                // Taken, so the modal around it does not confirm either.
                shell.capture_event();
                return;
            }
        }
        let mut fronts = false;
        if let Some((pointer, true)) = pressed(event) {
            // Pressed again: its last press was let go where this never saw
            // (the window's drag took its release), and its next release is
            // this press's.
            guard.unseen.retain(|p| *p != pointer);
            guard.passed_on.retain(|p| *p != pointer);
            fronts = guard
                .fronted
                .take()
                .is_some_and(|fronted| fronted.brought_by(last));
            if PRESS_FRONTS && last_press::unfocused() {
                // The first only: were the focus never to come, it would
                // take none for good.
                fronts |= !std::mem::replace(&mut guard.away, true);
            }
        }
        match pressed(event) {
            // Not on screen when it came: the press was meant for what the
            // window showed, or to bring the window to the front. One in the
            // title-bar band is still the window's, whose drag may take its
            // release.
            Some((pointer, true)) if fronts || !guard.settle.seen() => {
                if is_band_press(event, cursor) {
                    let_band_press_through(event, cursor);
                } else {
                    guard.unseen.push(pointer);
                }
                if !fronts {
                    guard.settle.kept(last, self.settle);
                }
                shell.capture_event();
                return;
            }
            Some((pointer, false)) if guard.unseen.contains(&pointer) => {
                guard.unseen.retain(|p| *p != pointer);
                return;
            }
            Some(_) if !guard.settling() => {}
            // Perhaps a double click's second.
            Some((_, true)) if guard.holds(cursor) && !guard.settle.settled_at_press() => {
                let_band_press_through(event, cursor);
                guard.settle.kept(last, self.settle);
                shell.capture_event();
                return;
            }
            Some((pointer, true)) => guard.passed_on.push(pointer),
            // Only a press it passed on has its release passed on.
            Some((pointer, false)) => {
                let Some(i) = guard.passed_on.iter().position(|p| *p == pointer) else {
                    return;
                };
                guard.passed_on.swap_remove(i);
            }
            // A wheel is no part of a double click: what is under the
            // pointer scrolls.
            None if matches!(event, Event::Mouse(mouse::Event::WheelScrolled { .. })) => {}
            // Nothing is hovered where nothing takes a press: before it is
            // on screen, anywhere.
            None if guard.blind(cursor) => given = mouse::Cursor::Unavailable,
            None => {}
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            given,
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
        // The arrow over it all, as its barrier shows where nothing else
        // in it does: none would let what is beneath show its own. Before
        // it was on screen too: the pointer shows its look at once, over
        // what the window still shows, which takes no press either.
        if tree.state.downcast_ref::<Guard>().blind(cursor) {
            return mouse::Interaction::Idle;
        }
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
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

/// `card`, a dialog's card over its [`barrier`]: it takes every press over
/// it, as `opaque` does, and none in the title-bar band away from it. That
/// press is the window's, which the barrier lets through to move the
/// window as a title bar does under an AppKit sheet, and the dialog stays
/// up. The card had it first, and its field let go of the keyboard at a
/// press outside it: what was typed next went nowhere (a click in the band
/// over a prompt, or the second click of a double click on an opener in
/// the band, the library's New technique).
pub fn modal_card<'a, M: 'a>(card: impl Into<Element<'a, M>>) -> Element<'a, M> {
    Wrap::<M, ()>::new(
        opaque(card),
        Box::new(|_, event, bounds, cursor, shell| {
            if is_band_press(event, cursor) && !cursor.is_over(bounds) {
                let_band_press_through(event, cursor);
                shell.capture_event();
            }
        }),
    )
    .first()
    .into()
}

/// `content` centred over a dismissible barrier (`Color(0xB0000000)`)
/// covering everything, both at `fade` (the card as one layer): a tap on
/// the barrier cancels, the card takes its own taps (neither while it
/// settles, see [`settling`]), Escape cancels (a first press of it: held, it
/// closed the dialog, then whatever dialog that uncovered or opened) and no
/// key reaches what lies beneath.
///
/// Return, when no field in it took the key, sends `on_return`: what its
/// highlighted button sends, as a macOS alert's default button takes it, and
/// nothing while that button is disabled or where it is a red one. The update
/// dialog's "Update now" was drawn as the default and took no Return, nor did
/// a prompt's button once a click on the card had left the field. A first
/// press only, as Escape's: a dialog that stays (the release page opened)
/// would do it over and over.
pub fn modal<'a>(
    content: Element<'a, Message>,
    fade: Fade,
    on_return: Option<Message>,
) -> Element<'a, Message> {
    let barrier = barrier(theme::DIALOG_BARRIER, fade.barrier, Some(Message::Cancel));
    let layers = settling(
        stack![
            barrier,
            center(modal_card(fade.card(content))).align_x(Horizontal::Center)
        ],
        fade,
    );
    Wrap::<Message, ()>::new(
        // A dialog route's scope: Tab goes round its fields.
        focus_scope(layers),
        Box::new(move |_, event, _, _, shell| {
            if let Event::Keyboard(event) = event {
                if let keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(named),
                    repeat,
                    ..
                } = event
                {
                    match named {
                        keyboard::key::Named::Escape if !repeat => {
                            shell.publish(Message::Cancel);
                        }
                        keyboard::key::Named::Enter if !repeat && !shell.is_event_captured() => {
                            if let Some(on_return) = &on_return {
                                shell.publish(on_return.clone());
                            }
                        }
                        _ => {}
                    }
                }
                // The dialog holds the keyboard (a text field inside it has
                // already had its turn).
                shell.capture_event();
            }
        }),
    )
    .into()
}

/// Checks on a [`DialogMotion`] whose run began at some unknown time
/// between two instants (a test cannot stop the clock while a page opens
/// or closes its dialog).
#[cfg(test)]
pub(crate) mod testing {
    use iced::time::{Duration, Instant};

    use iced::{Element, Event};

    use super::{DialogMotion, Fade, Message, TRANSITION};
    use crate::ui::core::motion::Curve;

    /// Runs the widget operations of `task` (a dialog's focus on opening)
    /// on `view` as the runtime does, then feeds it `events`: what it
    /// published.
    pub fn opened(
        view: Element<'_, Message>,
        task: iced::Task<Message>,
        events: &[Event],
    ) -> Vec<Message> {
        opened_with(
            view,
            task,
            &[(iced::mouse::Cursor::Unavailable, events.to_vec())],
        )
    }

    /// [`opened`], fed each of `steps`' events with the pointer where that
    /// step has it.
    pub fn opened_with<M>(
        view: Element<'_, M>,
        task: iced::Task<M>,
        steps: &[(iced::mouse::Cursor, Vec<Event>)],
    ) -> Vec<M> {
        use iced::futures::StreamExt;
        use iced_test::runtime::user_interface::{Cache, UserInterface};
        use iced_test::runtime::Action;

        let operations: Vec<_> = match iced_test::runtime::task::into_stream(task) {
            Some(stream) => iced::futures::executor::block_on(
                stream
                    .filter_map(|action| async move {
                        match action {
                            Action::Widget(operation) => Some(operation),
                            _ => None,
                        }
                    })
                    .collect(),
            ),
            None => Vec::new(),
        };
        let mut renderer = headless();
        let mut ui = UserInterface::build(
            view,
            iced::Size::new(1024.0, 768.0),
            Cache::default(),
            &mut renderer,
        );
        for mut operation in operations {
            ui.operate(&renderer, operation.as_mut());
        }
        let mut messages = Vec::new();
        for (cursor, events) in steps {
            let _ = ui.update(
                events,
                *cursor,
                &mut renderer,
                &mut iced::advanced::clipboard::Null,
                &mut messages,
            );
        }
        messages
    }

    /// Fails where one of `labels` (a dialog's title, its buttons) is not in
    /// view, whole, in the smallest window `view` may be shown in.
    pub fn is_answered_in_the_smallest_window<M>(view: Element<'_, M>, labels: &[&str]) {
        let size = crate::app::MIN_WINDOW_SIZE;
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), size, view);
        for label in labels {
            let found = ui.find(*label).expect(label);
            let line = crate::ui::core::theme::type_scale::LINE;
            assert!(found.bounds().height >= line, "{label}: {found:?}");
            let seen = found.visible_bounds().unwrap_or_default();
            let cut = found.bounds().size() - seen.size();
            assert!(cut.width.max(cut.height) < 0.01, "{label}: {found:?}");
        }
    }

    fn headless() -> iced::Renderer {
        use iced::advanced::renderer::Headless;
        iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::ui::core::theme::font::REGULAR,
            crate::ui::core::theme::DEFAULT_TEXT_SIZE.into(),
            None,
        ))
        .expect("a headless renderer")
    }

    /// The click that opened a dialog: at `at`, pressed and let go at
    /// `when`, taken in as the app's root takes it in (`last_press`).
    pub fn opened_by_a_click(at: iced::Point, when: Instant) {
        pressed(at, when);
        released(when);
    }

    /// `event`, handled at `when` with the pointer at `at`, taken in as the
    /// app's root takes it in (`last_press`).
    pub fn seen(event: Event, at: iced::Point, when: Instant) {
        use crate::ui::core::widgets::pan_zoom::testing::handled_at;
        handled_at(when, || {
            crate::ui::core::widgets::last_press::saw(&event, iced::mouse::Cursor::Available(at));
        });
    }

    /// The left button pressed at `at`, handled at `when`.
    pub fn pressed(at: iced::Point, when: Instant) {
        use iced::mouse;
        seen(
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            at,
            when,
        );
    }

    /// The left button let go, handled at `when`.
    pub fn released(when: Instant) {
        use iced::mouse;
        let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        seen(release, iced::Point::ORIGIN, when);
    }

    /// When the frames that put a dialog on screen came, from `at`: its
    /// first, the next, by which that was on screen, the one at which it has
    /// shown for as long as any must (`UNASKED_READ_TIME`), and the next,
    /// before which it takes no press (`settling`; the window draws more
    /// between the two in the middle).
    pub fn first_frames(at: Instant) -> [Instant; 4] {
        let next = Duration::from_millis(16);
        let read = at + next + super::UNASKED_READ_TIME;
        [at, at + next, read, read + next]
    }

    /// Those frames ([`first_frames`]).
    pub fn shown(at: Instant) -> [Event; 4] {
        first_frames(at).map(|at| Event::Window(iced::window::Event::RedrawRequested(at)))
    }

    /// Puts what `ui` shows on screen, now ([`shown`]): a dialog in it
    /// takes a press from then.
    pub fn show<M>(ui: &mut iced_test::Simulator<'_, M>) {
        let _ = ui.simulate(shown(Instant::now()));
    }

    thread_local! {
        static SYSTEM_INTERVAL: std::cell::Cell<Option<Duration>> =
            const { std::cell::Cell::new(None) };
    }

    /// The system's double-click interval a test has set
    /// ([`with_system_interval`]).
    pub fn system_interval() -> Option<Duration> {
        SYSTEM_INTERVAL.with(std::cell::Cell::get)
    }

    /// Runs `f` with the system's double-click speed set to `interval` on
    /// this thread.
    pub fn with_system_interval<R>(interval: Duration, f: impl FnOnce() -> R) -> R {
        SYSTEM_INTERVAL.with(|cell| cell.set(Some(interval)));
        let ran = f();
        SYSTEM_INTERVAL.with(|cell| cell.set(None));
        ran
    }

    /// The window got its focus back at `when`, from a panel over it.
    pub fn refocused(when: Instant) {
        use iced::window;
        seen(
            Event::Window(window::Event::Unfocused),
            iced::Point::ORIGIN,
            when,
        );
        seen(
            Event::Window(window::Event::Focused),
            iced::Point::ORIGIN,
            when,
        );
    }

    /// What `view` asks of the window at each of the frames `at`, fed to it
    /// one by one (a modal: the next, until it is on screen; then, while it
    /// settles, the frame at which it does and the one after). It takes a
    /// press and settles only at a frame, so it must ask for them, or it
    /// waited on the next the window drew for something else.
    pub fn frames_ask<M>(view: Element<'_, M>, at: &[Instant]) -> Vec<iced::window::RedrawRequest> {
        let mut window = Steps::new(view, None);
        at.iter()
            .map(|&at| window.step(&[Event::Window(iced::window::Event::RedrawRequested(at))]))
            .collect()
    }

    /// A window that hands `view` its events a batch at a time, as the run
    /// loop does, the pointer where it is: what each batch has it ask for.
    pub struct Steps<'a, M> {
        ui: iced_test::runtime::user_interface::UserInterface<'a, M, iced::Theme, iced::Renderer>,
        renderer: iced::Renderer,
        cursor: iced::mouse::Cursor,
        /// What it published.
        pub messages: Vec<M>,
    }

    impl<'a, M> Steps<'a, M> {
        /// `view` in a 1024 by 768 window, the pointer at `at` (or outside).
        pub fn new(view: Element<'a, M>, at: Option<iced::Point>) -> Self {
            use iced_test::runtime::user_interface::{Cache, UserInterface};
            let mut renderer = headless();
            let ui = UserInterface::build(
                view,
                iced::Size::new(1024.0, 768.0),
                Cache::default(),
                &mut renderer,
            );
            Self {
                ui,
                renderer,
                cursor: at.map_or(
                    iced::mouse::Cursor::Unavailable,
                    iced::mouse::Cursor::Available,
                ),
                messages: Vec::new(),
            }
        }

        /// Hands it `events`: the frame it asks for next.
        pub fn step(&mut self, events: &[Event]) -> iced::window::RedrawRequest {
            use iced_test::runtime::user_interface::State;
            match self
                .ui
                .update(
                    events,
                    self.cursor,
                    &mut self.renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut self.messages,
                )
                .0
            {
                State::Updated { redraw_request, .. } => redraw_request,
                State::Outdated => panic!("{events:?} left it outdated"),
            }
        }
    }

    /// A window under the app's root that draws no frame but those asked for,
    /// when the run loop would (`iced_winit::asked`), and hands in what comes
    /// between them, each on its own time. A test that hands frames in itself
    /// does not see that the window would never have drawn one.
    pub struct Live<'a, M> {
        window: Steps<'a, M>,
        /// How far it has got.
        now: Instant,
        /// Whether that is the end of a frame, what came while it was drawn
        /// yet to be handed in.
        drew: bool,
        /// The next frame, if asked for at once.
        next: Option<Instant>,
        /// When one is, if asked for later.
        redraw_at: Option<Instant>,
        /// Whether nobody can see it.
        pub covered: bool,
        /// How long it takes to draw a frame.
        pub draw: Duration,
        /// Whether something else keeps it drawing, one frame after another.
        pub busy: bool,
        /// Whether the platform tells when a button went down (macOS), or an
        /// event is timed as it is handled.
        pub timed: bool,
    }

    impl<'a, M: 'a> Live<'a, M> {
        /// `view`, first drawn at `at`, the pointer at `pointer`.
        pub fn new(view: Element<'a, M>, pointer: iced::Point, at: Instant) -> Self {
            let root = crate::ui::core::widgets::held_modifiers::track(view);
            Self {
                window: Steps::new(root, Some(pointer)),
                now: at,
                drew: false,
                next: Some(at),
                redraw_at: None,
                covered: false,
                draw: Duration::ZERO,
                busy: false,
                timed: false,
            }
        }

        /// Puts the pointer at `at`.
        pub fn point_at(&mut self, at: iced::Point) {
            self.window.cursor = iced::mouse::Cursor::Available(at);
        }

        /// Draws the next frame asked for, if it is to begin by `until`.
        fn frame(&mut self, until: Instant) -> bool {
            let due = [self.next, self.redraw_at].into_iter().flatten().min();
            let Some(at) = due.map(|at| at.max(self.now)).filter(|at| *at <= until) else {
                return false;
            };
            self.now = at;
            self.next = None;
            self.redraw_at = iced_winit::left(self.redraw_at, at);
            let frame = Event::Window(iced::window::Event::RedrawRequested(at));
            let covered = self.covered;
            iced_winit::occlusion::with(covered, || self.hand_in(&[frame], at, false));
            self.now = at + self.draw;
            self.drew = true;
            if self.busy {
                self.next = Some(self.now);
            }
            true
        }

        /// Draws every frame asked for up to `until`.
        pub fn until(&mut self, until: Instant) {
            while self.frame(until) {}
            self.now = self.now.max(until);
        }

        /// Hands in `events`, a batch that came at `at`: what they had it
        /// publish. Those that came while it drew a frame, after that and
        /// the next, if one is asked for by then: winit draws a frame
        /// before the run loop has what came meanwhile.
        pub fn send(&mut self, events: &[Event], at: Instant) -> Vec<M> {
            self.until(at);
            if self.now > at && self.drew {
                let _ = self.frame(self.now);
            }
            self.drew = false;
            let when = if self.timed { at } else { self.now };
            self.hand_in(events, when, self.timed);
            std::mem::take(&mut self.window.messages)
        }

        /// Hands in `events` now, their pointer's events timed `when` by
        /// the platform.
        pub fn arrived(&mut self, events: &[Event], when: Instant) -> Vec<M> {
            self.hand_in(events, when, true);
            std::mem::take(&mut self.window.messages)
        }

        /// The left button pressed at `at` and let go 60 ms on.
        pub fn click(&mut self, at: Instant) -> Vec<M> {
            self.click_held(at, Duration::from_millis(60))
        }

        /// The left button pressed at `at` and let go `held` on.
        pub fn click_held(&mut self, at: Instant, held: Duration) -> Vec<M> {
            use iced::mouse::{Button, Event as Mouse};
            let mut did = self.send(&[Event::Mouse(Mouse::ButtonPressed(Button::Left))], at);
            let released = Event::Mouse(Mouse::ButtonReleased(Button::Left));
            did.extend(self.send(&[released], at + held));
            did
        }

        /// Whether it is to draw anything more of itself.
        pub fn is_idle(&self) -> bool {
            self.next.is_none() && self.redraw_at.is_none()
        }

        /// The run loop draws the window as it is uncovered.
        pub fn uncover(&mut self, at: Instant) {
            self.until(at);
            self.covered = false;
            self.next = Some(at);
        }

        /// Hands in `events`, timed `when`, by the platform if it `told`.
        fn hand_in(&mut self, events: &[Event], when: Instant, told: bool) {
            use crate::ui::core::widgets::pan_zoom::testing::handled_at;
            use iced::window::RedrawRequest;
            use iced_winit::gesture::{arriving, Arrival};
            let arrival = told.then_some(Arrival {
                cursor: self.window.cursor,
                time: Some(when),
            });
            let asked = handled_at(when, || arriving(arrival, || self.window.step(events)));
            if asked == RedrawRequest::NextFrame {
                let next = self.now + Duration::from_millis(16);
                self.next.get_or_insert(next);
            }
            self.redraw_at = iced_winit::asked(self.redraw_at, asked);
        }
    }

    const GONE: Fade = Fade {
        barrier: 0.0,
        card: 0.0,
    };

    /// Halfway on its curves: the barrier's `Curves.ease`, the card's
    /// `Curves.easeOut`.
    fn halfway() -> Fade {
        Fade {
            barrier: Curve::Ease.transform(0.5),
            card: Curve::EaseOut.transform(0.5),
        }
    }

    fn at_most(a: Fade, b: Fade) -> bool {
        a.barrier <= b.barrier && a.card <= b.card
    }

    /// It came in from nothing, starting between `before` and `after`:
    /// nothing at the start, halfway on its curves half its time in, all in
    /// at its end.
    pub fn assert_comes_in(motion: &DialogMotion, before: Instant, after: Instant) {
        let t = TRANSITION;
        assert_eq!(motion.fade(before), GONE, "start");
        let (early, late) = (motion.fade(before + t / 2), motion.fade(after + t / 2));
        assert!(
            at_most(early, halfway()) && at_most(halfway(), late),
            "middle: {early:?} {late:?}"
        );
        assert_eq!(motion.fade(after + t), Fade::SHOWN, "end");
        assert!(motion.is_animating(before) && !motion.is_animating(after + t));
    }

    /// It went from all in, starting between `before` and `after`: all
    /// there at the start, halfway on its curves half its time on, gone at
    /// its end.
    pub fn assert_goes(motion: &DialogMotion, before: Instant, after: Instant) {
        let t = TRANSITION;
        assert_eq!(motion.fade(before), Fade::SHOWN, "start");
        let (early, late) = (motion.fade(before + t / 2), motion.fade(after + t / 2));
        assert!(
            at_most(late, halfway()) && at_most(halfway(), early),
            "middle: {early:?} {late:?}"
        );
        assert_eq!(motion.fade(after + t), GONE, "end");
        assert!(motion.is_gone(after + t) && !motion.is_animating(after + t));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::core::widgets::gesture::testing::hand_in;
    use crate::ui::core::widgets::gesture::DRIFT_SLOP;
    use crate::ui::core::widgets::held_modifiers::track;
    use iced::keyboard::key::Named;
    use iced::Point;

    fn run(
        state: &mut DialogState,
        drive: impl FnOnce(&mut iced_test::Simulator<'_, Message>),
    ) -> Vec<Message> {
        let mut ui = iced_test::simulator(state.view());
        testing::show(&mut ui);
        drive(&mut ui);
        ui.into_messages().collect()
    }

    #[test]
    fn a_dialog_comes_in_and_goes_over_150_ms_its_barrier_on_ease_its_card_on_ease_out() {
        use crate::ui::core::widgets::animated::testing::MS;
        use iced::time::Instant;

        let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
        let t0 = Instant::now();
        let coming = DialogMotion::opening(t0);
        assert_eq!(
            coming.fade(t0),
            Fade {
                barrier: 0.0,
                card: 0.0
            },
            "start"
        );
        let middle = coming.fade(t0 + 75 * MS);
        assert!(
            close(middle.barrier, Curve::Ease.transform(0.5)),
            "{middle:?}"
        );
        assert!(
            close(middle.card, Curve::EaseOut.transform(0.5)),
            "{middle:?}"
        );
        assert_eq!(coming.fade(t0 + 150 * MS), Fade::SHOWN, "end");
        assert!(coming.is_animating(t0 + 149 * MS));
        assert!(!coming.is_animating(t0 + 150 * MS));

        // Going runs the same curves back.
        let mut going = DialogMotion::shown();
        assert!(!going.is_animating(t0));
        going.close(t0);
        assert_eq!(going.fade(t0), Fade::SHOWN, "start");
        let middle = going.fade(t0 + 75 * MS);
        assert!(
            close(middle.barrier, Curve::Ease.transform(0.5)),
            "{middle:?}"
        );
        assert!(
            close(middle.card, Curve::EaseOut.transform(0.5)),
            "{middle:?}"
        );
        assert_eq!(
            going.fade(t0 + 150 * MS),
            Fade {
                barrier: 0.0,
                card: 0.0
            },
            "end"
        );
        assert!(!going.is_animating(t0 + 150 * MS));

        // Closed while still coming in, it goes back from where it got.
        let mut quick = DialogMotion::opening(t0);
        quick.close(t0 + 75 * MS);
        let back = quick.fade(t0 + 75 * MS);
        assert!(close(back.card, Curve::EaseOut.transform(0.5)), "{back:?}");
        assert_eq!(
            quick.fade(t0 + 150 * MS),
            Fade {
                barrier: 0.0,
                card: 0.0
            }
        );
    }

    #[test]
    fn a_dialog_draws_its_barrier_at_its_fade_and_its_card_as_one_layer_at_it() {
        use crate::ui::core::motion::Lerp;
        use crate::ui::core::widgets::animated::testing::{near, over, Frames};
        use iced::time::Instant;
        use iced::{Point, Size, Theme};

        // Over white, so the barrier's darkening shows; a field on its well
        // inside the card, overlapping it.
        let view = |fade: Fade| -> Element<'static, Message> {
            let well = container(Space::new().width(Length::Fill).height(40))
                .padding(10)
                .style(theme::inset(8.0));
            stack![
                container(Space::new())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::fill(Color::WHITE)),
                modal(card(well.into()), fade, None),
            ]
            .into()
        };
        let mut window = Frames::new(Size::new(600.0, 400.0));
        let corner = Point::new(5.0, 5.0);
        // The card's middle: the well over the card's fill.
        let middle = Point::new(300.0, 200.0);
        window.frame(view(Fade::SHOWN), &[], Instant::now());
        let full = window.pixel(middle);
        let fill = match theme::dialog_card(&Theme::Dark).background {
            Some(Background::Color(fill)) => fill,
            other => panic!("{other:?}"),
        };
        assert!(!near(full, fill), "the well shows over the fill");
        for (barrier, card) in [(0.0, 0.0), (0.5, 0.75), (0.9, 0.4), (1.0, 1.0)] {
            let fade = Fade { barrier, card };
            window.frame(view(fade), &[], Instant::now());
            let shade = Color::WHITE.lerp(Color::BLACK, theme::DIALOG_BARRIER.a * barrier);
            assert!(near(window.pixel(corner), shade), "barrier at {barrier}");
            // The card as drawn all in, at the card's opacity, over the
            // barrier: not the well at it over the fill at it.
            let drawn = window.pixel(middle);
            let layer = over(Color { a: card, ..full }, shade);
            assert!(
                near(drawn, layer),
                "card at {card}: {drawn:?}, not {layer:?}"
            );
        }
    }

    #[test]
    fn confirm_returns_true_cancel_false() {
        let mut state =
            DialogState::new(ConfirmDialog::new("Delete “Song”?").body("This cannot be undone."));
        let messages = run(&mut state, |ui| {
            assert!(ui.find("This cannot be undone.").is_ok());
            ui.click("Delete").expect("confirm button");
        });
        assert_eq!(messages, vec![Message::Confirm]);
        assert_eq!(
            state.update(Message::Confirm),
            Some(DialogResult::Confirmed(true))
        );

        let mut state = DialogState::new(ConfirmDialog::new("Delete?"));
        let messages = run(&mut state, |ui| {
            ui.click("Cancel").expect("cancel button");
        });
        assert_eq!(messages, vec![Message::Cancel]);
        assert_eq!(
            state.update(Message::Cancel),
            Some(DialogResult::Confirmed(false))
        );
    }

    /// What a repair of a library a page of which was lost asks: some of its
    /// rows, a few audio files, and two songs of which there were two
    /// versions, by names as long as many are.
    fn repair_question() -> ConfirmDialog {
        use crate::ui::settings::repair_words::{removal_body, removal_title};
        use vocara_services::persistence::{Removed, Repairs};
        use vocara_store::db::hold::Mended;

        let songs = (1..=3).map(|n| {
            format!("a clip of “Take {n}, second verse” of “Somewhere Over the Rainbow (piano)”")
        });
        let mut repairs = Repairs {
            removed: [(Removed::Take, 3), (Removed::Clip, 5)].into(),
            with_audio: 5,
            bereft: 8,
            named: songs.collect(),
            ..Repairs::default()
        };
        repairs.loose.bytes = 41 << 20;
        let file = |n: usize| PathBuf::from(format!("/library/assets/{n}.wav"));
        repairs.loose.files = (0..8).map(file).collect();
        let mended = Mended {
            may_lack: true,
            copy: Some("vocara-2026-12-25T10-00-00.db".into()),
            older_versions: repairs.named.clone(),
            put_back: repairs.named.clone(),
        };
        let (title, agree) = removal_title(&repairs);
        ConfirmDialog::new(title)
            .body(removal_body(&repairs, Some(&mended)))
            .confirm_label(agree)
            .shows(repairs.loose.files)
            .icon(icons::Icon::Wrench)
    }

    /// The buttons of a question taller than the window had no room at all,
    /// and only Escape answered it.
    #[test]
    fn a_dialog_is_answered_in_the_smallest_window_however_much_it_says() {
        use testing::is_answered_in_the_smallest_window as answered;
        let long = "Verse two, soft, from the evening it rained ".repeat(40);
        let taken = [(long.clone(), format!("“{long}” is another’s"))];
        let mut prompt = DialogState::new(StudioPrompt::new("Rename take").taken(taken));
        prompt.update(Message::Input(long.clone()));
        let mut technique = DialogState::new(NewTechniqueDialog::new().taken([long.clone()]));
        technique.update(Message::Input(long.clone()));
        let repair = repair_question();
        let (title, agree) = (repair.title.clone(), repair.confirm_label.clone());
        for (state, labels) in [
            (
                DialogState::new(repair),
                vec![title.as_str(), SHOW_IN_FINDER, "Cancel", agree.as_str()],
            ),
            (
                DialogState::new(ConfirmDialog::new("Delete?").body(long.repeat(9))),
                vec!["Delete?", "Cancel", "Delete"],
            ),
            (prompt, vec!["Rename take", "Cancel", "Create"]),
            (technique, vec!["New technique", "Cancel", "Create"]),
            (
                DialogState::new(RenameExampleDialog::new(&long)),
                vec!["Rename example", "Cancel", "Save"],
            ),
        ] {
            answered(state.view(), &labels);
        }
        let named = DialogState::new(ConfirmDialog::new(format!("Delete “{long}”?")).body(&long));
        answered(named.view(), &["Cancel", "Delete"]);
    }

    /// What Repair found was one paragraph of up to eleven lines.
    #[test]
    fn the_items_of_a_list_are_set_in_and_scroll_between_the_title_and_the_buttons() {
        let songs: Vec<String> = (1..=60)
            .map(|n| {
                format!("“Song {n}”: the take “A name that takes up more than one line of it”")
            })
            .collect();
        let list = songs.iter().map(|song| format!("\n{LIST_ITEM}{song}"));
        let body = format!(
            "Removed 2 notes.\n\n60 audio files are missing.{}\n\nThe end.",
            list.collect::<String>()
        );
        let dialog = |body: &str| {
            let dialog = ConfirmDialog::new("Repair finished").body(body);
            DialogState::new(dialog.cancel_label("Close").harmless())
        };
        let state = dialog(&body);
        testing::is_answered_in_the_smallest_window(
            state.view(),
            &["Repair finished", "Close", "Delete"],
        );
        let size = Size::new(900.0, 6000.0);
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), size, state.view());
        testing::show(&mut ui);
        let mut at = |words: &str| ui.find(words).expect("in the dialog").bounds();
        let (removed, missing, end) = (
            at("Removed 2 notes."),
            at("60 audio files are missing."),
            at("The end."),
        );
        let items: Vec<Rectangle> = songs.iter().map(|song| at(song)).collect();
        // A line between two matters, and none before a list.
        assert_eq!(missing.y, removed.y + 2.0 * BODY_LINE);
        assert_eq!(items[0].y, missing.y + BODY_LINE);
        for item in &items {
            assert_eq!((item.x, item.height), (missing.x + 12.0, 2.0 * BODY_LINE));
        }
        for (one, next) in items.iter().zip(&items[1..]) {
            assert_eq!(next.y, one.y + one.height);
        }
        assert_eq!(end.y, items[59].y + 3.0 * BODY_LINE);
    }

    #[test]
    fn what_a_dialog_has_no_room_for_scrolls_between_its_title_and_its_buttons() {
        use iced_test::selector::{Candidate, Target};

        let size = crate::app::MIN_WINDOW_SIZE;
        let question = repair_question();
        let (title, agree) = (question.title.clone(), question.confirm_label.clone());
        let state = DialogState::new(question);
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), size, state.view());
        testing::show(&mut ui);
        let says = |ui: &mut iced_test::Simulator<'_, Message>| {
            let view = |candidate: Candidate<'_>| {
                matches!(candidate, Candidate::Scrollable { .. }).then(|| Target::from(candidate))
            };
            match ui.find(view).expect("a scroll view") {
                Target::Scrollable {
                    bounds,
                    content_bounds,
                    translation,
                    ..
                } => (bounds, content_bounds.height, translation.y),
                other => panic!("{other:?}"),
            }
        };
        let (view, tall, at) = says(&mut ui);
        assert!(at == 0.0 && tall > view.height, "{view:?} of {tall}");
        let named = ui.find(title.as_str()).expect("the title").bounds();
        let agreeing = ui.find(agree.as_str()).expect("the button").bounds();
        // Under the title and the icon beside it.
        assert_eq!(view.y, named.y + 28.0 + 8.0);
        assert!(view.y + view.height + 20.0 <= agreeing.y, "{view:?}");
        // As much of the window as there is, less the card's margin.
        let lowest = agreeing.y + agreeing.height;
        assert!(lowest > size.height - 24.0 - 20.0 - 16.0, "{lowest}");

        ui.point_at(view.center());
        let _ = ui.simulate([Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: -100.0 },
        })]);
        let (_, _, at) = says(&mut ui);
        assert_eq!(at, tall - view.height, "to its end");
        ui.click(agree.as_str()).expect("the button");
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), [Message::Confirm]);
    }

    /// One that fits is drawn as it was as a plain column on its card.
    #[test]
    fn a_dialog_that_fits_has_nothing_to_scroll() {
        use crate::ui::core::widgets::animated::testing::Frames;
        use iced::time::Instant;

        let question = ConfirmDialog::new("Delete “Verse two”?")
            .icon(icons::Icon::Wrench)
            .body("It is deleted for good.\n\nIts notes go with it. ".repeat(9));
        let plain = {
            let says = text(question.body.clone().unwrap_or_default())
                .size(type_scale::BODY)
                .line_height(Pixels(18.0))
                .color(Studio::TEXT_SECONDARY);
            let badge = container(icons::icon(
                icons::Icon::Wrench,
                14.0,
                Studio::ACCENT_BRIGHT,
            ))
            .center_x(28)
            .center_y(28)
            .style(|_| {
                let fill = theme::alpha(Studio::ACCENT, 0.14);
                theme::boxed(Some(fill), theme::radius::WELL, None)
            });
            let answers = super::buttons(
                "Cancel",
                Message::Cancel,
                "Delete",
                Some(Message::Confirm),
                DialogButton::Destructive,
            );
            let content = iced::widget::column![
                row![badge, Space::new().width(12), super::title(&question.title)]
                    .align_y(Vertical::Top),
                Space::new().height(8),
                says,
                Space::new().height(20),
                answers,
            ];
            modal(card(content.into()), Fade::SHOWN, None)
        };
        let drawn = |view: Element<'_, Message>| {
            let mut window = Frames::new(Size::new(960.0, 640.0));
            window.frame(view, &[], Instant::now());
            window.pixels().to_vec()
        };
        let as_it_was = drawn(plain);
        assert!(drawn(DialogState::new(question.clone()).view()) == as_it_was);
    }

    /// A height on the barrier below the window's title-bar band, whose
    /// primary presses are the window's (see [`barrier`]).
    const BELOW_BAND: f32 = crate::ui::core::widgets::toolbar::HEIGHT + 5.0;

    #[test]
    fn a_primary_press_in_the_title_bar_band_is_no_barrier_tap() {
        let mut state = DialogState::new(ConfirmDialog::new("Delete?"));
        let messages = run(&mut state, |ui| {
            ui.point_at(Point::new(5.0, 5.0));
            let _ = ui.simulate(iced_test::simulator::click());
        });
        assert!(messages.is_empty(), "{messages:?}");
        // Another button there still taps the barrier.
        let messages = run(&mut state, |ui| {
            ui.point_at(Point::new(5.0, 5.0));
            let _ = ui.simulate([
                press(iced::mouse::Button::Right),
                release(iced::mouse::Button::Right),
            ]);
        });
        assert_eq!(messages, vec![Message::Cancel]);
    }

    #[test]
    fn escape_and_a_barrier_tap_cancel_and_enter_does_nothing_in_a_destructive_confirm() {
        let mut state = DialogState::new(ConfirmDialog::new("Delete?"));
        let messages = run(&mut state, |ui| {
            let _ = ui.tap_key(keyboard::Key::Named(Named::Enter));
            let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
            ui.point_at(Point::new(5.0, BELOW_BAND));
            let _ = ui.simulate(iced_test::simulator::click());
        });
        assert_eq!(messages, vec![Message::Cancel, Message::Cancel]);
    }

    /// Return presses a confirm dialog's button, as a macOS alert's default
    /// button takes it, when that button is not destructive; a destructive
    /// one (above) takes no Return, so a stray one never deletes.
    #[test]
    fn return_confirms_a_dialog_whose_button_is_not_destructive() {
        let mut state = DialogState::new(
            ConfirmDialog::new("Repair library?")
                .confirm_label("Repair")
                .harmless(),
        );
        let messages = run(&mut state, |ui| {
            let _ = ui.tap_key(keyboard::Key::Named(Named::Enter));
        });
        assert_eq!(messages, vec![Message::Confirm]);
        assert_eq!(
            state.update(Message::Confirm),
            Some(DialogResult::Confirmed(true))
        );
    }

    /// A dialog with a field takes Return as its button does wherever the
    /// keyboard is: a click on the card leaves the field, and Return did
    /// nothing then, the button still drawn as the default. Held, it is one.
    #[test]
    fn return_presses_a_dialogs_button_with_its_field_left() {
        let dialogs = [
            DialogState::new(StudioPrompt::new("Rename track").initial("Vocals")),
            DialogState::new(NewTechniqueDialog::new()),
            DialogState::new(RenameExampleDialog::new("Take 1")),
        ];
        for mut state in dialogs {
            let (title, id) = match state.dialog() {
                Dialog::NewTechnique(d) => ("New technique", d.input_id()),
                Dialog::RenameExample(d) => ("Rename example", d.input_id()),
                _ => ("Rename track", state.input.clone()),
            };
            for left in [false, true] {
                let messages = run(&mut state, |ui| {
                    ui.click(id.clone()).expect("the field");
                    if left {
                        ui.click(title).expect("the title");
                    }
                    let _ = ui.simulate([key(Named::Enter, false)]);
                    if left {
                        let _ = ui.simulate([key(Named::Enter, true)]);
                    }
                });
                assert_eq!(messages, [Message::Confirm], "{title}, left: {left}");
            }
        }
    }

    #[test]
    fn a_question_about_files_shows_them_and_stays() {
        let ask = || ConfirmDialog::new("Move 1 audio file to the trash?");
        let files = vec![PathBuf::from("/library/assets/a.wav")];
        let mut state = DialogState::new(ask().shows(files.clone()));
        let pressed = run(&mut state, |ui| {
            ui.click(SHOW_IN_FINDER).expect("its button");
        });
        assert_eq!(pressed, [Message::Secondary]);
        assert_eq!(state.step(Message::Secondary), DialogStep::Show(files));
        assert_eq!(state.update(Message::Secondary), None);
        let answer = state.update(Message::Cancel);
        assert_eq!(answer, Some(DialogResult::Confirmed(false)));
        // One about none has no such button.
        let state = DialogState::new(ask().shows(Vec::new()));
        let mut ui = iced_test::simulator(state.view());
        assert!(ui.find(SHOW_IN_FINDER).is_err());
    }

    #[test]
    fn a_notice_that_offers_a_folder_opens_it_and_stays() {
        let folder = PathBuf::from("/library");
        let notice = ConfirmDialog::new("Your library is damaged").opens("Reveal", folder.clone());
        let mut state = DialogState::new(notice);
        let pressed = run(&mut state, |ui| {
            ui.click("Reveal").expect("its button");
        });
        assert_eq!(pressed, [Message::Secondary]);
        let step = state.step(Message::Secondary);
        assert_eq!(step, DialogStep::OpenFolder(folder));
        assert_eq!(state.update(Message::Secondary), None);
    }

    /// A question only its buttons answer: its cancel button is a "no", a
    /// barrier tap or Escape closes it with no answer.
    #[test]
    fn a_dialog_answered_by_its_buttons_alone_takes_no_dismissal_as_a_no() {
        let question = || {
            ConfirmDialog::new("Check for updates automatically?")
                .confirm_label("Check automatically")
                .cancel_label("Don\u{2019}t check")
                .harmless()
                .answered_by_buttons()
        };
        let mut state = DialogState::new(question());
        let messages = run(&mut state, |ui| {
            ui.click("Don\u{2019}t check").expect("the cancel button");
            let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
            ui.point_at(Point::new(5.0, BELOW_BAND));
            let _ = ui.simulate(iced_test::simulator::click());
        });
        assert_eq!(
            messages,
            vec![Message::Decline, Message::Cancel, Message::Cancel]
        );
        assert_eq!(
            DialogState::new(question()).update(Message::Decline),
            Some(DialogResult::Confirmed(false))
        );
        assert_eq!(
            DialogState::new(question()).update(Message::Cancel),
            Some(DialogResult::Closed)
        );
        // Any other confirm dialog takes them all as its cancel button.
        assert_eq!(
            DialogState::new(ConfirmDialog::new("Delete?")).update(Message::Cancel),
            Some(DialogResult::Confirmed(false))
        );
    }

    fn mouse(event: iced::mouse::Event) -> Event {
        Event::Mouse(event)
    }

    fn press(button: iced::mouse::Button) -> Event {
        mouse(iced::mouse::Event::ButtonPressed(button))
    }

    fn release(button: iced::mouse::Button) -> Event {
        mouse(iced::mouse::Event::ButtonReleased(button))
    }

    #[test]
    fn the_barrier_cancels_on_a_taps_release_of_any_button() {
        use iced::mouse::Button;
        let corner = Point::new(5.0, BELOW_BAND);
        // `ModalBarrier`'s tap: the press alone dismisses nothing; its release
        // does.
        let mut state = DialogState::new(ConfirmDialog::new("Delete?"));
        let mut ui = iced_test::simulator(state.view());
        testing::show(&mut ui);
        ui.point_at(corner);
        let _ = ui.simulate([press(Button::Left)]);
        assert_eq!(ui.into_messages().count(), 0, "not on the press");
        for button in [Button::Left, Button::Right, Button::Middle] {
            let messages = run(&mut state, |ui| {
                ui.point_at(corner);
                let _ = ui.simulate([press(button), release(button)]);
            });
            assert_eq!(messages, vec![Message::Cancel], "{button:?}");
        }
    }

    #[test]
    fn a_barrier_press_dragged_past_the_slop_or_joined_by_a_button_is_no_tap() {
        use iced::mouse::Button;
        let moved = |x: f32| {
            mouse(iced::mouse::Event::CursorMoved {
                position: Point::new(x, BELOW_BAND),
            })
        };
        let mut state = DialogState::new(ConfirmDialog::new("Delete?"));
        // Within `kTouchSlop` (18 px) of the press: still a tap.
        let messages = run(&mut state, |ui| {
            ui.point_at(Point::new(5.0, BELOW_BAND));
            let _ = hand_in(
                ui,
                [press(Button::Left), moved(23.0), release(Button::Left)],
            );
        });
        assert_eq!(messages, vec![Message::Cancel]);
        // Past it, even if it comes back: no tap.
        let messages = run(&mut state, |ui| {
            ui.point_at(Point::new(5.0, BELOW_BAND));
            let _ = hand_in(
                ui,
                [
                    press(Button::Left),
                    moved(24.0),
                    moved(5.0),
                    release(Button::Left),
                ],
            );
        });
        assert!(messages.is_empty(), "{messages:?}");
        // A second button while the first is down rejects it.
        let messages = run(&mut state, |ui| {
            ui.point_at(Point::new(5.0, BELOW_BAND));
            let _ = ui.simulate([
                press(Button::Left),
                press(Button::Right),
                release(Button::Right),
                release(Button::Left),
            ]);
        });
        assert!(messages.is_empty(), "{messages:?}");
    }

    /// A frame at `at` (`RedrawRequested`).
    fn frame(at: iced::time::Instant) -> Event {
        Event::Window(window::Event::RedrawRequested(at))
    }

    /// The settle was the app's own double tap's 300 ms, and a double click
    /// 400 ms apart, within a Mac's default 0.5 s, closed the dialog its
    /// first click opened. It follows the system's interval now, held to
    /// its range, and a Mac's default where the system does not say.
    #[test]
    fn the_settle_is_the_systems_double_click_interval_within_its_range() {
        let ms = Duration::from_millis;
        assert_eq!(settle_for(None), ms(500));
        assert_eq!(settle_for(Some(ms(800))), ms(800));
        assert_eq!(settle_for(Some(ms(150))), ms(300), "the app's own");
        assert_eq!(settle_for(Some(Duration::from_secs(5))), ms(1500));
        // Off macOS the system does not say.
        if cfg!(not(target_os = "macos")) {
            assert_eq!(settle(), SETTLE_DEFAULT);
        }
    }

    /// Where the confirm dialog's Cancel and Delete are.
    fn buttons(state: &DialogState) -> (Point, Point) {
        // Or another test loads them between two dialogs, and the same one
        // is measured in two fonts.
        crate::ui::core::widgets::studio_text::testing::load_fonts();
        let mut ui = iced_test::simulator(state.view());
        let mut at = |label: &str| ui.find(label).expect(label).bounds().center();
        (at("Cancel"), at("Delete"))
    }

    /// The double click that opened a dialog (a card's trash): its second
    /// press came down on whatever of the dialog had come up under it. On
    /// the barrier, or on Cancel, it closed the dialog it had just opened;
    /// on Delete it deleted, unasked.
    #[test]
    fn a_dialog_takes_no_click_for_a_double_clicks_interval_after_it_first_shows() {
        use iced::mouse::Button;
        use iced::time::Instant;
        use iced::window::RedrawRequest;
        let click = [press(Button::Left), release(Button::Left)];
        let t0 = Instant::now();
        let settle = settle();
        let state = harmless();
        let (cancel, delete) = buttons(&state);
        let spots = [
            ("the barrier", Point::new(5.0, BELOW_BAND), Message::Cancel),
            ("Cancel", cancel, Message::Cancel),
            ("Delete", delete, Message::Confirm),
        ];
        // It asks for the frames that put it on screen, then for the frame
        // at which it has shown long enough to be read, the one at which it
        // settles, and the one after each (a press it gets after a frame may
        // have come before that frame began): nothing else would come while
        // the pointer rests.
        testing::opened_by_a_click(delete, t0);
        let ms = Duration::from_millis;
        // Its first frame on screen by the second.
        let read = t0 + ms(16) + READ_TIME;
        assert_eq!(
            testing::frames_ask(
                state.view(),
                &[
                    t0,
                    t0 + ms(16),
                    t0 + ms(32),
                    read,
                    read + ms(16),
                    t0 + settle,
                    t0 + settle + ms(16),
                    t0 + 2 * settle
                ]
            ),
            [
                RedrawRequest::NextFrame,
                RedrawRequest::NextFrame,
                RedrawRequest::At(read),
                RedrawRequest::NextFrame,
                RedrawRequest::At(t0 + settle),
                RedrawRequest::NextFrame,
                RedrawRequest::Wait,
                RedrawRequest::Wait,
            ]
        );
        // Each spot where the click that opened it came down.
        for (name, at, _) in &spots {
            testing::opened_by_a_click(*at, t0);
            let mut ui = iced_test::simulator(state.view());
            ui.point_at(*at);
            let _ = ui.simulate(testing::shown(t0));
            let _ = ui.simulate(click.clone());
            let _ = ui.simulate([frame(t0 + settle - ms(1))]);
            let _ = ui.simulate(click.clone());
            // At the frame at which it settles, a press it gets may have
            // come before.
            let _ = ui.simulate([frame(t0 + settle)]);
            let _ = ui.simulate(click.clone());
            // A press while it settles is no click, however late its
            // release.
            let _ = ui.simulate([press(Button::Left)]);
            let _ = ui.simulate([frame(t0 + settle + ms(16))]);
            let _ = ui.simulate([release(Button::Left)]);
            assert_eq!(ui.into_messages().count(), 0, "settling, on {name}");
        }
        // Settled, each takes its click.
        for (name, at, answer) in spots {
            testing::opened_by_a_click(at, t0);
            let mut ui = iced_test::simulator(state.view());
            ui.point_at(at);
            let _ = ui.simulate(testing::shown(t0));
            let _ = ui.simulate([frame(t0 + settle), frame(t0 + settle + ms(16))]);
            let _ = ui.simulate(click.clone());
            assert_eq!(ui.into_messages().collect::<Vec<_>>(), [answer], "{name}");
        }
    }

    /// A dialog a key opened (⌫ on a selected clip), or one that came up
    /// on its own: no click of a double click came down on it, yet it took
    /// none for up to 1.5 s, a click on its button doing nothing.
    #[test]
    fn a_dialog_no_click_opened_takes_a_click_at_once() {
        use iced::mouse::Button;
        use iced::time::Instant;
        use iced::window::RedrawRequest;
        let click = [press(Button::Left), release(Button::Left)];
        let t0 = Instant::now();
        let settle = settle();
        let state = DialogState::new(ConfirmDialog::new("Delete this clip?"));
        let (_, delete) = buttons(&state);
        let answered = || {
            let mut ui = iced_test::simulator(track(state.view()));
            ui.point_at(delete);
            let _ = ui.simulate(testing::shown(t0));
            let _ = ui.simulate(click.clone());
            ui.into_messages().collect::<Vec<_>>()
        };
        let on_screen = [
            RedrawRequest::NextFrame,
            RedrawRequest::NextFrame,
            RedrawRequest::NextFrame,
            RedrawRequest::Wait,
        ];
        // No press yet.
        assert_eq!(
            testing::frames_ask(track(state.view()), &testing::first_frames(t0)),
            on_screen
        );
        assert_eq!(answered(), [Message::Confirm], "no press");
        // The last, there, ended a double click's interval or more before
        // it first drew: a press it takes came after then, and a second
        // press would have come by then.
        last_press::forget();
        testing::opened_by_a_click(delete, t0 - 2 * settle);
        assert_eq!(
            testing::frames_ask(track(state.view()), &testing::first_frames(t0)),
            on_screen
        );
        last_press::forget();
        testing::opened_by_a_click(delete, t0 - 2 * settle);
        assert_eq!(answered(), [Message::Confirm], "a press long before");
        // A key went down (⌫) since.
        last_press::forget();
        testing::opened_by_a_click(delete, t0 - 2 * settle);
        let backspace =
            iced_test::simulator::press_key(keyboard::Key::Named(Named::Backspace), None);
        testing::seen(backspace.clone(), delete, t0 - Duration::from_millis(5));
        assert_eq!(answered(), [Message::Confirm], "a key since");
        // A panel over the window took its focus and gave it back, then a
        // key opened it.
        last_press::forget();
        testing::refocused(t0 - Duration::from_millis(100));
        testing::seen(backspace, delete, t0 - Duration::from_millis(5));
        assert_eq!(answered(), [Message::Confirm], "a key since the focus");
    }

    /// A dialog a click opened settles only where that click came down: a
    /// press elsewhere is no double click's second, and is meant.
    #[test]
    fn a_dialog_a_click_opened_takes_a_click_away_from_it_at_once() {
        use iced::mouse::Button;
        use iced::time::Instant;
        let click = [press(Button::Left), release(Button::Left)];
        let t0 = Instant::now();
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let (cancel, delete) = buttons(&state);
        let clicked = |opened: Point, at: Point| {
            last_press::forget();
            testing::opened_by_a_click(opened, t0);
            let mut ui = iced_test::simulator(track(state.view()));
            ui.point_at(at);
            let _ = ui.simulate(testing::shown(t0));
            let _ = ui.simulate(click.clone());
            ui.into_messages().collect::<Vec<_>>()
        };
        let near = Vector::new(DRIFT_SLOP - 1.0, 0.0);
        let away = Vector::new(DRIFT_SLOP, 0.0);
        assert_eq!(clicked(delete, delete + near), [], "near it");
        assert_eq!(clicked(delete, delete + away), [Message::Confirm], "away");
        assert_eq!(clicked(delete, cancel), [Message::Cancel], "on Cancel");
        assert_eq!(
            clicked(cancel, Point::new(5.0, BELOW_BAND)),
            [Message::Cancel],
            "on the barrier"
        );
    }

    /// What a click at `at` on `state`'s dialog reports after the frames
    /// that put it on screen from `first`, then a frame at each of `then`.
    fn clicked_after(
        state: &DialogState,
        at: Point,
        first: iced::time::Instant,
        then: &[iced::time::Instant],
    ) -> Vec<Message> {
        use iced::mouse::Button;
        let mut ui = iced_test::simulator(track(state.view()));
        ui.point_at(at);
        let _ = ui.simulate(testing::shown(first));
        for time in then {
            let _ = ui.simulate([frame(*time)]);
        }
        let _ = ui.simulate([press(Button::Left), release(Button::Left)]);
        ui.into_messages().collect()
    }

    /// The settle ran an interval from the opening click's press, and was
    /// dropped when the dialog's first frame came an interval or more
    /// after it. The second press of a double click comes within an
    /// interval of the first click's end (its press, as macOS times it, or
    /// its release, as classic Mac OS did), and one that came while the
    /// dialog was still coming up is handled after its first frame: a
    /// press held 150 ms, then a dialog 150 ms coming up (an update and a
    /// view on a large practice), and the buffered second press answered
    /// it at the system's fastest double click; a press held longer than
    /// the interval did the same at any; and at a Mac's default 0.5 s, a
    /// second press 0.37 s after the release, 0.52 s after the press, did.
    #[test]
    fn a_dialog_a_click_opened_settles_however_long_its_click_was_held_and_its_frame_came() {
        use iced::mouse::Button;
        let ms = Duration::from_millis;
        let t0 = iced::time::Instant::now();
        let settle = settle();
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let (_, delete) = buttons(&state);
        let click_at = |pressed: iced::time::Instant, released: iced::time::Instant| {
            last_press::forget();
            testing::pressed(delete, pressed);
            testing::released(released);
        };
        // Held 150 ms, its dialog first drawn an interval and 50 ms after
        // its press.
        click_at(t0, t0 + ms(150));
        let late = clicked_after(&state, delete, t0 + settle + ms(50), &[]);
        assert_eq!(late, [], "late");
        // First drawn an interval or more after the click ended (an update
        // and a view busy that long, or a job the click started): a second
        // press that came meanwhile came before the dialog was on screen,
        // and it takes none of those; one after came too late.
        click_at(t0, t0);
        let first = t0 + 3 * settle;
        let very_late = clicked_after(&state, delete, first, &[]);
        assert_eq!(very_late, [Message::Confirm], "very late");
        // Held two seconds, the dialog opened on its release.
        click_at(t0, t0 + ms(2000));
        let held = clicked_after(&state, delete, t0 + ms(2020), &[]);
        assert_eq!(held, [], "held");
        // A second press timed from the release: up to the interval after
        // it.
        click_at(t0, t0 + ms(150));
        let from_release = clicked_after(&state, delete, t0 + ms(170), &[t0 + ms(150) + settle]);
        assert_eq!(from_release, [], "timed from the release");
        // Opened on its press (still held as it came up), let go two
        // seconds after: for an interval from the release, or the pause a
        // red button waits for, until the frame after the one at its end.
        let harmless = harmless();
        for (state, wait, late, answer) in [
            (&harmless, settle, 0, vec![]),
            (&harmless, settle, 1, vec![Message::Confirm]),
            (&state, last_press::RUN_PAUSE, 0, vec![]),
            (&state, last_press::RUN_PAUSE, 1, vec![Message::Confirm]),
        ] {
            let end = t0 + ms(2000) + wait;
            let frames = [end + ms(late) - ms(1), end + ms(late)];
            last_press::forget();
            testing::pressed(delete, t0);
            let mut ui = iced_test::simulator(track(state.view()));
            ui.point_at(delete);
            let _ = ui.simulate(testing::shown(t0 + ms(10)));
            testing::released(t0 + ms(2000));
            let _ = ui.simulate(frames.map(frame));
            let _ = ui.simulate([press(Button::Left), release(Button::Left)]);
            let messages = ui.into_messages().collect::<Vec<_>>();
            assert_eq!(messages, answer, "let go late, frames at {frames:?}");
        }
    }

    /// Back from another app (⌘-Tab, or a panel's click), the window took
    /// nothing in until a dialog came up on its own seconds later (a sync
    /// conflict, a page "left behind"): that dialog settled around the
    /// click that brought the window back, or the last click on it, and
    /// took no click for up to 1.5 s, under an arrow and with no hover.
    #[test]
    fn a_dialog_that_comes_up_on_its_own_long_after_the_last_click_takes_a_click_at_once() {
        let t0 = iced::time::Instant::now();
        let state = DialogState::new(ConfirmDialog::new("Keep your changes?"));
        let (cancel, delete) = buttons(&state);
        let later = Duration::from_secs(10);
        // The window got its focus back from a panel, then nothing.
        last_press::forget();
        testing::refocused(t0 - later);
        assert_eq!(clicked_after(&state, cancel, t0, &[]), [Message::Cancel]);
        // The last click there, then nothing.
        last_press::forget();
        testing::opened_by_a_click(delete, t0 - later);
        assert_eq!(clicked_after(&state, delete, t0, &[]), [Message::Confirm]);
    }

    /// A window of its own with `state`'s dialog in it, first drawn at `at`,
    /// the pointer on `button`; the click before it, if one opened it, let
    /// go 30 ms before.
    fn live<'a>(
        state: &'a DialogState,
        button: Point,
        at: iced::time::Instant,
        clicked: bool,
    ) -> testing::Live<'a, Message> {
        let ms = Duration::from_millis;
        last_press::forget();
        if clicked {
            testing::pressed(button, at - ms(90));
            testing::released(at - ms(30));
        }
        testing::Live::new(state.view(), button, at)
    }

    /// The system's double-click speeds a dialog settles by: its fastest, a
    /// Mac's default, and the slowest, which it takes for less.
    const SPEEDS: [Duration; 3] = [
        Duration::from_millis(150),
        Duration::from_millis(500),
        Duration::from_millis(5000),
    ];

    /// A double click whose first opened a dialog, or came down as it came
    /// up on its own, on a word beneath: its second is not the dialog's,
    /// however far apart the system lets the two be, nor is a third that
    /// slips in behind. The second on the word deleted.
    #[test]
    fn a_double_click_answers_no_dialog_that_came_up_under_it() {
        let ms = Duration::from_millis;
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let (_, delete) = buttons(&state);
        for speed in SPEEDS {
            testing::with_system_interval(speed, || {
                let settle = settle();
                let t0 = iced::time::Instant::now();
                for opened in [true, false] {
                    for apart in [100, 200, 300, 450, 700, 1200, 1500].map(ms) {
                        // The second goes down within the interval of the
                        // first's release.
                        if apart - ms(60).min(apart) >= settle {
                            continue;
                        }
                        let mut window = live(&state, delete, t0, opened);
                        let mut clicked = Vec::new();
                        let first = if opened {
                            t0 - ms(90)
                        } else {
                            clicked.extend(window.click(t0 + ms(40)));
                            t0 + ms(40)
                        };
                        let second = first + apart;
                        clicked.extend(window.click(second));
                        assert_eq!(clicked, [], "{opened}, {apart:?} apart");
                        if opened {
                            clicked.extend(window.click(second + ms(150)));
                            assert_eq!(clicked, [], "a third, {apart:?}");
                        }
                    }
                }
            });
        }
    }

    /// The windows a dialog is clicked in: at each of the system's
    /// double-click speeds, how long a frame takes to draw, and whether the
    /// platform tells when a button went down.
    fn windows() -> impl Iterator<Item = (Duration, Duration, bool)> {
        SPEEDS.into_iter().flat_map(|speed| {
            [0, 100].into_iter().flat_map(move |draw| {
                [false, true].map(|timed| (speed, Duration::from_millis(draw), timed))
            })
        })
    }

    /// A dialog whose confirm button, still labelled Delete, is no red one:
    /// it takes a click as every button did before what destroys waited out
    /// slower runs of them (`last_press`), so the rule for a double click can
    /// be told from that one.
    fn harmless() -> DialogState {
        DialogState::new(ConfirmDialog::new("Delete?").harmless())
    }

    /// Somebody who clicks a button in a dialog steadily gets an answer in
    /// by the third click, at any pace of 400 ms or more, however long each
    /// is held, and at any double-click speed: whether a click opened the
    /// dialog there (on a red button, a second's pause between them), or it
    /// came up on its own a moment before the first.
    /// Each click it kept put it off by a whole interval once, and one a
    /// second never answered at the slowest; and in a window with nothing
    /// else to draw it was deaf everywhere, to Return as well: the frame it
    /// takes them from gave way to the one a kept click asked for.
    #[test]
    fn a_dialog_answers_somebody_who_clicks_it_steadily() {
        let ms = Duration::from_millis;
        let (red, harmless) = (DialogState::new(ConfirmDialog::new("Delete?")), harmless());
        let (_, delete) = buttons(&red);
        assert_eq!(buttons(&harmless).1, delete);
        let t0 = iced::time::Instant::now();
        for (speed, draw, timed) in windows() {
            testing::with_system_interval(speed, || {
                for apart in [400, 450, 500, 600, 800, 1000, 1250, 1500].map(ms) {
                    // A press handled late may have come two frames before.
                    let late = if timed { ms(0) } else { draw * 2 + ms(32) };
                    let waited_out = |held| apart < held + last_press::RUN_PAUSE + late;
                    // The first click on it: the opening click's pace, or
                    // that long after it came up.
                    let firsts = [(true, apart - ms(90))]
                        .into_iter()
                        .chain([10, 200, 320].map(|at| (false, ms(at))));
                    for ((opened, first), held) in
                        firsts.flat_map(|first| [60, 150].map(|held| (first, ms(held))))
                    {
                        let state = if opened && waited_out(held) {
                            &harmless
                        } else {
                            &red
                        };
                        let mut window = live(state, delete, t0, opened);
                        (window.draw, window.timed) = (draw, timed);
                        let clicks = (0..10u32)
                            .find(|n| {
                                let at = t0 + first + *n * apart;
                                !window.click_held(at, held).is_empty()
                            })
                            .map(|n| n + 1);
                        // Timed as they are handled, on slow frames, they
                        // may come together by two of those.
                        let most = if timed || draw.is_zero() { 3 } else { 4 };
                        assert!(
                            clicks.is_some_and(|clicks| clicks <= most),
                            "answered click {clicks:?}, {apart:?} apart from {first:?}, held \
                             {held:?}, {speed:?}, {draw:?} a frame, timed: {timed}, opened by a \
                             click: {opened}"
                        );
                    }
                }
            });
        }
    }

    /// Clicks in quick succession on one spot never confirm a delete,
    /// however many: nothing seeming to happen on a slow machine, the user
    /// clicks a card's trash again and again, and the fourth or fifth
    /// deleted the practice for good. A click on another button meanwhile is
    /// answered at once, and one on that spot after a short pause, or a
    /// longer one where a click opened the dialog there.
    #[test]
    fn a_run_of_quick_clicks_never_confirms_a_delete() {
        let ms = Duration::from_millis;
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let (cancel, delete) = buttons(&state);
        let t0 = iced::time::Instant::now();
        for (speed, draw, timed) in windows() {
            testing::with_system_interval(speed, || {
                for (apart, held) in [
                    (100, 10),
                    (150, 60),
                    (200, 60),
                    (250, 10),
                    (300, 60),
                    (350, 10),
                    (350, 60),
                ] {
                    let (apart, held) = (ms(apart), ms(held));
                    for (opened, first) in [
                        (true, apart.saturating_sub(ms(90))),
                        (false, ms(10)),
                        (false, UNASKED_READ_TIME - ms(1)),
                    ] {
                        let case = format!(
                            "{apart:?} apart from {first:?}, held {held:?}, {speed:?}, {draw:?} \
                             a frame, timed: {timed}, opened by a click: {opened}"
                        );
                        let run = || {
                            let mut window = live(&state, delete, t0, opened);
                            (window.draw, window.timed) = (draw, timed);
                            let mut at = t0 + first;
                            for n in 0..15 {
                                at = t0 + first + n * apart;
                                let answered = window.click_held(at, held);
                                assert_eq!(answered, [], "click {}, {case}", n + 1);
                            }
                            (window, at)
                        };
                        let (mut window, last) = run();
                        window.point_at(cancel);
                        let elsewhere = window.click(last + ms(100));
                        assert_eq!(elsewhere, [Message::Cancel], "elsewhere, {case}");
                        let (mut window, last) = run();
                        // Handled up to two frames late, where that is all
                        // the time there is.
                        let late = if timed { ms(0) } else { draw * 2 };
                        let pause = if opened {
                            held + last_press::RUN_PAUSE + ms(40)
                        } else {
                            ms(400)
                        };
                        let paused = window.click(last + pause + late);
                        assert_eq!(paused, [Message::Confirm], "a pause, {case}");
                    }
                }
            });
        }
    }

    /// Nor do slower ones, where the first opened the dialog there: 0.4 s
    /// apart, the third click on a card's trash deleted the practice. A
    /// click on Delete is taken after a pause, at once elsewhere on it, and
    /// back there, once the pointer has been elsewhere, as soon as it is no
    /// double click's second.
    #[test]
    fn no_run_of_clicks_confirms_the_delete_it_brought_up() {
        use iced::mouse::Event as Mouse;
        let ms = Duration::from_millis;
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let (cancel, delete) = buttons(&state);
        let spot = delete - Vector::new(14.0, 0.0);
        let other = spot + Vector::new(DRIFT_SLOP + 2.0, 0.0);
        let t0 = iced::time::Instant::now();
        for (speed, draw, timed) in windows() {
            testing::with_system_interval(speed, || {
                for apart in [60, 200, 360, 370, 380, 390, 400, 450, 500, 650, 800, 950].map(ms) {
                    let case =
                        format!("{apart:?} apart, {speed:?}, {draw:?} a frame, timed: {timed}");
                    // The opening click's press, then eight more.
                    let run = || {
                        let mut window = live(&state, spot, t0, true);
                        (window.draw, window.timed) = (draw, timed);
                        let mut at = t0 - ms(90);
                        for n in 0..8 {
                            at += apart;
                            if at <= t0 {
                                continue;
                            }
                            let answered = window.click_held(at, ms(40));
                            assert_eq!(answered, [], "click {}, {case}", n + 2);
                        }
                        (window, at)
                    };
                    let late = if timed { ms(0) } else { draw * 2 };
                    // A double click's second may be as slow as the system
                    // lets it, however short the run.
                    let settled = t0 + settle() + ms(40) + late;
                    let (mut window, last) = run();
                    let paused = window
                        .click(settled.max(last + ms(40) + last_press::RUN_PAUSE + ms(40) + late));
                    assert_eq!(paused, [Message::Confirm], "a pause, {case}");
                    let (mut window, last) = run();
                    window.point_at(other);
                    // Once the dialog has been read, the run ever so quick.
                    let elsewhere = window.click((last + ms(100)).max(t0 + ms(700)));
                    assert_eq!(elsewhere, [Message::Confirm], "elsewhere on it, {case}");
                    let (mut window, last) = run();
                    for (at, to) in [(ms(100), cancel), (ms(200), spot)] {
                        window.point_at(to);
                        let moved = Event::Mouse(Mouse::CursorMoved { position: to });
                        assert_eq!(window.send(&[moved], last + at), []);
                    }
                    let back = window.click(settled.max(last + ms(400) + late));
                    assert_eq!(back, [Message::Confirm], "away and back, {case}");
                }
            });
        }
    }

    /// A plain button that does what cannot be undone (merging two takes)
    /// waits a run of clicks out as a red one does, and takes Return as a
    /// plain one does.
    #[test]
    fn a_plain_button_that_cannot_be_undone_waits_out_a_run_and_takes_return() {
        let ms = Duration::from_millis;
        let for_good = DialogState::new(ConfirmDialog::new("Delete?").destructive(false));
        let harmless = harmless();
        let (_, confirm) = buttons(&for_good);
        let t0 = iced::time::Instant::now();
        for (state, timed) in [&for_good, &harmless]
            .into_iter()
            .flat_map(|state| [true, false].map(|timed| (state, timed)))
        {
            for apart in [400, 700, 950].map(ms) {
                // The opening click's press, then eight more: which it took.
                let run = || {
                    let mut window = live(state, confirm, t0, true);
                    window.timed = timed;
                    let first = t0 - ms(90);
                    let took =
                        (1..=8).find(|n| !window.click_held(first + *n * apart, ms(40)).is_empty());
                    (took, window, first + took.unwrap_or(8) * apart + ms(40))
                };
                let case = format!("{apart:?} apart, timed: {timed}");
                let (took, mut window, last) = run();
                if std::ptr::eq(state, &harmless) {
                    assert!(took.is_some(), "nothing is lost, {case}");
                    continue;
                }
                assert_eq!(took, None, "{case}");
                let paused = window.click(last + last_press::RUN_PAUSE + ms(40));
                assert_eq!(paused, [Message::Confirm], "a pause, {case}");
                let (_, mut window, last) = run();
                let answered = window.send(&[key(Named::Enter, false)], last + ms(60));
                assert_eq!(answered, [Message::Confirm], "Return, {case}");
            }
        }
    }

    /// A click of the run beside the red button, held until long after the
    /// others would have ended it, is a pause from its end as well: the
    /// button asks for the frames by which the run is over, drawn for nothing
    /// else, and takes the click after them.
    #[test]
    fn a_red_button_takes_a_click_once_one_held_beside_it_is_long_over() {
        let ms = Duration::from_millis;
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let delete = iced_test::simulator(state.view())
            .find("Delete")
            .expect("Delete")
            .bounds();
        // Off the button, 12 past its label, and on it.
        let on = Point::new(delete.x + delete.width + 6.0, delete.center_y());
        let beside = on + Vector::new(12.0, 0.0);
        let t0 = iced::time::Instant::now();
        for timed in [true, false] {
            let mut window = live(&state, beside, t0, true);
            window.timed = timed;
            assert_eq!(window.click_held(t0 + ms(850), ms(1400)), []);
            window.point_at(on);
            let moved = Event::Mouse(iced::mouse::Event::CursorMoved { position: on });
            assert_eq!(window.send(&[moved], t0 + ms(2300)), []);
            assert_eq!(window.click(t0 + ms(2900)), [], "timed: {timed}");
            let paused = t0 + ms(2960) + last_press::RUN_PAUSE + ms(40);
            assert_eq!(window.click(paused), [Message::Confirm], "timed: {timed}");
            // With no click between.
            let mut window = live(&state, beside, t0, true);
            window.timed = timed;
            assert_eq!(window.click_held(t0 + ms(850), ms(1400)), []);
            window.point_at(on);
            let paused = t0 + ms(2250) + last_press::RUN_PAUSE + ms(40);
            assert_eq!(window.click(paused), [Message::Confirm], "timed: {timed}");
        }
    }

    /// Cancel, and a button that is no red one, answer such a run as they
    /// did: by its third click, 0.4 s apart. So do Escape and Return in the
    /// midst of one.
    #[test]
    fn a_run_of_clicks_is_answered_where_nothing_is_destroyed() {
        let ms = Duration::from_millis;
        let (red, harmless) = (DialogState::new(ConfirmDialog::new("Delete?")), harmless());
        let (cancel, confirm) = buttons(&harmless);
        let t0 = iced::time::Instant::now();
        for (state, at, answer) in [
            (&red, cancel, Message::Cancel),
            (&harmless, confirm, Message::Confirm),
        ] {
            let mut window = live(state, at, t0, true);
            let answers = [310, 710].map(|after| window.click(t0 + ms(after)));
            assert_eq!(answers, [vec![], vec![answer]]);
        }
        // Nor does a key wait for one to be over.
        for (state, key, answer) in [
            (&red, key(Named::Escape, false), Message::Cancel),
            (&harmless, key(Named::Enter, false), Message::Confirm),
        ] {
            let mut window = live(state, confirm, t0, true);
            assert_eq!(window.click(t0 + ms(310)), []);
            assert_eq!(window.send(&[key], t0 + ms(400)), [answer]);
        }
    }

    /// Frames so slow that the one from which a press counts as settled is
    /// drawn long after: clicks well over a double click apart were each
    /// taken for one of a run. The platform's word for when they came tells
    /// them from one.
    #[test]
    fn slow_frames_make_no_run_of_clicks_far_apart() {
        let ms = Duration::from_millis;
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let (_, delete) = buttons(&state);
        let t0 = iced::time::Instant::now();
        let mut most = 0;
        for apart in (600..=800).step_by(25).map(ms) {
            for first in (0..800).step_by(25).map(ms) {
                let mut window = live(&state, delete, t0, false);
                (window.draw, window.timed) = (ms(400), true);
                let answered = (0..20u32)
                    .find(|n| !window.click(t0 + first + *n * apart).is_empty())
                    .expect("answered");
                most = most.max(answered + 1);
            }
        }
        assert!(most <= 3, "{most} clicks");
    }

    /// Somebody who clicks a button in a dialog once a second, each frame
    /// taking 0.4 s, whether or not something else keeps the window drawing,
    /// gets an answer in: each click that came before the dialog had settled
    /// around the last put it off by another whole double click, and it was
    /// deaf for as long as they went on.
    #[test]
    fn a_dialog_on_slow_frames_answers_a_click_a_second() {
        let ms = Duration::from_millis;
        let (red, harmless) = (DialogState::new(ConfirmDialog::new("Delete?")), harmless());
        let (_, delete) = buttons(&red);
        let t0 = iced::time::Instant::now();
        // Handled up to two frames late, where the platform does not tell
        // when a click came.
        for (timed, most) in [(true, 2), (false, 4)] {
            for (opened, busy) in [(true, true), (true, false), (false, true), (false, false)] {
                // Nor does it tell there that they are a pause apart, which
                // is no run a red button waits out.
                let state = if opened && !timed { &harmless } else { &red };
                // Each held for 60 ms.
                let apart = if opened && timed {
                    ms(60) + last_press::RUN_PAUSE
                } else {
                    ms(1000)
                };
                for first in (0..1000).step_by(25).map(ms) {
                    let mut window = live(state, delete, t0, opened);
                    (window.draw, window.timed, window.busy) = (ms(400), timed, busy);
                    let clicks = (0..10u32)
                        .find(|n| !window.click(t0 + first + apart * *n).is_empty())
                        .map(|n| n + 1);
                    assert!(
                        clicks.is_some_and(|clicks| clicks <= most),
                        "answered click {clicks:?}, the first {first:?} on, timed: {timed}, \
                         opened by a click: {opened}, busy: {busy}"
                    );
                }
            }
        }
    }

    /// A click that came too soon asked for the frame at which the dialog
    /// would have settled around it, in place of the sooner one from which
    /// it takes an answer: with nothing else to draw, that one never came,
    /// and it took none, nor Return.
    #[test]
    fn a_click_too_soon_puts_off_no_answer_elsewhere() {
        let ms = Duration::from_millis;
        let t0 = iced::time::Instant::now();
        let state = DialogState::new(ConfirmDialog::new("Keep it?").harmless());
        let mut ui = iced_test::simulator(state.view());
        let cancel = ui.find("Cancel").expect("Cancel").bounds().center();
        let read = t0 + UNASKED_READ_TIME + ms(40);
        let too_soon = || {
            let mut window = live(&state, Point::new(5.0, BELOW_BAND), t0, false);
            assert_eq!(window.click(t0 + ms(80)), []);
            window
        };
        let mut window = too_soon();
        window.point_at(cancel);
        assert_eq!(window.click(read), [Message::Cancel]);
        // It asks for no more once it has settled.
        window.until(t0 + ms(5000));
        assert!(window.is_idle());
        let enter = [key(Named::Enter, false)];
        assert_eq!(too_soon().send(&enter, read), [Message::Confirm]);
    }

    /// A dialog up and read, the user goes to another app (whose window
    /// covers this one, or not) and comes back. As with an AppKit sheet the
    /// click that brings the window to the front only does that, the next
    /// answers, and so does Return at once. It took to be read again: a
    /// click or a Return a moment after did nothing.
    #[test]
    fn a_dialog_that_was_read_answers_at_once_as_the_window_comes_back() {
        use iced::mouse::Button;
        let ms = Duration::from_millis;
        let t0 = iced::time::Instant::now();
        let focus = |event| Event::Window(event);
        let (left, back) = (t0 + ms(2000), t0 + ms(6000));
        let state = DialogState::new(ConfirmDialog::new("Keep it?").harmless());
        let mut ui = iced_test::simulator(state.view());
        let button = ui.find("Delete").expect("its button").bounds();
        for covered in [false, true] {
            let away = || {
                let mut window = live(&state, button.center(), t0, false);
                assert_eq!(window.send(&[focus(window::Event::Unfocused)], left), []);
                window.covered = covered;
                if covered {
                    // Drawn there all the same, for something else.
                    window.uncover(left + ms(500));
                    window.covered = true;
                    window.until(left + ms(1000));
                }
                window.uncover(back);
                window
            };
            let gained = [focus(window::Event::Focused)];
            // The click that brings it back, in with the focus.
            let mut window = away();
            let press = [press(Button::Left)];
            assert_eq!(
                window.send(&[gained[0].clone(), press[0].clone()], back),
                []
            );
            assert_eq!(window.send(&[release(Button::Left)], back + ms(60)), []);
            let next = window.click(back + ms(250));
            assert_eq!(next, [Message::Confirm], "covered: {covered}");
            // Its press handed in after a frame, but down before the focus
            // came, as macOS times it.
            let mut window = away();
            assert_eq!(window.send(&gained, back), []);
            window.until(back + ms(40));
            assert_eq!(window.arrived(&press, back - ms(3)), []);
            assert_eq!(window.send(&[release(Button::Left)], back + ms(80)), []);
            assert_eq!(window.click(back + ms(250)), [Message::Confirm]);
            // Its press before the focus.
            let mut window = away();
            assert_eq!(
                window.send(&[press[0].clone(), gained[0].clone()], back),
                []
            );
            assert_eq!(window.send(&[release(Button::Left)], back + ms(60)), []);
            assert_eq!(window.click(back + ms(250)), [Message::Confirm]);
            // The focus never comes: only the first press waits on it.
            let mut window = away();
            assert_eq!(window.click(back), []);
            assert_eq!(window.click(back + ms(600)), [Message::Confirm]);
            // Back by ⌘-Tab: any click counts, and Return.
            let mut window = away();
            assert_eq!(window.send(&gained, back), []);
            assert_eq!(window.click(back + ms(100)), [Message::Confirm]);
            let mut window = away();
            assert_eq!(window.send(&gained, back), []);
            let enter = [key(Named::Enter, false)];
            assert_eq!(window.send(&enter, back + ms(1)), [Message::Confirm]);
        }
    }

    /// A window minimized or behind another (its click let through: macOS
    /// gives a window the click that brings it to the front) drew a dialog
    /// that came up meanwhile, and the click that brought the window back
    /// answered a dialog nobody had seen. Back, it takes no press until
    /// three more frames have shown it, and asks for them. One that came up
    /// once the focus had gone never saw it go, and took that click.
    #[test]
    fn a_dialog_drawn_while_the_window_was_away_takes_no_press_until_it_is_shown_again() {
        use crate::ui::core::widgets::pan_zoom::testing::handled_at;
        use iced::mouse::Button;
        use iced::window::RedrawRequest;
        let ms = Duration::from_millis;
        let t0 = iced::time::Instant::now();
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let (_, delete) = buttons(&state);
        let click = [press(Button::Left), release(Button::Left)];
        // No click opened it.
        for gone_since in [true, false] {
            for drawn in 1..=4 {
                last_press::forget();
                testing::opened_by_a_click(Point::ORIGIN, t0 - 10 * settle());
                let mut window = testing::Steps::new(track(state.view()), Some(delete));
                if gone_since {
                    let _ = window.step(&[Event::Window(window::Event::Unfocused)]);
                }
                for frame in testing::shown(t0) {
                    let _ = window.step(&[frame]);
                }
                // The click that brings it back comes in with its focus. Each
                // press has its time from the test, as the frames have: read
                // off the clock, a busy machine's came after frames that were
                // to follow it.
                let returned = t0 + ms(400);
                let back = Event::Window(window::Event::Focused);
                let asked = handled_at(returned, || {
                    window.step(&[back, click[0].clone(), click[1].clone()])
                });
                assert_eq!(asked, RedrawRequest::NextFrame);
                assert!(window.messages.is_empty(), "the click that brought it back");
                // Shown so long after it that no run of clicks goes on.
                let frames = testing::first_frames(returned + 2 * last_press::RUN_PAUSE);
                for at in &frames[..drawn] {
                    let _ = window.step(&[frame(*at)]);
                }
                let _ = handled_at(frames[drawn - 1], || window.step(&click));
                let read = drawn == frames.len();
                let taken = window.messages == [Message::Confirm];
                assert_eq!(taken, read, "after {drawn} frames: {:?}", window.messages);
                assert!(taken || window.messages.is_empty());
            }
        }
    }

    /// A window on a Space swiped away from may keep its focus, and draws a
    /// dialog that comes up there all the same. Those frames showed it to
    /// nobody, and the first click after the window came back answered it.
    /// They do not count, nor does it ask for more of them (it would have
    /// kept the window drawing); it takes a click once those after have
    /// shown it. One read before then has been read.
    #[test]
    fn frames_nobody_can_see_do_not_show_a_dialog() {
        use crate::ui::core::widgets::pan_zoom::testing::handled_at;
        use iced::mouse::Button;
        use iced::window::RedrawRequest;
        let ms = Duration::from_millis;
        let t0 = iced::time::Instant::now();
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let (_, delete) = buttons(&state);
        let click = [press(Button::Left), release(Button::Left)];
        // No click opened it. Each click that follows is timed as at the
        // start, for the frames alone to tell whether it is taken: read off
        // the clock, a busy machine's went on a run of clicks or came ahead
        // of the frames.
        for seen_before in [false, true] {
            last_press::forget();
            testing::opened_by_a_click(Point::ORIGIN, t0 - 10 * settle());
            let mut window = testing::Steps::new(track(state.view()), Some(delete));
            if seen_before {
                for frame in testing::shown(t0 - ms(1000)) {
                    let _ = window.step(&[frame]);
                }
            }
            for frame in testing::shown(t0) {
                let asked = occlusion::with(true, || window.step(&[frame]));
                assert_eq!(asked, RedrawRequest::Wait);
            }
            if seen_before {
                let _ = handled_at(t0, || window.step(&click));
                assert_eq!(window.messages, [Message::Confirm]);
                continue;
            }
            // Back: the run loop has it drawn again.
            let back = t0 + ms(1000);
            for at in [back, back + ms(16), back + ms(32)] {
                let _ = window.step(&[frame(at)]);
                let _ = handled_at(t0, || window.step(&click));
                assert!(window.messages.is_empty(), "{:?}", window.messages);
            }
            let read = back + ms(16) + UNASKED_READ_TIME;
            for at in [read, read + ms(16)] {
                let _ = window.step(&[frame(at)]);
            }
            let _ = handled_at(t0, || window.step(&click));
            assert_eq!(window.messages, [Message::Confirm]);
        }
    }

    /// The click that opened it was held as it came up: a double click's
    /// second may come until an interval after its release. It moved the
    /// settle on at a frame after the release, and asked for none: with
    /// the pointer at rest no frame came, and the second press was taken.
    /// It moves it on at the release, and asks for the frame at its end.
    #[test]
    fn a_dialog_whose_click_is_let_go_after_it_came_up_settles_from_the_release() {
        use iced::mouse::Button;
        use iced::window::RedrawRequest;
        let ms = Duration::from_millis;
        let t0 = iced::time::Instant::now();
        let settle = settle();
        let state = harmless();
        let (_, delete) = buttons(&state);
        testing::pressed(delete, t0);
        let mut window = testing::Steps::new(state.view(), Some(delete));
        for frame in testing::shown(t0 + ms(10)) {
            let _ = window.step(&[frame]);
        }
        // The frames it asked for, the click still held.
        let _ = window.step(&[frame(t0 + ms(10) + settle)]);
        let asked = window.step(&[frame(t0 + ms(26) + settle)]);
        assert_eq!(asked, RedrawRequest::Wait, "held");
        // Let go two intervals on.
        let let_go = t0 + 2 * settle;
        testing::released(let_go);
        let asked = window.step(&[release(Button::Left)]);
        assert_eq!(asked, RedrawRequest::At(let_go + settle));
        // The double click's second, with no frame since.
        let _ = window.step(&[press(Button::Left), release(Button::Left)]);
        assert!(window.messages.is_empty(), "{:?}", window.messages);
    }

    /// A finger's second tap lands further off than a double click's
    /// second press (up to `DOUBLE_TAP_SLOP`, as Flutter's double tap's),
    /// and one 30 px from the first was taken.
    #[test]
    fn a_dialog_a_tap_opened_takes_no_tap_where_a_double_taps_second_lands() {
        use iced::touch::{Event as Touch, Finger};
        let t0 = iced::time::Instant::now();
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let (_, delete) = buttons(&state);
        let tap = |id: u64, at: Point| {
            let id = Finger(id);
            [
                Event::Touch(Touch::FingerPressed { id, position: at }),
                Event::Touch(Touch::FingerLifted { id, position: at }),
            ]
        };
        let tapped = |at: Point| {
            for event in tap(0, delete) {
                testing::seen(event, delete, t0);
            }
            let mut ui = iced_test::simulator(state.view());
            ui.point_at(at);
            let _ = ui.simulate(testing::shown(t0));
            let _ = ui.simulate(tap(1, at));
            ui.into_messages().collect::<Vec<_>>()
        };
        assert_eq!(tapped(delete + Vector::new(30.0, 0.0)), [], "30 px off");
        assert_eq!(tapped(delete + Vector::new(0.0, -60.0)), [], "60 px off");
        assert_eq!(
            tapped(Point::new(5.0, BELOW_BAND)),
            [Message::Cancel],
            "far off, on the barrier"
        );
    }

    /// A double click on an open panel's file: its first click closed the
    /// panel, whose choice opened a dialog ("Replace the current
    /// lyrics?"), and its second came down on the window, on that dialog's
    /// barrier mostly. The window never saw the first, which the panel
    /// took: its last click was the one that opened the panel, long
    /// before, and the dialog took the second.
    #[test]
    fn a_dialog_a_panels_click_opened_takes_no_click_anywhere_while_it_settles() {
        use iced::window::RedrawRequest;
        let ms = Duration::from_millis;
        let t0 = iced::time::Instant::now();
        let settle = settle();
        let state = DialogState::new(ConfirmDialog::new("Replace the current lyrics?"));
        let (cancel, delete) = buttons(&state);
        let barrier = Point::new(5.0, BELOW_BAND);
        let panel_closed = || {
            last_press::forget();
            // The Import click, then the panel over the window.
            testing::opened_by_a_click(Point::new(300.0, 200.0), t0 - ms(5000));
            testing::refocused(t0);
        };
        panel_closed();
        let first = t0 + ms(20);
        assert_eq!(
            testing::frames_ask(track(state.view()), &testing::first_frames(first)),
            [
                RedrawRequest::NextFrame,
                RedrawRequest::NextFrame,
                RedrawRequest::NextFrame,
                RedrawRequest::At(first + settle)
            ]
        );
        for (name, at) in [
            ("the barrier", barrier),
            ("Cancel", cancel),
            ("Delete", delete),
        ] {
            panel_closed();
            let settling = clicked_after(&state, at, first, &[first + settle]);
            assert_eq!(settling, [], "{name}");
            // What replaces waits out a slower run from that click on.
            let end = if at == delete {
                t0 + last_press::RUN_PAUSE
            } else {
                first + settle
            };
            panel_closed();
            let settled = clicked_after(&state, at, first, &[end, end + ms(1)]);
            assert_eq!(settled.len(), 1, "{name}, settled");
        }
        // A click into the window gave it its focus back: one it saw, and
        // it settles only where that came down.
        panel_closed();
        testing::opened_by_a_click(delete, t0);
        assert_eq!(clicked_after(&state, cancel, first, &[]), [Message::Cancel]);
    }

    /// While it settled, its buttons showed their hover and the hand
    /// cursor under the pointer, and took no click: nothing looks
    /// pressable where nothing takes a press, and away from there, or once
    /// it has settled, it does again.
    #[test]
    fn nothing_looks_pressable_where_it_settles() {
        use crate::ui::core::widgets::animated::testing::{near, Frames, MS};
        use crate::ui::core::widgets::controls::dialog_button_colors;
        use iced::mouse::Interaction;
        use iced::time::Instant;
        use iced::widget::button;
        let t0 = Instant::now();
        // One that destroys nothing, and a red one, which waits out a run of
        // clicks from the one that opened it.
        let red = DialogState::new(ConfirmDialog::new("Delete?"));
        for (state, settle, red) in [
            (harmless(), settle(), false),
            (red, last_press::RUN_PAUSE, true),
        ] {
            let kind = if red {
                DialogButton::Destructive
            } else {
                DialogButton::Primary
            };
            let (cancel, delete) = buttons(&state);
            // Delete's fill, clear of its label.
            let label = iced_test::simulator(state.view())
                .find("Delete")
                .expect("Delete")
                .bounds();
            let fill = Point::new(label.x - 6.0, delete.y);
            let fill_of = |status| dialog_button_colors(kind, status).0.expect("filled");
            let hovered = |window: &Frames| {
                let shown = window.pixel(fill);
                let hovered = near(shown, fill_of(button::Status::Hovered));
                assert!(
                    hovered || near(shown, fill_of(button::Status::Active)),
                    "{shown:?} at {fill:?}"
                );
                hovered
            };
            last_press::forget();
            testing::opened_by_a_click(delete, t0);
            let mut window = Frames::new(iced::Size::new(1024.0, 768.0));
            // Before it is on screen it takes no press anywhere.
            window.point_at(if red { delete } else { cancel });
            for (n, at) in testing::first_frames(t0).into_iter().enumerate().take(3) {
                window.frame(track(state.view()), &[], at);
                assert_eq!(window.interaction(), Interaction::Idle, "frame {n}");
            }
            window.point_at(delete);
            window.frame(track(state.view()), &[], testing::first_frames(t0)[3]);
            assert_eq!(window.interaction(), Interaction::Idle, "settling");
            assert!(!hovered(&window), "settling");
            // Once the pointer has been away, a run of clicks is over.
            if !red {
                window.point_at(cancel);
                window.frame(track(state.view()), &[], t0 + settle - 20 * MS);
                assert_eq!(window.interaction(), Interaction::Pointer, "away");
                window.point_at(delete);
            }
            window.frame(track(state.view()), &[], t0 + settle - 19 * MS);
            assert_eq!(window.interaction(), Interaction::Idle, "back");
            assert!(!hovered(&window), "back");
            // A press it gets after the frame at which it settles may have
            // come before: it settles at the next.
            window.frame(track(state.view()), &[], t0 + settle);
            assert_eq!(window.interaction(), Interaction::Idle, "at its end");
            window.frame(track(state.view()), &[], t0 + settle + MS);
            assert_eq!(window.interaction(), Interaction::Pointer, "settled");
            assert!(hovered(&window), "settled");
        }
    }

    /// What came before a dialog first shows, and how long it must then show.
    struct Before {
        name: &'static str,
        /// Has the window take it in, the dialog's first frame to come at
        /// the time given.
        take_in: fn(iced::time::Instant),
        /// The system's double-click interval.
        interval: Duration,
        read: Duration,
    }

    /// The window's last click, let go `before` before `t0`, away from where
    /// a dialog is answered.
    fn last_clicked(t0: iced::time::Instant, before: Duration) {
        last_press::forget();
        testing::opened_by_a_click(Point::new(900.0, 700.0), t0 - before);
    }

    const ASKED: Before = Before {
        name: "a click that asked for it",
        take_in: |t0| last_clicked(t0, Duration::from_millis(30)),
        interval: SETTLE_DEFAULT,
        read: READ_TIME,
    };
    const NO_CLICK: Before = Before {
        name: "no click",
        take_in: |_| last_press::forget(),
        interval: SETTLE_DEFAULT,
        read: UNASKED_READ_TIME,
    };
    const LONG_BEFORE: Before = Before {
        name: "a click long before",
        take_in: |t0| last_clicked(t0, Duration::from_secs(10)),
        interval: SETTLE_DEFAULT,
        read: UNASKED_READ_TIME,
    };
    /// Within the slowest double click's interval all the same.
    const A_JOBS_END: Before = Before {
        name: "a click whose job took longer than anyone waits for",
        take_in: |t0| last_clicked(t0, Duration::from_millis(600)),
        interval: Duration::from_millis(5000),
        read: UNASKED_READ_TIME,
    };
    /// To a dialog that came up meanwhile.
    const BACK: Before = Before {
        name: "a click that brought the window back",
        take_in: |t0| {
            last_press::forget();
            testing::refocused(t0 - Duration::from_millis(5));
        },
        interval: SETTLE_DEFAULT,
        read: UNASKED_READ_TIME,
    };

    /// A dialog that came up as a click was on its way (50 to 200 ms after
    /// it first showed) took it, wherever it came down, before anyone could
    /// have taken it in. It takes one from [`READ_TIME`] after the first frame
    /// that showed it was on screen; one no click has just asked for, from
    /// [`UNASKED_READ_TIME`] after.
    #[test]
    fn a_dialog_takes_no_click_before_it_could_have_been_read() {
        use iced::mouse::Button;
        let ms = Duration::from_millis;
        let click = [press(Button::Left), release(Button::Left)];
        let state = harmless();
        let (cancel, delete) = buttons(&state);
        let t0 = iced::time::Instant::now();
        // Not the window coming back: the whole dialog settles around that,
        // for longer.
        for before in [ASKED, NO_CLICK, LONG_BEFORE, A_JOBS_END] {
            for (name, at, answer) in [
                ("the barrier", Point::new(5.0, BELOW_BAND), Message::Cancel),
                ("Cancel", cancel, Message::Cancel),
                ("Delete", delete, Message::Confirm),
            ] {
                (before.take_in)(t0);
                testing::with_system_interval(before.interval, || {
                    let mut window = testing::Steps::new(state.view(), Some(at));
                    // By the second frame the first was on screen. A click
                    // after each; one after the last may have come while it
                    // was drawn.
                    let read = ms(16) + before.read;
                    for after in [ms(0), ms(16), ms(32), read / 2, read - ms(1), read] {
                        let _ = window.step(&[frame(t0 + after)]);
                        let _ = window.step(&click);
                        let case = format!("{}, {name}, {after:?} after it showed", before.name);
                        assert_eq!(window.messages, [], "{case}");
                    }
                    let _ = window.step(&[frame(t0 + read + ms(16))]);
                    let _ = window.step(&click);
                    assert_eq!(window.messages, [answer], "{}, {name}, read", before.name);
                });
            }
        }
    }

    /// A dialog's first frames draw its card faintly. One a click asked for
    /// is waited for, and any of it is enough to begin its time; one that
    /// comes up unasked is noticed once it is clearly there.
    #[test]
    fn an_unasked_dialogs_time_to_be_read_begins_once_it_is_clearly_in() {
        use crate::ui::core::widgets::animated::testing::Frames;
        use iced::mouse::Button;
        let ms = Duration::from_millis;
        let click = [press(Button::Left), release(Button::Left)];
        let state = DialogState::new(ConfirmDialog::new("Discard unsaved changes?"));
        let (cancel, _) = buttons(&state);
        let faint = Fade {
            barrier: 1.0,
            card: SHOWN_FROM - 0.1,
        };
        let t0 = iced::time::Instant::now();
        // Its frames, 16 ms apart, clear from the seventh.
        const CLEAR: u32 = 6;
        for before in [ASKED, NO_CLICK, LONG_BEFORE] {
            (before.take_in)(t0);
            let mut window = Frames::new(iced::Size::new(1024.0, 768.0));
            window.point_at(cancel);
            // A click after each frame, handed in with the next: the first
            // that answers came after the frame before the last began.
            let answered = (0..60)
                .find(|&n| {
                    let fade = if n < CLEAR { faint } else { Fade::SHOWN };
                    let at = t0 + ms(16) * n;
                    let (_, messages) = window.frame_messages(state.view_at(fade), &click, at);
                    !messages.is_empty()
                })
                .expect("answered");
            let after = ms(16) * (answered - 2);
            let first = if before.name == ASKED.name { 0 } else { CLEAR };
            let read = ms(16) * (first + 1) + before.read;
            assert!(
                (read..read + ms(16)).contains(&after),
                "{}: {after:?} for {read:?}",
                before.name
            );
        }
    }

    /// A press of `named`, or one of its repeats while it is held.
    fn key(named: Named, repeat: bool) -> Event {
        let mut event = iced_test::simulator::press_key(keyboard::Key::Named(named), None);
        if let Event::Keyboard(keyboard::Event::KeyPressed { repeat: r, .. }) = &mut event {
            *r = repeat;
        }
        event
    }

    /// The update dialog of a release with no download for this Mac.
    fn update_dialog() -> DialogState {
        use vocara_services::self_update::SelfUpdate;
        use vocara_services::update_check_service::UpdateInfo;
        DialogState::new(UpdateDownloadDialog::new(
            UpdateInfo {
                version: "9.9.9".into(),
                url: "https://example.com/download".into(),
                notes: "Notes.".into(),
                dmg: None,
            },
            std::sync::Arc::new(SelfUpdate::unavailable("not here")),
        ))
    }

    /// What a question whose button takes Return, a prompt, then the update
    /// dialog report of `events`, the last frame before them drawn `showed`
    /// after the first, at `t0`.
    fn answers(t0: iced::time::Instant, showed: Duration, events: &[Event]) -> [Vec<Message>; 3] {
        let ms = Duration::from_millis;
        [
            DialogState::new(ConfirmDialog::new("Repair library?").harmless()),
            DialogState::new(StudioPrompt::new("Rename track").initial("Vocals")),
            update_dialog(),
        ]
        .map(|state| {
            let mut steps = vec![frame(t0), frame(t0 + ms(16))];
            steps.extend([frame(t0 + showed - ms(16)), frame(t0 + showed)]);
            steps.extend_from_slice(events);
            testing::opened_with(
                state.view(),
                state.focus(),
                &[(mouse::Cursor::Unavailable, steps)],
            )
        })
    }

    /// Long enough on screen, from the second frame, for the last frame but
    /// one to begin once it could have been read, where that takes `read`.
    fn long_enough(read: Duration) -> Duration {
        read + Duration::from_millis(32)
    }

    /// A Return that went down as a dialog came up on its own, or a second
    /// one a moment after the one that opened it, confirmed a question
    /// nobody had read. It waits as a click does; its repeats, held on, are
    /// that press's. Escape says no at once.
    #[test]
    fn a_return_before_a_dialog_could_have_been_read_confirms_nothing() {
        let (first, held) = (key(Named::Enter, false), key(Named::Enter, true));
        let none = [vec![], vec![], vec![]];
        let t0 = iced::time::Instant::now();
        for before in [ASKED, NO_CLICK, LONG_BEFORE, A_JOBS_END, BACK] {
            let name = before.name;
            let answers = |showed, events: &[Event]| {
                (before.take_in)(t0);
                testing::with_system_interval(before.interval, || answers(t0, showed, events))
            };
            let read = long_enough(before.read);
            let early = read - Duration::from_millis(1);
            let soon = answers(early, std::slice::from_ref(&first));
            assert_eq!(soon, none, "{name}");
            let soon = answers(early, &[first.clone(), held.clone()]);
            assert_eq!(soon, none, "{name}, held on");
            let confirmed = [(); 3].map(|()| vec![Message::Confirm]);
            let answered = answers(read, std::slice::from_ref(&first));
            assert_eq!(answered, confirmed, "{name}");
            let cancelled = [(); 3].map(|()| vec![Message::Cancel]);
            let escaped = answers(early, &[key(Named::Escape, false)]);
            assert_eq!(escaped, cancelled, "{name}");
        }
    }

    /// A Return held since before the dialog came up (in the field it came
    /// up over, or on the dialog before it) confirmed it, however long it
    /// had shown. Only one pressed anew does.
    #[test]
    fn a_return_held_since_before_a_dialog_came_up_confirms_nothing() {
        let (first, held) = (key(Named::Enter, false), key(Named::Enter, true));
        let (t0, read) = (iced::time::Instant::now(), long_enough(UNASKED_READ_TIME));
        let since = [held.clone(), held.clone()];
        assert_eq!(answers(t0, read, &since), [vec![], vec![], vec![]]);
        assert_eq!(
            answers(t0, read, &[held, first]),
            [(); 3].map(|()| vec![Message::Confirm]),
            "pressed anew"
        );
    }

    /// The Escape that closed one dialog, held on, closed the one it
    /// uncovered or opened too.
    #[test]
    fn a_held_escape_closes_no_dialog() {
        let (t0, read) = (iced::time::Instant::now(), long_enough(UNASKED_READ_TIME));
        let held = [key(Named::Escape, true)];
        assert_eq!(answers(t0, read, &held), [vec![], vec![], vec![]]);
    }

    /// Escape and Return are no double click's second press: a dialog
    /// that settles around a click takes them.
    #[test]
    fn a_settling_dialog_takes_escape_and_return() {
        let t0 = iced::time::Instant::now();
        for (destructive, key, answer) in [
            (true, Named::Escape, Message::Cancel),
            (false, Named::Enter, Message::Confirm),
        ] {
            let state = DialogState::new(ConfirmDialog::new("Repair?").destructive(destructive));
            let (_, confirm) = buttons(&state);
            testing::opened_by_a_click(confirm, t0);
            let mut ui = iced_test::simulator(state.view());
            ui.point_at(confirm);
            let _ = ui.simulate(testing::shown(t0));
            let _ = ui.tap_key(keyboard::Key::Named(key));
            assert_eq!(ui.into_messages().collect::<Vec<_>>(), [answer], "{key:?}");
        }
    }

    /// Nor does a run of quick clicks keep them from it, however long: it
    /// settles around each click, and takes both keys all the while.
    #[test]
    fn a_run_of_quick_clicks_leaves_a_dialog_escape_and_return() {
        let ms = Duration::from_millis;
        let t0 = iced::time::Instant::now();
        for (speed, draw, timed) in windows() {
            testing::with_system_interval(speed, || {
                for (name, answer) in [
                    (Named::Escape, Message::Cancel),
                    (Named::Enter, Message::Confirm),
                ] {
                    let state = DialogState::new(ConfirmDialog::new("Repair?").harmless());
                    let (_, confirm) = buttons(&state);
                    let mut window = live(&state, confirm, t0, true);
                    (window.draw, window.timed) = (draw, timed);
                    let case = format!("{name:?}, {speed:?}, {draw:?} a frame, timed: {timed}");
                    for n in 1..=15 {
                        assert_eq!(window.click(t0 + n * ms(200)), [], "click {n}, {case}");
                    }
                    let answered = window.send(&[key(name, false)], t0 + ms(3100));
                    assert_eq!(answered, [answer], "{case}");
                }
            });
        }
    }

    /// While it settles a press reaches nothing beneath it either, but a
    /// release goes on to whatever a press before the dialog came is held
    /// by (a slider's drag); in the title-bar band a press is still the
    /// window's.
    #[test]
    fn a_settling_dialog_keeps_its_press_from_beneath_and_lets_a_release_through() {
        use crate::ui::core::widgets::toolbar::drag_region;
        use iced::mouse::Button;
        use iced::time::Instant;
        #[derive(Debug, Clone, PartialEq)]
        enum Seen {
            Dialog(Message),
            Pressed,
            Released,
            Drag,
            Zoom,
        }
        let t0 = Instant::now();
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let window = || {
            let beneath = Wrap::<Seen, ()>::new(
                Space::new().width(Length::Fill).height(Length::Fill),
                Box::new(|_, event, _, _, shell| match event {
                    Event::Mouse(iced::mouse::Event::ButtonPressed(_)) => {
                        shell.publish(Seen::Pressed);
                    }
                    Event::Mouse(iced::mouse::Event::ButtonReleased(_)) => {
                        shell.publish(Seen::Released);
                    }
                    _ => {}
                }),
            );
            drag_region(
                stack![beneath, state.view().map(Seen::Dialog)],
                Seen::Drag,
                Seen::Zoom,
            )
        };
        // Opened by a click on the barrier.
        let on_barrier = Point::new(300.0, BELOW_BAND);
        testing::opened_by_a_click(on_barrier, t0);
        let mut ui = iced_test::simulator(window());
        ui.point_at(on_barrier);
        let _ = ui.simulate(testing::shown(t0));
        let _ = ui.simulate([press(Button::Left)]);
        let _ = ui.simulate([release(Button::Left)]);
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), [Seen::Released]);
        // By one in the band: a press there, then a pan, is the window's
        // drag.
        let in_band = Point::new(300.0, 5.0);
        testing::opened_by_a_click(in_band, t0);
        let mut ui = iced_test::simulator(window());
        ui.point_at(in_band);
        let _ = ui.simulate(testing::shown(t0));
        let _ = ui.simulate([press(Button::Left)]);
        let _ = hand_in(
            &mut ui,
            [mouse(iced::mouse::Event::CursorMoved {
                position: Point::new(340.0, 5.0),
            })],
        );
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), [Seen::Drag]);
    }

    /// G1 on a slow machine: a double click on "Delete clip" opened the
    /// dialog with its red Delete under the pointer, and a slow frame held
    /// back the second press with its release and the hand's move after
    /// them, well on and still over Delete. The batch went in with the
    /// pointer where it ended up, away from the opening click, so the press
    /// was no double click's and Delete took it: the clip went, unasked. A
    /// press is judged where it came down.
    #[test]
    fn a_second_press_batched_with_a_move_on_is_judged_where_it_came_down() {
        use crate::ui::core::widgets::animated::testing::{move_to, Frames, MS};
        use crate::ui::core::widgets::pan_zoom::testing::handled_at;
        use iced::mouse::Button;
        let state = DialogState::new(ConfirmDialog::new("Delete this clip?"));
        let delete = iced_test::simulator(state.view())
            .find("Delete")
            .expect("Delete")
            .bounds();
        // The opening click on Delete by its label, the hand then further
        // on than a double click drifts, still over it.
        let at = Point::new(delete.x - 6.0, delete.center_y());
        let on = Point::new(at.x + DRIFT_SLOP + 2.0, at.y);
        assert!(on.x < delete.x + delete.width);
        let click_and_move = [press(Button::Left), release(Button::Left), move_to(on)];
        let size = iced::Size::new(1024.0, 768.0);
        let t0 = iced::time::Instant::now();
        // The second click `after` the first, a frame after the dialog is
        // on screen.
        let second_click = |after: Duration| {
            last_press::forget();
            testing::opened_by_a_click(at, t0);
            let mut window = Frames::new(size);
            window.point_at(at);
            let _ = window.drawn(|| track(state.view()), t0, t0 + after - MS);
            let second = t0 + after;
            let (_, messages) = handled_at(second, || {
                window.frame_batch(track(state.view()), &click_and_move, second)
            });
            messages
        };
        let settling = second_click(settle() * 4 / 5);
        assert!(settling.is_empty(), "settling: {settling:?}");
        // After a pause, the same batch is a click on Delete.
        let paused = second_click(last_press::RUN_PAUSE + 100 * MS);
        assert_eq!(paused, [Message::Confirm]);
    }

    /// A clip menu's Delete clip row lies under the dialog's red Delete,
    /// and a take's or a bus's menu's Delete row under its barrier: a
    /// double click on one, 450 ms apart, deleted the clip unasked, or
    /// closed the dialog as it came, where an update and each frame took a
    /// second or so (a machine drawing on its CPU) and the dialog's first
    /// frame began 2 s after the first click. The window hands in what came
    /// while it was busy after a frame: the second press came after the
    /// dialog's first frame, or its second, before either was on screen,
    /// and past the settle that first frame had begun.
    #[test]
    fn a_dialog_takes_no_press_that_came_before_it_was_on_screen() {
        use iced::mouse::Button;
        let ms = Duration::from_millis;
        let t0 = iced::time::Instant::now();
        let state = DialogState::new(ConfirmDialog::new("Delete this clip?"));
        let (cancel, delete) = buttons(&state);
        let click = [press(Button::Left), release(Button::Left)];
        // The frames, from 2 s after the first click, a second apart.
        let frames = [2000, 3000, 4000, 5000].map(|at| t0 + ms(at));
        // The menu's row, under the dialog's Delete or its barrier.
        for (name, row, answer) in [
            ("Delete", delete + Vector::new(0.0, 1.0), Message::Confirm),
            ("the barrier", Point::new(500.0, 650.0), Message::Cancel),
        ] {
            let opened = |ui: &mut iced_test::Simulator<'_, Message>| {
                last_press::forget();
                testing::pressed(row, t0);
                testing::released(t0 + ms(60));
                ui.point_at(row);
            };
            let frame_at = |ui: &mut iced_test::Simulator<'_, Message>, at| {
                let _ = ui.simulate([frame(at)]);
            };
            for interval in [80, 250, 450, 1000, 1500].map(ms) {
                // Handed in as it came, before the first frame; after it
                // (taken off the queue as it began); after the second (had
                // it come as the first was drawn); or after the third (had
                // it come as the second was, the first just on screen).
                let came = [t0 + interval, frames[1], frames[2], frames[3]];
                for (handed_in, when) in came.iter().enumerate() {
                    let mut ui = iced_test::simulator(track(state.view()));
                    opened(&mut ui);
                    for (n, at) in frames.into_iter().enumerate() {
                        if n == handed_in {
                            testing::pressed(row, *when - ms(1));
                            testing::released(*when - ms(1));
                            let _ = ui.simulate(click.clone());
                        }
                        frame_at(&mut ui, at);
                    }
                    let messages = ui.into_messages().collect::<Vec<_>>();
                    let case = format!("{name}, {interval:?}, before frame {handed_in}");
                    assert_eq!(messages, [], "{case}");
                }
            }
            // From its fourth frame it had been on screen for a second when
            // a press came: one away from that click is taken, and one there
            // once it has settled (as it had then).
            for (at, answer) in [(cancel, Message::Cancel), (row, answer)] {
                let mut ui = iced_test::simulator(track(state.view()));
                opened(&mut ui);
                for at in frames {
                    frame_at(&mut ui, at);
                }
                ui.point_at(at);
                let _ = ui.simulate(click.clone());
                let messages = ui.into_messages().collect::<Vec<_>>();
                assert_eq!(messages, [answer], "{name}, then {at:?}");
            }
        }
    }

    /// A press in the title-bar band before the dialog was on screen moved
    /// the window, whose drag took its release: the dialog waited on that
    /// release, took the next click's for it, and the button that click
    /// pressed stayed down, doing nothing.
    #[test]
    fn a_window_drag_before_a_dialog_is_on_screen_leaves_the_next_click_whole() {
        use crate::ui::core::widgets::toolbar::drag_region;
        use iced::mouse::Button;
        #[derive(Debug, Clone, PartialEq)]
        enum Seen {
            Dialog(Message),
            Drag,
            Zoom,
        }
        let t0 = iced::time::Instant::now();
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let (cancel, _) = buttons(&state);
        // No click opened it.
        testing::opened_by_a_click(Point::ORIGIN, t0 - 10 * settle());
        let mut ui = iced_test::simulator(drag_region(
            state.view().map(Seen::Dialog),
            Seen::Drag,
            Seen::Zoom,
        ));
        let [first, second, third, fourth] = testing::shown(t0);
        let _ = ui.simulate([first]);
        // Pressed in the band and dragged: the window moves, and the
        // system keeps the release.
        let in_band = Point::new(300.0, 5.0);
        ui.point_at(in_band);
        testing::pressed(in_band, t0 + Duration::from_millis(5));
        let _ = ui.simulate([press(Button::Left)]);
        let _ = hand_in(
            &mut ui,
            [mouse(iced::mouse::Event::CursorMoved {
                position: Point::new(340.0, 5.0),
            })],
        );
        let _ = ui.simulate([second, third, fourth]);
        ui.point_at(cancel);
        let _ = ui.simulate([press(Button::Left), release(Button::Left)]);
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            [Seen::Drag, Seen::Dialog(Message::Cancel)]
        );
    }

    /// Before it was on screen the dialog gave what is in it the pointer:
    /// the button under it showed its hover under the arrow.
    #[test]
    fn nothing_in_a_dialog_shows_a_hover_before_it_is_on_screen() {
        use crate::ui::core::widgets::animated::testing::{near, Frames};
        use crate::ui::core::widgets::controls::dialog_button_colors;
        use iced::widget::button;
        let t0 = iced::time::Instant::now();
        let state = DialogState::new(ConfirmDialog::new("Delete?"));
        let (_, delete) = buttons(&state);
        let label = iced_test::simulator(state.view())
            .find("Delete")
            .expect("Delete")
            .bounds();
        let fill = Point::new(label.x - 6.0, delete.y);
        let fill_of = |status| {
            dialog_button_colors(DialogButton::Destructive, status)
                .0
                .expect("filled")
        };
        // No click opened it.
        last_press::forget();
        testing::opened_by_a_click(Point::ORIGIN, t0 - 10 * settle());
        let mut window = Frames::new(iced::Size::new(1024.0, 768.0));
        window.point_at(delete);
        for (n, at) in testing::first_frames(t0).into_iter().enumerate() {
            window.frame(track(state.view()), &[], at);
            let hover = if n < 3 {
                button::Status::Active
            } else {
                button::Status::Hovered
            };
            let shown = window.pixel(fill);
            assert!(near(shown, fill_of(hover)), "frame {n}: {shown:?}");
        }
    }

    /// "X" typed.
    fn typed_x() -> Event {
        iced_test::simulator::press_key(keyboard::Key::Character("X".into()), Some("X".into()))
    }

    /// A click in the title-bar band over a prompt moved the window, and
    /// took the keyboard from the prompt's field: the card had the press
    /// first, and a field lets go of the keyboard at a press outside it.
    /// What was typed next went nowhere. The press is the window's alone.
    #[test]
    fn a_press_in_the_title_bar_band_moves_the_window_and_leaves_a_prompts_field_its_keyboard() {
        use crate::ui::core::widgets::toolbar::drag_region;
        use iced::mouse::{Button, Cursor, Event as Mouse};
        #[derive(Debug, Clone, PartialEq)]
        enum Seen {
            Dialog(Message),
            Drag,
            Zoom,
        }
        let in_band = Point::new(300.0, 5.0);
        let moved = Point::new(340.0, 5.0);
        for dialog in [
            Dialog::from(StudioPrompt::new("Rename practice").initial("Practice 1")),
            NewTechniqueDialog::new().into(),
            RenameExampleDialog::new("Take 1").into(),
        ] {
            let state = DialogState::new(dialog);
            let window = drag_region(state.view().map(Seen::Dialog), Seen::Drag, Seen::Zoom);
            let seen = testing::opened_with(
                window,
                state.focus(),
                &[
                    (Cursor::Available(in_band), vec![press(Button::Left)]),
                    (
                        Cursor::Available(moved),
                        vec![
                            mouse(Mouse::CursorMoved { position: moved }),
                            release(Button::Left),
                        ],
                    ),
                    (Cursor::Unavailable, vec![typed_x()]),
                ],
            );
            assert!(
                matches!(
                    seen.as_slice(),
                    [Seen::Drag, Seen::Dialog(Message::Input(text))] if text.ends_with('X')
                ),
                "{seen:?}"
            );
        }
    }

    /// A double click on the library's +, in the title-bar band, whose New
    /// technique prompt first drew 1.2 s after the first click: the second
    /// click, handled after that frame, took the keyboard from the prompt's
    /// field, and what was typed next went nowhere.
    #[test]
    fn a_double_click_on_an_opener_in_the_band_leaves_its_prompts_field_the_keyboard() {
        use iced::mouse::{Button, Cursor};
        let t0 = iced::time::Instant::now();
        let plus = Point::new(1000.0, 5.0);
        let state = DialogState::new(NewTechniqueDialog::new());
        testing::opened_by_a_click(plus, t0);
        let messages = testing::opened_with(
            state.view(),
            state.focus(),
            &[
                (
                    Cursor::Unavailable,
                    testing::shown(t0 + Duration::from_millis(1200)).to_vec(),
                ),
                (
                    Cursor::Available(plus),
                    vec![press(Button::Left), release(Button::Left)],
                ),
                (Cursor::Unavailable, vec![typed_x()]),
            ],
        );
        assert_eq!(messages, [Message::Input("X".into())]);
    }

    #[test]
    fn a_press_on_the_card_released_on_the_barrier_is_no_tap() {
        let mut state = DialogState::new(ConfirmDialog::new("Delete?").body("Body"));
        let messages = run(&mut state, |ui| {
            let body = ui.find("Body").expect("body shown").bounds();
            ui.point_at(body.center());
            let _ = ui.simulate([press(iced::mouse::Button::Left)]);
            ui.point_at(Point::new(5.0, BELOW_BAND));
            let _ = ui.simulate([release(iced::mouse::Button::Left)]);
        });
        assert!(messages.is_empty(), "{messages:?}");
    }

    #[test]
    fn a_tap_on_the_card_is_not_a_barrier_tap() {
        let mut state = DialogState::new(ConfirmDialog::new("Delete?").body("Body"));
        let messages = run(&mut state, |ui| {
            ui.click("Body").expect("body shown");
        });
        assert!(messages.is_empty());
    }

    #[test]
    fn the_prompt_returns_the_trimmed_text_or_nothing() {
        let mut state = DialogState::new(
            StudioPrompt::new("New practice")
                .label("Name")
                .initial("  Song  "),
        );
        assert!(state.update(Message::Input("  My song ".into())).is_none());
        assert_eq!(
            state.update(Message::Confirm),
            Some(DialogResult::Text(Some("My song".into())))
        );
        // A blank field confirms nothing: the dialog stays open. Nor does
        // one of characters that show nothing.
        for blank in ["   ", "\u{200B}", " \u{FE0F}\u{2060} "] {
            let mut state = DialogState::new(StudioPrompt::new("New practice"));
            state.update(Message::Input(blank.into()));
            assert_eq!(state.step(Message::Confirm), DialogStep::Stay, "{blank:?}");
        }
        let mut state = DialogState::new(StudioPrompt::new("New practice").initial("x"));
        assert_eq!(
            state.update(Message::Cancel),
            Some(DialogResult::Text(None))
        );
    }

    /// Cut at its end, a title with a long name lost the name's number, its
    /// closing quote and the "?", and a marker's removal its time.
    #[test]
    fn a_long_name_is_cut_inside_a_titles_quotes_and_the_question_stays_whole() {
        use iced_test::selector::Candidate;

        crate::ui::core::widgets::studio_text::testing::load_fonts();
        let words = "Verse two, third pass, with the harmony line, the ad-libs, the breath \
                     before the bridge and the held note, take 12";
        let word = "Verse".repeat(30);
        let characters = "\u{60c5}\u{6b4c}".repeat(60);
        for (before, name, after) in [
            ("Delete ", words, "?"),
            ("Remove ", words, " from 0:12 to 1:15?"),
            ("Delete ", word.as_str(), "?"),
            ("Delete ", characters.as_str(), "?"),
        ] {
            let title = format!("{before}\u{201c}{name}\u{201d}{after}");
            let state = DialogState::new(ConfirmDialog::new(title.as_str()));
            let mut ui = iced_test::simulator(state.view());
            // Found by its full text, as a Flutter finder reads
            // `Text.data`: two lines (13 px on an 18 px line, a pixel or so
            // more where a line has another script's font).
            let full = ui.find(title.as_str()).expect("the title").bounds();
            assert!((36.0..45.0).contains(&full.height), "{full:?}");
            let shown = ui
                .find(|candidate: Candidate<'_>| match candidate {
                    Candidate::Text { content, .. } if content.contains('\u{2026}') => {
                        Some(content.to_string())
                    }
                    _ => None,
                })
                .expect("the cut title");
            let (head, tail) = shown.split_once('\u{2026}').expect("cut once");
            let opening = format!(
                "{before}\u{201c}{}",
                &name[..name.char_indices().nth(5).unwrap().0]
            );
            assert!(head.starts_with(&opening), "{shown}");
            assert!(tail.ends_with(&format!("\u{201d}{after}")), "{shown}");
            assert!(title.starts_with(head) && title.ends_with(tail), "{shown}");
            if name == words {
                assert!(
                    tail.ends_with(&format!("take 12\u{201d}{after}")),
                    "{shown}"
                );
            }
            // Both lines are used: more of the name than one would hold.
            assert!(shown.len() > title.len() / 3, "{shown}");
        }
        // A name that fits shows whole, on one line.
        let state = DialogState::new(ConfirmDialog::new("Delete \u{201c}Verse\u{201d}?"));
        let mut ui = iced_test::simulator(state.view());
        let short = ui.find("Delete \u{201c}Verse\u{201d}?").expect("the title");
        assert!((short.bounds().height - 18.0).abs() < 0.01, "{short:?}");
    }

    #[test]
    fn the_prompt_shows_its_label_in_sentence_case_and_its_buttons() {
        let mut state = DialogState::new(
            StudioPrompt::new("New practice")
                .label("Name")
                .hint("Song title"),
        );
        state.update(Message::Input("Song".into()));
        let messages = run(&mut state, |ui| {
            assert!(ui.find("Name").is_ok());
            assert!(ui.find("NAME").is_err());
            assert!(ui.find("New practice").is_ok());
            ui.click("Create").expect("confirm button");
        });
        assert_eq!(messages, vec![Message::Confirm]);
    }

    #[test]
    fn the_prompt_card_and_its_field_sit_inside_their_borders() {
        // A 400-wide card centred in the 1024-wide window, 20 inside its
        // inset outline; the field draws its own 28 px well across it: a
        // 16 px line and 6 above and below.
        let state = DialogState::new(StudioPrompt::new("Rename").hint("Song title"));
        let mut ui = iced_test::simulator(state.view());
        let title = ui.find("Rename").expect("the title").bounds();
        let field = ui.find("Song title").expect("the field").bounds();
        let card_left = (1024.0 - CARD_WIDTH) / 2.0;
        assert_eq!(title.x, card_left + CARD_PADDING, "{title:?}");
        assert_eq!(field.x, card_left + CARD_PADDING, "{field:?}");
        assert_eq!(field.width, CARD_WIDTH - 2.0 * CARD_PADDING, "{field:?}");
        assert_eq!(field.height, theme::FIELD_HEIGHT, "{field:?}");
        // The title (an 18 px line), then 14.
        assert_eq!(field.y - title.y, 18.0 + 14.0, "{field:?}");
    }

    #[test]
    fn typing_and_enter_in_the_prompt_submit_it() {
        let mut state = DialogState::new(StudioPrompt::new("Rename").initial("Old"));
        let messages = run(&mut state, |ui| {
            ui.click("Old").expect("field shows the initial text");
            let _ = ui.tap_key(keyboard::Key::Named(Named::End));
            let _ = ui.typewrite("!");
            let _ = ui.tap_key(keyboard::Key::Named(Named::Enter));
            let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
        });
        assert_eq!(
            messages,
            vec![
                Message::Input("Old!".into()),
                Message::Confirm,
                Message::Cancel
            ]
        );
    }

    /// An empty prompt keeps its confirm button disabled and takes no
    /// Return: closed, it would have named nothing and said nothing.
    #[test]
    fn an_empty_prompt_cannot_be_confirmed() {
        let mut state = DialogState::new(StudioPrompt::new("Rename").initial("Old"));
        state.update(Message::Input("  ".into()));
        let messages = run(&mut state, |ui| {
            ui.click("Create").expect("the confirm button");
            ui.click("  ").expect("the field");
            let _ = ui.tap_key(keyboard::Key::Named(Named::Enter));
        });
        // The button sent nothing; Return in the field did, and it stays.
        assert_eq!(messages, vec![Message::Confirm]);
        assert_eq!(state.step(Message::Confirm), DialogStep::Stay);
        // With a name, the button takes the click.
        state.update(Message::Input("New".into()));
        let messages = run(&mut state, |ui| {
            ui.click("Create").expect("the confirm button");
        });
        assert_eq!(messages, vec![Message::Confirm]);
    }

    /// A name another already has (case and spaces aside) keeps the
    /// confirm button disabled and Return idle, and says why under the
    /// field: two interpretations named alike could not be told apart in
    /// their menu.
    #[test]
    fn a_prompt_refuses_a_taken_name_and_says_why_under_the_field() {
        let why = "An interpretation named \u{201c}Belted\u{201d} already exists.";
        let mut state = DialogState::new(
            StudioPrompt::new("Rename interpretation")
                .confirm_label("Rename")
                .initial("Soft")
                .taken([("Belted".to_string(), why.to_string())]),
        );
        let messages = run(&mut state, |ui| {
            assert!(ui.find(why).is_err(), "nothing to say yet");
        });
        assert!(messages.is_empty());
        state.update(Message::Input("  belted ".into()));
        let messages = run(&mut state, |ui| {
            let field = ui.find("  belted ").expect("the field").bounds();
            let reason = ui.find(why).expect("the reason").bounds();
            assert!(reason.y >= field.y + field.height, "under the field");
            ui.click("Rename").expect("the confirm button");
        });
        assert!(messages.is_empty(), "the button sent nothing: {messages:?}");
        assert_eq!(state.step(Message::Confirm), DialogStep::Stay);
        state.update(Message::Input("Belted 2".into()));
        assert_eq!(
            state.update(Message::Confirm),
            Some(DialogResult::Text(Some("Belted 2".into())))
        );
    }

    /// The refusal's line came and went under the field, and the card,
    /// centred, moved the field some 11 px each time as a name was typed.
    #[test]
    fn a_refused_name_moves_nothing_in_the_prompt() {
        let long = "A name far too long to stand on the one line under the field";
        let mut state = DialogState::new(
            StudioPrompt::new("Rename bus")
                .label("Bus name")
                .confirm_label("Rename")
                .taken(["Verb", long].map(|name| {
                    let why = format!("A bus named \u{201c}{name}\u{201d} already exists.");
                    (name.to_string(), why)
                })),
        );
        let mut places = |typed: &str| {
            state.update(Message::Input(typed.into()));
            let mut at = Vec::new();
            run(&mut state, |ui| {
                at = ["Rename bus", "Bus name", typed, "Rename"]
                    .map(|text| ui.find(text).expect(text).bounds().y)
                    .to_vec();
            });
            at
        };
        let free = places("Verb 2");
        assert_eq!(places("Verb"), free, "refused");
        assert_eq!(places(long), free, "refused, its reason cut to one line");
    }

    /// A prompt opened with a name in its field selects it, as a macOS
    /// rename sheet does: typing replaces it ("Interpretation 2X" before).
    #[test]
    fn a_prompt_opens_with_its_text_selected_so_typing_replaces_it() {
        let state = DialogState::new(
            StudioPrompt::new("Rename interpretation").initial("Interpretation 2"),
        );
        let typed =
            iced_test::simulator::press_key(keyboard::Key::Character("X".into()), Some("X".into()));
        let messages = testing::opened(state.view(), state.focus(), &[typed]);
        assert_eq!(messages, vec![Message::Input("X".into())]);
    }

    #[test]
    fn the_update_dialog_opens_the_browser_and_stays_and_closes_with_nothing() {
        // A release from before the self-update (no image): its page.
        let mut state = update_dialog();
        let messages = run(&mut state, |ui| {
            assert!(ui.find("Vocara 9.9.9 is available").is_ok());
            ui.click("Open download page").expect("the open button");
            ui.click("Later").expect("the later button");
        });
        assert_eq!(messages, vec![Message::Confirm, Message::Cancel]);
        assert_eq!(
            state.step(Message::Confirm),
            DialogStep::OpenUrl("https://example.com/download".into())
        );
        // The URL is read-only.
        assert_eq!(state.step(Message::Input("x".into())), DialogStep::Stay);
        assert_eq!(
            state.step(Message::Cancel),
            DialogStep::Closed(DialogResult::Closed)
        );
        assert!(!DialogResult::Closed.confirmed());
        assert_eq!(DialogResult::Closed.text(), None);
    }

    #[test]
    fn the_new_technique_dialog_waits_for_a_name() {
        let mut state = DialogState::new(NewTechniqueDialog::new());
        let messages = run(&mut state, |ui| {
            assert!(ui.find("New technique").is_ok());
            ui.click("Cancel").expect("the cancel button");
        });
        assert_eq!(messages, vec![Message::Cancel]);
        assert_eq!(state.step(Message::Input("   ".into())), DialogStep::Stay);
        assert_eq!(state.step(Message::Confirm), DialogStep::Stay, "blank");
        state.step(Message::Input(" Twang ".into()));
        assert_eq!(
            state.update(Message::Confirm),
            Some(DialogResult::Text(Some("Twang".into())))
        );
        assert_eq!(
            DialogState::new(NewTechniqueDialog::new()).update(Message::Cancel),
            Some(DialogResult::Text(None))
        );
    }
}
