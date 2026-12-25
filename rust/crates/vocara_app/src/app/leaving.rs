//! Leaving over text typed and not saved yet, or over a backing still being
//! extracted: the question asked first.
//!
//! Every way out that loses what a page holds ([`Screen::unsaved`]) passes
//! one of two places: a navigation that drops pages (`navigate`: a Back, a
//! page replaced; a page only covered keeps its text), and the quit guard
//! (`App::quit`: the window's close button, Cmd+Q, the app menu, the Dock).
//! Each asks here ([`Leaving`]) before it goes on: Discard carries it out,
//! "Keep editing" drops it and shows the editor. An update's relaunch asks
//! before it installs, while it can still be called off
//! ([`vocara_services::self_update::SelfUpdate::waits_for_edits`]).
//!
//! One question is up at a time, and what it stands for is answered once:
//! a second close click changes nothing, and a quit over a Back's question
//! (or over the editor's own, from its Cancel) takes its place.
//!
//! [`Screen::unsaved`]: crate::ui::Screen::unsaved

use crate::router::Navigation;
use crate::ui::core::widgets::confirm_dialog::{ConfirmDialog, Dialog};
use crate::ui::song_practice_detail::widgets::note_editor::DISCARD_NEW_TITLE;
use crate::ui::technique_library::widgets::technique_detail_screen::DISCARD_TITLE;
use crate::ui::Unsaved;
use crate::util::english::and_list;

/// What waits for the answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Leaving {
    /// A navigation that drops the page (or pages) holding the text.
    Page(Navigation),
    /// The app's quit.
    Quit,
    /// The relaunch a downloaded update ends with.
    Relaunch,
    /// The end of a quit that could not save everything
    /// ([`unfinished`]).
    Unfinished,
}

/// The question over what is `unsaved` (something): its own when it is one
/// alone, else one naming every editor's text and the work that would stop. A
/// relaunch says that it is one: it asks by itself, some time after "Update
/// now" was pressed.
pub(super) fn question(mut unsaved: Vec<Unsaved>, leaving: &Leaving) -> ConfirmDialog {
    let relaunch = *leaving == Leaving::Relaunch;
    if unsaved.len() == 1 && !relaunch {
        return unsaved.remove(0).question;
    }
    let mut said: Vec<String> = Vec::new();
    if relaunch {
        said.push("Vocara relaunches to install the update.".into());
    }
    let edited: Vec<&str> = unsaved.iter().filter_map(|u| u.what).collect();
    if !edited.is_empty() {
        let edits = and_list(&edited);
        said.push(format!("Your edits to {edits} have not been saved yet."));
        // "This" would be the update, or the work named after it.
        said.push(if relaunch || edited.len() < unsaved.len() {
            "Discarding them cannot be undone.".into()
        } else {
            "This cannot be undone.".into()
        });
    }
    let mut work = unsaved.into_iter().filter(|u| u.what.is_none());
    let mut asked = work.next().map(|u| u.question);
    said.extend(asked.as_mut().and_then(|q| q.body.take()));
    said.extend(work.filter_map(|u| u.question.body));
    match asked {
        // Nothing but the work.
        Some(question) if edited.is_empty() => question,
        _ => ConfirmDialog::new(DISCARD_TITLE)
            .confirm_label("Discard")
            .cancel_label("Keep editing"),
    }
    .body(said.join(" "))
}

/// What a quit asks before the app exits without everything saved: what
/// `failed`, as its page said it, and whether more is `still_saving` past the
/// quit's wait. Once the app is gone nothing would say so, and until then the
/// user can stay and make it good.
pub(super) fn unfinished(failed: &[String], still_saving: bool) -> ConfirmDialog {
    let mut said: Vec<&str> = Vec::new();
    for text in failed {
        if !said.contains(&text.as_str()) {
            said.push(text);
        }
    }
    let title = if still_saving {
        said.push(
            "Vocara is still saving or importing. It quits by itself once that is done. \
             If you quit now, what is not saved yet may be lost.",
        );
        "Quit before everything is saved?"
    } else {
        "Quit without saving everything?"
    };
    ConfirmDialog::new(title)
        .body(said.join("\n"))
        .confirm_label("Quit anyway")
        .cancel_label("Don\u{2019}t quit")
}

/// Whether `dialog` is an editor's own question over its unsaved text (its
/// Cancel, or Escape).
pub(super) fn is_an_editors_question(dialog: &Dialog) -> bool {
    matches!(dialog, Dialog::Confirm(d) if d.title == DISCARD_TITLE || d.title == DISCARD_NEW_TITLE)
}
