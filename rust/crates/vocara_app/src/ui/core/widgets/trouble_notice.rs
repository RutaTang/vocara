//! What is said where something is wrong with the library: at launch, and with
//! what couldn't be saved.

use std::io::{self, ErrorKind};
use std::path::Path;

use vocara_services::persistence::LibraryTrouble;
use vocara_store::error::Unwritable;

use super::confirm_dialog::ConfirmDialog;
use super::fatal_open_screen::REVEAL_LIBRARY;
use crate::ui::home::widgets::update_notice::human_size;
use crate::ui::settings::repair_words::{first_few, mended_words, TO_GO_BACK};

/// Whether what ends [trouble] is "Repair library", in Settings.
pub fn repair_ends(trouble: &LibraryTrouble) -> bool {
    match trouble {
        LibraryTrouble::Changed(_) | LibraryTrouble::Held | LibraryTrouble::WasDamaged(_) => true,
        LibraryTrouble::Unwritable(_)
        | LibraryTrouble::Damaged
        | LibraryTrouble::NoRoomToMend { .. }
        | LibraryTrouble::InUse => false,
    }
}

/// The way there.
pub const OPEN_SETTINGS: &str = "Open Settings";

/// The notice at launch over the library in [folder], which opened with
/// [trouble]. What it advises is its confirm button: Settings, where
/// [`repair_ends`] it, or the folder.
pub fn trouble_notice(trouble: &LibraryTrouble, folder: &Path) -> ConfirmDialog {
    let (title, body) = match trouble {
        LibraryTrouble::Unwritable(why) => (
            "Vocara can\u{2019}t save anything",
            format!(
                "{} You can look at and listen to what is in your library, but nothing you \
                 change or record can be saved. {}, then quit and reopen Vocara.",
                reason(*why),
                remedy(*why)
            ),
        ),
        LibraryTrouble::Damaged => (
            "Part of your library can\u{2019}t be read",
            "Songs, takes or changes may be missing from what you see. Make a copy of the library \
             folder, then restore the folder from a backup, such as Time Machine. Until then, \
             Vocara deletes none of its audio files."
                .to_string(),
        ),
        LibraryTrouble::NoRoomToMend { bytes, why } => (
            "Your library is damaged",
            format!(
                "Vocara can mend it, but needs {} of free space for that, for a copy of the \
                 library first. {} {}, then quit and reopen Vocara. Until then, songs or takes \
                 may be missing from what you see.",
                human_size(*bytes),
                why.map_or("The copy couldn\u{2019}t be written.", reason),
                why.map_or("Make sure there is enough", remedy)
            ),
        ),
        LibraryTrouble::Changed(rows) => (
            "Your library is damaged",
            format!(
                "Damage to its file has changed {}. Run Repair library in Settings before you \
                 change anything else. It asks you before it puts anything back. Until then, \
                 Vocara deletes none of the library\u{2019}s audio files.",
                first_few(rows, rows.len())
            ),
        ),
        LibraryTrouble::InUse => (
            "Another program is using your library",
            "Vocara couldn\u{2019}t check the library, and may not be able to save what you \
             change or record. Quit that program, then quit and reopen Vocara."
                .to_string(),
        ),
        LibraryTrouble::Held => (
            "Your library is on hold",
            "Vocara found damage in it before, or it was put back from a copy. What was wrong is \
             not known any more: the file that says so, vocara.held in the library folder, \
             can\u{2019}t be read. If you miss anything, make a copy of the library folder, then \
             restore the folder from a backup, such as Time Machine.\n\nVocara deletes none of \
             the library\u{2019}s audio files until you have run Repair library in Settings."
                .to_string(),
        ),
        LibraryTrouble::WasDamaged(mended) => {
            let what = match (mended.may_lack, &mended.copy) {
                (true, None) => "Something in it is gone that other parts of it need: a song, a \
                                 take, or an audio file."
                    .to_string(),
                _ => mended_words(mended),
            };
            let copy = match (&mended.copy, mended.older_versions.is_empty()) {
                (Some(copy), true) => format!(
                    " The library as it was is in the folder \u{201c}backups\u{201d} in the \
                     library folder: {copy}. {TO_GO_BACK}"
                ),
                (Some(_), false) => format!(" {TO_GO_BACK}"),
                (None, _) => String::new(),
            };
            (
                match mended.may_lack {
                    true => "Something may be missing from your library",
                    false => "Your library was damaged",
                },
                format!(
                    "{what}{copy} If you miss anything, make a copy of the library folder, then \
                     restore the folder from a backup, such as Time Machine.\n\nVocara deletes \
                     none of the library\u{2019}s audio files until you have run Repair library \
                     in Settings."
                ),
            )
        }
    };
    let notice = ConfirmDialog::new(title)
        .body(body)
        .cancel_label("Close")
        .harmless();
    match repair_ends(trouble) {
        true => notice
            .confirm_label(OPEN_SETTINGS)
            .opens(REVEAL_LIBRARY, folder.to_path_buf()),
        false => notice.confirm_label(REVEAL_LIBRARY),
    }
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

/// What is said of a file that couldn't be written to the library as [e] has
/// it, where that says why. Not of one that isn't permitted: a file of the
/// user's that may not be read fails the same way as it is copied in.
pub fn not_written(e: &io::Error) -> Option<String> {
    let why = match e.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Unwritable::NoRoom,
        ErrorKind::ReadOnlyFilesystem => Unwritable::ReadOnly,
        _ => return None,
    };
    Some(format!("{} {}, then try again.", reason(why), remedy(why)))
}

#[cfg(test)]
mod tests {
    use vocara_store::db::hold::Mended;

    use super::*;

    #[test]
    fn a_file_not_written_says_why_where_that_is_known() {
        let said = |kind: ErrorKind| not_written(&kind.into());
        assert_eq!(
            said(ErrorKind::StorageFull).as_deref(),
            Some("The disk is full. Make some room on the disk, then try again.")
        );
        assert_eq!(said(ErrorKind::QuotaExceeded), said(ErrorKind::StorageFull));
        assert!(said(ErrorKind::ReadOnlyFilesystem).is_some_and(|s| s.contains("allowed")));
        assert_eq!(said(ErrorKind::PermissionDenied), None);
        assert_eq!(said(ErrorKind::NotFound), None);
    }

    fn said(trouble: &LibraryTrouble) -> (String, String) {
        let folder = Path::new("/library");
        let notice = trouble_notice(trouble, folder);
        assert!(!notice.destructive);
        let body = notice.body.expect("what is wrong");
        // The folder was the one way it offered, whatever it advised.
        let (advised, aside) = match body.contains("Repair library in Settings") {
            true => (OPEN_SETTINGS, Some((REVEAL_LIBRARY, folder.to_path_buf()))),
            false => (REVEAL_LIBRARY, None),
        };
        assert_eq!((&*notice.confirm_label, notice.folder), (advised, aside));
        (notice.title, body)
    }

    /// Its three buttons are on one line inside the card, none cut.
    #[test]
    fn a_notice_that_leads_to_settings_has_room_for_the_folder_too() {
        use crate::ui::core::widgets::confirm_dialog::{DialogState, CARD_WIDTH};
        crate::ui::core::widgets::studio_text::testing::load_fonts();
        let notice = trouble_notice(&LibraryTrouble::Held, Path::new("/library"));
        let state = DialogState::new(notice);
        let size = crate::app::MIN_WINDOW_SIZE;
        let settings = iced::Settings::default();
        let mut ui = iced_test::Simulator::with_size(settings, size, state.view());
        let mut right = (size.width - CARD_WIDTH) / 2.0 + 20.0;
        for label in [REVEAL_LIBRARY, "Close", OPEN_SETTINGS] {
            let bounds = ui.find(label).expect(label).bounds();
            assert!(bounds.x >= right + 12.0, "{label} at {bounds:?} of {right}");
            assert_eq!(bounds.height, 16.0, "{label}");
            right = bounds.x + bounds.width + 12.0;
        }
        assert!(right <= (size.width + CARD_WIDTH) / 2.0 - 20.0, "{right}");
    }

    // Whoever restores a backup over the library loses what they made since.
    #[test]
    fn no_notice_has_the_user_restore_a_backup_before_they_copied_the_library() {
        let mended = |may_lack, copy: Option<&str>, older: &[&str]| {
            LibraryTrouble::WasDamaged(Mended {
                may_lack,
                copy: copy.map(str::to_string),
                older_versions: older.iter().map(|o| o.to_string()).collect(),
                ..Mended::default()
            })
        };
        let copy = Some("vocara-1-damaged.db");
        for trouble in [
            LibraryTrouble::Damaged,
            mended(true, copy, &[]),
            mended(false, copy, &["the song \u{201c}A\u{201d}"]),
            mended(true, None, &[]),
            LibraryTrouble::Held,
        ] {
            let (_, body) = said(&trouble);
            let kept = body
                .to_lowercase()
                .find("make a copy of the library folder");
            let restored = body.find("restore the folder from a backup");
            assert!(kept.is_some() && kept < restored, "{body}");
            assert!(!body.contains("was lost"), "{body}");
        }
    }

    #[test]
    fn a_library_mended_at_launch_is_told_with_what_it_may_lack_and_its_copy() {
        let mended = Mended {
            copy: Some("vocara-1-damaged.db".to_string()),
            ..Mended::default()
        };
        let (title, body) = said(&LibraryTrouble::WasDamaged(mended.clone()));
        assert_eq!(title, "Your library was damaged");
        let expected = "Vocara\u{2019}s list of your songs and takes was damaged and has been \
                        rebuilt. The library as it was is in the folder \u{201c}backups\u{201d} \
                        in the library folder: vocara-1-damaged.db. To go back to it, quit \
                        Vocara, take vocara.db out of the library folder, with vocara.db-wal and \
                        vocara.db-shm if they are there, and put the copy in its place as \
                        vocara.db. If you miss anything,";
        assert!(body.starts_with(expected), "{body}");
        // Also where the copy is named with what it has.
        let (_, body) = said(&LibraryTrouble::WasDamaged(Mended {
            older_versions: vec!["the song \u{201c}A\u{201d}".to_string()],
            ..mended.clone()
        }));
        assert_eq!(body.matches(TO_GO_BACK).count(), 1, "{body}");
        let (title, _) = said(&LibraryTrouble::WasDamaged(Mended {
            may_lack: true,
            ..mended
        }));
        assert_eq!(title, "Something may be missing from your library");
    }

    #[test]
    fn a_row_that_damage_changed_is_named_with_what_to_do() {
        let songs = ["A", "B", "C", "D", "E"].map(|s| format!("the song \u{201c}{s}\u{201d}"));
        let (title, body) = said(&LibraryTrouble::Changed(songs.to_vec()));
        assert_eq!(title, "Your library is damaged");
        let expected = "Damage to its file has changed the song \u{201c}A\u{201d}, the song \
                        \u{201c}B\u{201d}, the song \u{201c}C\u{201d} and 2 more. Run Repair \
                        library in Settings before you change anything else.";
        assert!(body.starts_with(expected), "{body}");
    }

    #[test]
    fn a_library_on_hold_that_nothing_explains_says_what_ends_it() {
        let (title, body) = said(&LibraryTrouble::Held);
        assert_eq!(title, "Your library is on hold");
        assert!(body.contains("Vocara deletes none of the library\u{2019}s audio files until"));
        assert!(body.ends_with("you have run Repair library in Settings."));
    }

    #[test]
    fn a_library_in_use_elsewhere_is_not_said_to_be_damaged() {
        let (title, body) = said(&LibraryTrouble::InUse);
        assert_eq!(title, "Another program is using your library");
        assert!(!body.contains("damaged") && body.contains("Quit that program"));
    }

    #[test]
    fn a_library_there_is_no_room_to_mend_says_how_much_it_needs() {
        let (_, body) = said(&LibraryTrouble::NoRoomToMend {
            bytes: 41_234_567,
            why: Some(Unwritable::NoRoom),
        });
        assert!(body.contains("needs 41.2 MB of free space"), "{body}");
        assert!(body.contains("The disk is full. Make some room"), "{body}");
    }
}
