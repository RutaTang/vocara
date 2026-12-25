//! What "Repair library" asks, and what it did, in the words of what is on
//! the pages.

use vocara_services::persistence::{Removed, RepairReport, Repairs};
use vocara_store::error::Unwritable;
use vocara_store::Error;

use crate::ui::core::widgets::unwritable_notice::{reason, remedy};
use crate::ui::home::widgets::update_notice::human_size;

/// Why a repair changed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairFailure {
    /// The library has lost rows, or may have.
    Damaged,
    /// No copy of it, of so many bytes, could be made first.
    NoCopy {
        bytes: u64,
        why: Option<Unwritable>,
    },
    /// Nothing can be written to it.
    Unwritable(Unwritable),
    Other,
}

impl From<Error> for RepairFailure {
    fn from(e: Error) -> Self {
        match e {
            Error::Damaged(_) => RepairFailure::Damaged,
            Error::NotBackedUp { bytes, why, .. } => RepairFailure::NoCopy { bytes, why },
            e => match e.unwritable() {
                Some(why) => RepairFailure::Unwritable(why),
                None => RepairFailure::Other,
            },
        }
    }
}

/// The dialog after a repair that failed.
pub const REPAIR_FAILED_TITLE: &str = "The repair did not finish";

/// What that dialog says: what is known, and what may help.
pub fn failed_body(failure: &RepairFailure) -> String {
    match failure {
        RepairFailure::Damaged => {
            "Part of the library couldn\u{2019}t be read. Nothing was changed, as a repair could \
             remove what is still there. Make a copy of the library folder, then restore the \
             folder from a backup, such as Time Machine."
                .to_string()
        }
        RepairFailure::NoCopy { bytes, why } => {
            let help = match why {
                Some(why) => format!("{} {}", reason(*why), remedy(*why)),
                None => "Check that the disk isn\u{2019}t full and that the library folder can be \
                         written to"
                    .to_string(),
            };
            format!(
                "Vocara makes a copy of the library ({}) before it repairs it, and that failed. \
                 {help}, then try again. Nothing was changed.",
                human_size(*bytes)
            )
        }
        RepairFailure::Unwritable(why) => format!(
            "{} {}, then try again. Nothing was changed.",
            reason(*why),
            remedy(*why)
        ),
        RepairFailure::Other => {
            "It stopped, most likely at a part of the library that couldn\u{2019}t be read. \
             Repairs are made all together or not at all, so none is left half done. You can try \
             again. If that doesn\u{2019}t help, make a copy of the library folder, then restore \
             the folder from a backup, such as Time Machine."
                .to_string()
        }
    }
}

/// The question before a repair removes [repairs].
pub fn removal_title(repairs: &Repairs) -> String {
    let items = count(repairs.removals(), "item", "items");
    format!("Remove {items} from the library?")
}

/// What that question says of them, once the library's index was made again,
/// if [indexes_mended].
pub fn removal_body(repairs: &Repairs, indexes_mended: bool) -> String {
    let mut said = Vec::new();
    if indexes_mended {
        said.push(INDEX_REBUILT.to_string());
    }
    let one = repairs.removals() == 1;
    let belong = if one { "belongs" } else { "belong" };
    let mut what = format!("{} {belong} to {}.", listed(repairs), owner(repairs));
    if repairs.with_audio > 0 {
        what.push_str(&match (repairs.with_audio, one) {
            (_, true) => " Its audio is still there.".to_string(),
            (1, _) => " The audio of 1 of them is still there.".to_string(),
            (n, _) => format!(" The audio of {n} of them is still there."),
        });
    }
    said.push(what);
    let them = if one { "it" } else { "them" };
    said.push(format!(
        "If you miss {them} in Vocara, don\u{2019}t remove {them}: choose Cancel, and restore \
         the library folder from a backup, such as Time Machine. If you do, a copy of the \
         library is kept first."
    ));
    said.join("\n\n")
}

/// What a repair the user kept from removing anything did.
pub fn nothing_removed(indexes_mended: bool) -> String {
    match indexes_mended {
        true => format!("{INDEX_REBUILT} Nothing was removed."),
        false => "Nothing was removed.".to_string(),
    }
}

const INDEX_REBUILT: &str = "The library\u{2019}s index, by which Vocara finds your songs and \
                             takes, was damaged and has been rebuilt. No song or take was lost.";

/// What the repair did, in plain sentences with the report's numbers.
///
/// Its own function, and tested on its own, because what it counts is
/// checked INDEPENDENTLY — the index, integrity, the asset sweep, and the
/// pool's byte-level verification — so combinations the screen tests cannot
/// easily stage (a clean database holding a bit-rotted audio file) still have
/// to read as one coherent text.
pub fn repair_summary(report: &RepairReport) -> String {
    let mut said = Vec::new();
    if report.indexes_mended {
        said.push(INDEX_REBUILT.to_string());
    }
    let repairs = &report.repairs;
    if repairs.removals() > 0 {
        let what = listed(repairs);
        said.push(format!(
            "Removed {what} that belonged to {}.",
            owner(repairs)
        ));
    }
    if repairs.cleared > 0 {
        let settings = count(repairs.cleared, "setting", "settings");
        said.push(format!(
            "Cleared {settings} that named something deleted, such as a take\u{2019}s bus."
        ));
    }
    if report.assets_swept > 0 {
        let files = count(report.assets_swept, "unused file", "unused files");
        said.push(format!("Reclaimed {files}."));
    }
    if report.unrepaired > 0 {
        let problems = count(report.unrepaired, "problem", "problems");
        said.push(format!("{problems} couldn\u{2019}t be repaired."));
    }
    if said.is_empty() {
        // Nothing to fix and a damaged file are both true at once, and the
        // all-clear then contradicts the very next sentence. Say what the
        // repair DID instead of vouching for a library it just reported
        // damage in.
        let all_clear = report.corrupt_pool_files == 0;
        said.push(match all_clear {
            true => "Everything looks consistent.".to_string(),
            false => "Nothing needed fixing.".to_string(),
        });
    }
    // Damaged audio is named on its own, never folded into a count of things
    // that were fixed: nothing was done about those files, and the sentence
    // has to say so.
    if report.corrupt_pool_files > 0 {
        let files = count(report.corrupt_pool_files, "audio file", "audio files");
        let (look, they) = match report.corrupt_pool_files {
            1 => ("looks", "It was"),
            _ => ("look", "They were"),
        };
        said.push(format!(
            "{files} {look} damaged and may not play correctly. {they} left as before."
        ));
    }
    if let Some(copy) = report.backup.as_ref().and_then(|b| b.file_name()) {
        said.push(format!(
            "A copy of the library from before the repair is in the folder \u{201c}backups\u{201d} \
             in the library folder: {}.",
            copy.to_string_lossy()
        ));
    }
    said.join(" ")
}

/// What [repairs] removes, each with how many: "31 clips, 4 notes and 6
/// markers".
fn listed(repairs: &Repairs) -> String {
    let kinds = repairs.removed.iter().map(|(what, n)| {
        let (one, many) = match what {
            Removed::Take => ("take", "takes"),
            Removed::BackingTrack => ("backing track", "backing tracks"),
            Removed::Reference => ("original", "originals"),
            Removed::Clip => ("clip", "clips"),
            Removed::Note => ("note", "notes"),
            Removed::Marker => ("marker", "markers"),
            Removed::Interpretation => ("interpretation", "interpretations"),
            Removed::Bus => ("bus", "buses"),
            Removed::Example => ("technique example", "technique examples"),
        };
        count(*n, one, many)
    });
    let kinds: Vec<String> = kinds.collect();
    match kinds.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, others)) => format!("{} and {last}", others.join(", ")),
        None => String::new(),
    }
}

/// What the rows [repairs] removes belonged to.
fn owner(repairs: &Repairs) -> &'static str {
    match repairs.bereft {
        0 => "something that was deleted",
        n if n == repairs.removals() => "something that is missing from the library",
        _ => "something that was deleted, or is missing from the library",
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn removes(removed: &[(Removed, usize)], with_audio: usize, bereft: usize) -> Repairs {
        Repairs {
            removed: removed.iter().copied().collect(),
            with_audio,
            bereft,
            cleared: 0,
        }
    }

    // It counted "41 issues", which told nobody what was gone.
    #[test]
    fn what_a_repair_removes_is_named_and_counted() {
        let kinds = [
            (Removed::Clip, 31),
            (Removed::Note, 4),
            (Removed::Marker, 6),
        ];
        let repairs = removes(&kinds, 31, 0);
        assert_eq!(removal_title(&repairs), "Remove 41 items from the library?");
        let body = removal_body(&repairs, false);
        let expected = "31 clips, 4 notes and 6 markers belong to something that was deleted. The \
                        audio of 31 of them is still there.\n\nIf you miss them in Vocara, \
                        don\u{2019}t remove them: ";
        assert!(body.starts_with(expected), "{body}");
        let report = RepairReport {
            repairs,
            backup: Some("/library/backups/vocara-1.db".into()),
            ..RepairReport::default()
        };
        assert_eq!(
            repair_summary(&report),
            "Removed 31 clips, 4 notes and 6 markers that belonged to something that was deleted. \
             A copy of the library from before the repair is in the folder \u{201c}backups\u{201d} \
             in the library folder: vocara-1.db."
        );

        let one = removes(&[(Removed::Take, 1)], 0, 1);
        assert_eq!(removal_title(&one), "Remove 1 item from the library?");
        let body = removal_body(&one, true);
        assert!(body.starts_with(INDEX_REBUILT), "{body}");
        assert!(body.contains("\n\n1 take belongs to something that is missing from the library."));
        let some = removes(&[(Removed::Bus, 2)], 0, 1);
        assert!(
            removal_body(&some, false).contains("2 buses belong to something that was deleted, or")
        );
    }

    #[test]
    fn a_rebuilt_index_loses_nothing_and_says_so() {
        let report = RepairReport {
            indexes_mended: true,
            ..RepairReport::default()
        };
        assert_eq!(repair_summary(&report), INDEX_REBUILT);
        assert_eq!(
            nothing_removed(true),
            format!("{INDEX_REBUILT} Nothing was removed.")
        );
    }

    // Dart: repairSummary "a damaged file is not reported as an all-clear". A
    // clean database can still hold a bit-rotted pool file: the integrity
    // check and verify_pool_integrity are independent, so this is reachable —
    // and used to read "Everything looks consistent. 1 audio file looks
    // damaged", which contradicts itself. And the all-clear survives when
    // nothing is damaged.
    #[test]
    fn a_damaged_file_is_not_reported_as_an_all_clear() {
        let with = |corrupt_pool_files| {
            repair_summary(&RepairReport {
                corrupt_pool_files,
                ..RepairReport::default()
            })
        };
        assert_eq!(with(0), "Everything looks consistent.");
        assert_eq!(
            with(1),
            "Nothing needed fixing. 1 audio file looks damaged and may not play correctly. It was \
             left as before."
        );
        assert!(
            with(2).contains("2 audio files look damaged") && with(2).contains("They were left")
        );
    }

    #[test]
    fn a_repair_that_did_something_counts_it() {
        let report = RepairReport {
            repairs: Repairs {
                cleared: 1,
                ..Repairs::default()
            },
            assets_swept: 4,
            unrepaired: 1,
            corrupt_pool_files: 1,
            ..RepairReport::default()
        };
        assert_eq!(
            repair_summary(&report),
            "Cleared 1 setting that named something deleted, such as a take\u{2019}s bus. \
             Reclaimed 4 unused files. 1 problem couldn\u{2019}t be repaired. 1 audio file looks \
             damaged and may not play correctly. It was left as before."
        );
    }

    #[test]
    fn a_library_that_can_not_be_written_to_is_said_to_be() {
        let read_only = Error::from(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert_eq!(
            failed_body(&RepairFailure::from(read_only)),
            "Vocara isn\u{2019}t allowed to write to its library folder. Check the permissions of \
             the library folder and of the disk it is on, then try again. Nothing was changed."
        );
    }

    #[test]
    fn a_copy_that_could_not_be_made_says_how_large_it_is_and_what_helps() {
        let body = |why| {
            failed_body(&RepairFailure::NoCopy {
                bytes: 41_234_567,
                why,
            })
        };
        for (why, helps) in [
            (Some(Unwritable::NoRoom), "Make some room"),
            (Some(Unwritable::ReadOnly), "Check the permissions"),
            (None, "Check that the disk isn\u{2019}t full"),
        ] {
            assert!(body(why).contains(helps) && body(why).contains("(41.2 MB)"));
            assert!(body(why).ends_with("Nothing was changed."));
        }
    }
}
