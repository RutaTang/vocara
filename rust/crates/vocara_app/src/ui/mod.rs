//! The user interface: the shared layer (`core`), the screens, and the
//! contract every screen implements so the app can host it.
//!
//! # How a screen plugs in
//!
//! A screen lives in `ui::<screen>` and is a type implementing [`Screen`]:
//!
//! - its own `Message` enum (what its widgets and tasks report);
//! - a constructor `new(<route params>, &Services) -> (Self, Task<Message>)`
//!   the app calls when its route is pushed or gone to (the Dart route
//!   builder that created the screen's view model);
//! - [`Screen::update`], which handles a message and returns an [`Update`]:
//!   the tasks to run (service calls on a blocking thread, see
//!   `util::blocking`), where to navigate, and a dialog to show;
//! - [`Screen::view`], [`Screen::overlay`] (a full-window layer, as a route
//!   on the root navigator), [`Screen::subscription`] (keyboard, ticks: skip
//!   events a widget captured), [`Screen::returned`] (a page this one pushed
//!   was popped: Dart's `await context.push(...)` completing) and
//!   [`Screen::dispose`] (the page left the stack);
//! - [`Screen::unsaved`] and [`Screen::keep_editing`], for a page with an
//!   editor: the text the app asks about before anything drops the page (a
//!   Back, a quit: `app::leaving`), so no page guards its own way out;
//! - [`Screen::take_snack_bars`], for a page that shows snack bars: it draws
//!   them itself while it is on top, and hands them to the app when it stops
//!   being on top, as Dart's app-wide `ScaffoldMessenger` kept them up over
//!   whatever page came next.
//!
//! The view model (`view_model.rs`) holds the Dart view model's state and
//! logic with no iced types; its async work comes back as `Effect` values the
//! screen's `update` turns into tasks, and their results come back as the
//! screen's messages. The app tags every message with the page it belongs
//! to, so a late result for a page that is gone never arrives, and one for a
//! page under another still does — Dart's `_disposed` / generation guards
//! keep their meaning.

#[cfg(test)]
mod at_rest;
pub mod core;
#[cfg(test)]
mod gpu;
pub mod home;
#[cfg(test)]
mod random_pages;
#[cfg(test)]
mod redrawn;
#[cfg(test)]
mod right_to_left;
pub mod settings;
pub mod snack;
pub mod song_practice_detail;
pub mod technique_library;

use std::time::Duration;

use iced::futures::{stream, Stream, StreamExt};
use iced::{Element, Subscription, Task};

use crate::router::{Navigation, Route};
use crate::services::Services;
use crate::ui::core::widgets::confirm_dialog::{ConfirmDialog, Dialog, DialogResult};
pub use crate::ui::snack::{SnackBar, SnackLook};

/// A screen the app can host (see the module docs).
pub trait Screen {
    type Message: std::fmt::Debug + Clone + Send + 'static;

    /// Handles one of the screen's messages.
    fn update(&mut self, message: Self::Message, services: &Services) -> Update<Self::Message>;

    /// The page's content, its unified toolbar (`widgets::toolbar`) at its top.
    fn view(&self) -> Element<'_, Self::Message>;

    /// What the page shows over the whole window — above the window drag
    /// bar, every page and the app's snack bar, under the dialogs — while
    /// it is on top, if anything: a route a widget of the page pushed on
    /// the root navigator (the video controls' fullscreen). It takes the
    /// input it covers.
    fn overlay(&self) -> Option<Element<'_, Self::Message>> {
        None
    }

    /// What the screen listens to; `on_top` is false while another page
    /// covers it (its timers may run on; its keys should not).
    fn subscription(&self, _on_top: bool) -> Subscription<Self::Message> {
        Subscription::none()
    }

    /// A page this one pushed was popped (go_router completed the push).
    fn returned(&mut self, _services: &Services) -> Update<Self::Message> {
        Update::none()
    }

    /// Whether anything plays on the page, or is recorded: work that can wait
    /// does (see `FinishedAnalyses::set_sounding`).
    fn sounds(&self) -> bool {
        false
    }

    /// The text typed on the page and neither saved nor being saved, and
    /// the long work it does, which go with the page: asked about before
    /// anything drops it (a Back, a quit). Empty when there is nothing to
    /// lose.
    fn unsaved(&self) -> Vec<Unsaved> {
        Vec::new()
    }

    /// "Keep editing" answered the question over [`Self::unsaved`]: the page
    /// shows the editor holding the text, which takes the keyboard (the
    /// dialog, and the press that asked, took it).
    fn keep_editing(&mut self, _services: &Services) -> Update<Self::Message> {
        Update::none()
    }

    /// "Discard" answered it for a quit: the page drops whatever of it the
    /// quit would save by itself, and stops its work. The rest goes with the
    /// app.
    fn discard_unsaved(&mut self, _services: &Services) -> Update<Self::Message> {
        Update::none()
    }

    /// The app is quitting, and nothing leaves the stack for that: the page
    /// saves what the user has set and not let go of yet (a fader still held),
    /// whose release may never come.
    fn before_quit(&mut self, _services: &Services) -> Update<Self::Message> {
        Update::none()
    }

    /// The page left the stack (popped, or dropped by a go): its work and its
    /// sound stop. What it shows stays, for it is drawn until it has slid
    /// out ([`Self::let_go`]).
    fn dispose(&mut self, _services: &Services) {}

    /// The page, disposed, is drawn no more: its transition has ended. What
    /// only its picture needed goes (its cached analyses, its images, its
    /// players), whatever it still waits for.
    fn let_go(&mut self) {}

    /// Hands the app the page's snack bars — the one showing, with the time
    /// it has left, then the ones waiting their turn — and stops showing
    /// them. The app asks when the page stops being on top (covered, popped,
    /// dropped), and when it toasts while the app shows one already: Dart's
    /// `ScaffoldMessenger` sat above the pages, so a snack bar stayed up over
    /// whichever page came next until its time ran out.
    fn take_snack_bars(&mut self) -> Vec<SnackBar> {
        Vec::new()
    }
}

/// Text typed in one of a page's editors and not saved yet, or long work the
/// page does ([`Screen::unsaved`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Unsaved {
    /// What it edits, as "Your edits to … have not been saved yet" names it;
    /// `None` for work, which its question's body tells of.
    pub what: Option<&'static str>,
    /// The question over it alone, as the editor's own Cancel asks it:
    /// "Discard" or "Keep editing".
    pub question: ConfirmDialog,
}

/// A one-shot timer as a subscription's stream: `message` once `delay` is
/// up, then nothing (a snack bar's time).
pub fn one_shot<M: Send + 'static>(delay: Duration, message: M) -> impl Stream<Item = M> {
    stream::once(async move {
        tokio::time::sleep(delay).await;
        message
    })
    .chain(stream::pending())
}

/// A dialog a screen asks the app to show, and how its result comes back.
pub struct DialogRequest<M> {
    pub dialog: Dialog,
    pub on_result: Box<dyn FnOnce(DialogResult) -> M + Send>,
}

/// What a screen's [`Screen::update`] hands back to the app.
pub struct Update<M> {
    /// Work to run; its messages come back to the same page.
    pub task: Task<M>,
    /// Where to go, if anywhere.
    pub navigation: Option<Navigation>,
    /// A studio dialog to show over the window (`showConfirmDialog` /
    /// `showStudioPrompt`); its result comes back as `on_result(result)`.
    pub dialog: Option<DialogRequest<M>>,
    /// Work of the user's that was lost, or part of it, as the page says it.
    /// The page shows it too while it is open; the app does once it is
    /// closed, where nothing of the page is seen, and before it quits.
    pub failed: Vec<String>,
}

impl<M> Update<M> {
    /// Nothing to do.
    pub fn none() -> Self {
        Self {
            task: Task::none(),
            navigation: None,
            dialog: None,
            failed: Vec::new(),
        }
    }

    /// Run `task`.
    pub fn task(task: Task<M>) -> Self {
        Self {
            task,
            ..Self::none()
        }
    }

    /// Navigate.
    pub fn navigate(navigation: Navigation) -> Self {
        Self {
            navigation: Some(navigation),
            ..Self::none()
        }
    }

    /// `context.push(route)`.
    pub fn push(route: Route) -> Self {
        Self::navigate(Navigation::Push(route))
    }

    /// `popOrGo(context, fallback)`.
    pub fn pop_or_go(fallback: Route) -> Self {
        Self::navigate(Navigation::PopOrGo(fallback))
    }

    /// Show `dialog`; `on_result` turns how it closed into a message.
    pub fn dialog(
        dialog: impl Into<Dialog>,
        on_result: impl FnOnce(DialogResult) -> M + Send + 'static,
    ) -> Self {
        Self {
            dialog: Some(DialogRequest {
                dialog: dialog.into(),
                on_result: Box::new(on_result),
            }),
            ..Self::none()
        }
    }

    /// Also run `task`.
    pub fn and_task(mut self, task: Task<M>) -> Self
    where
        M: Send + 'static,
    {
        self.task = Task::batch([self.task, task]);
        self
    }

    /// Also navigate.
    pub fn and_navigate(mut self, navigation: Navigation) -> Self {
        self.navigation = Some(navigation);
        self
    }
}

impl<M> From<Task<M>> for Update<M> {
    fn from(task: Task<M>) -> Self {
        Update::task(task)
    }
}
