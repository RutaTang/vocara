//! What is said where the library can't be written to: at launch, and with
//! what couldn't be saved.

use vocara_store::error::Unwritable;

use super::confirm_dialog::ConfirmDialog;
use super::fatal_open_screen::REVEAL_LIBRARY;

/// The notice at launch over a library that opened and can't be changed.
pub fn unwritable_notice(why: Unwritable) -> ConfirmDialog {
    ConfirmDialog::new("Vocara can\u{2019}t save anything")
        .body(format!(
            "{} You can look at and listen to what is in your library, but nothing you change or \
             record can be saved. {}, then quit and reopen Vocara.",
            reason(why),
            remedy(why)
        ))
        .confirm_label(REVEAL_LIBRARY)
        .cancel_label("Close")
        .harmless()
}

/// Why, as one sentence.
pub fn reason(why: Unwritable) -> &'static str {
    match why {
        Unwritable::ReadOnly => "Vocara isn\u{2019}t allowed to write to its library folder.",
        Unwritable::NoRoom => "The disk is full.",
    }
}

/// What helps, for a sentence to go on after.
pub fn remedy(why: Unwritable) -> &'static str {
    match why {
        Unwritable::ReadOnly => {
            "Check the permissions of the library folder and of the disk it is on"
        }
        Unwritable::NoRoom => "Make some room on the disk",
    }
}
