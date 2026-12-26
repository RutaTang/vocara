//! What "Repair library" asks, and what it did, in the words of what is on
//! the pages.

use vocara_services::persistence::{FilesOf, Removed, RepairReport, Repairs};
use vocara_store::db::disagreement::Changed;
use vocara_store::db::hold::Mended;
use vocara_store::error::Unwritable;
use vocara_store::Error;

use crate::ui::core::widgets::confirm_dialog::LIST_ITEM;
use crate::ui::core::widgets::trouble_notice::{reason, remedy};
use crate::ui::home::widgets::update_notice::human_size;
use crate::util::finder::{selected_in_finder, SHOW_IN_FINDER};

/// Why a repair changed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairFailure {
    /// The library has lost rows, or may have.
    Damaged,
    /// There was no room for a copy of it first, which takes so many bytes, or
    /// none could be written.
    NoCopy {
        bytes: u64,
        why: Option<Unwritable>,
    },
    /// Nothing can be written to it.
    Unwritable(Unwritable),
    /// Another program has the library locked.
    InUse,
    Other,
}

impl From<Error> for RepairFailure {
    fn from(e: Error) -> Self {
        match e {
            Error::Damaged(_) => RepairFailure::Damaged,
            Error::NotBackedUp { bytes, why, .. } => RepairFailure::NoCopy { bytes, why },
            e if e.in_use() => RepairFailure::InUse,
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
                "Vocara makes a copy of the library before it repairs it, which takes {} in all, \
                 and that failed. {help}, then try again. Nothing was changed.",
                human_size(*bytes)
            )
        }
        RepairFailure::InUse => {
            "Another program is using the library. Quit that program, then try again. Nothing was \
             changed."
                .to_string()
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

/// The question before a repair makes [repairs]: what it is about, and the
/// button that agrees.
pub fn removal_title(repairs: &Repairs) -> (String, &'static str) {
    if !repairs.changed.is_empty() {
        return ("Mend the library?".to_string(), "Mend");
    }
    let items = count(repairs.removals(), "item", "items");
    let files = count(repairs.loose.files.len(), "audio file", "audio files");
    match (repairs.removals(), repairs.loose.files.len()) {
        (0, 0) => {
            let settings = count(repairs.cleared + repairs.unread, "setting", "settings");
            (format!("Clear {settings} in the library?"), "Clear")
        }
        (0, _) => (format!("Move {files} to the trash?"), "Move to trash"),
        (_, 0) => (format!("Remove {items} from the library?"), "Remove"),
        _ => (
            format!("Remove {items} and {files} from the library?"),
            "Remove",
        ),
    }
}

/// What that question says of them, once the library was [mended], if it was.
pub fn removal_body(repairs: &Repairs, mended: Option<&Mended>) -> String {
    let mut said: Vec<String> = mended.map(mended_words).into_iter().collect();
    if !repairs.changed.is_empty() {
        said.extend(changed_words(&repairs.changed));
        said.push(format!(
            "Before anything is changed, a copy of the library is kept. {IF_YOU_MISS}"
        ));
        return said.join("\n\n");
    }
    let one = repairs.removals() == 1;
    if repairs.removals() > 0 {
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
    }
    if repairs.cleared > 0 {
        said.push(match repairs.unfiled {
            0 => format!(
                "{} something that is gone, such as a take\u{2019}s bus, and will be cleared.",
                count(repairs.cleared, "setting names", "settings name")
            ),
            n => {
                let others = match repairs.cleared - n {
                    0 => String::new(),
                    n => format!(
                        " {} something else that is gone and will be cleared.",
                        count(n, "other setting names", "other settings name")
                    ),
                };
                format!(
                    "{} filed under an interpretation that is gone, and will be filed under \
                     none.{others}",
                    count(n, "take is", "takes are")
                )
            }
        });
    }
    let rows = repairs.removals() + repairs.unfiled;
    if !repairs.named.is_empty() {
        let named = first_few(&repairs.named, rows);
        said.push(format!("This is about {named}."));
    }
    if repairs.unread > 0 {
        let settings = count(
            repairs.unread,
            "setting can\u{2019}t be read, which keeps its song or technique from opening",
            "settings can\u{2019}t be read, which keeps their songs or techniques from opening",
        );
        let named = first_few(&repairs.unread_named, repairs.unread);
        let cleared = match repairs.unread {
            1 => {
                "It will be cleared, as if you had never set it. This changes nothing else in the \
                 song or technique."
            }
            _ => {
                "They will be cleared, as if you had never set them. This changes nothing else in \
                 the songs or techniques."
            }
        };
        said.push(format!("{settings}: {named}. {cleared}"));
    }
    if repairs.put_back > 0 {
        said.push(format!(
            "Damage has changed {}. Vocara can tell what was there before, and puts it back.",
            count(repairs.put_back, "number", "numbers")
        ));
    }
    let files = repairs.loose.files.len();
    if files > 0 {
        let (belong, may) = match files {
            1 => ("belongs", "It may be of a take"),
            _ => ("belong", "They may be of takes"),
        };
        said.push(format!(
            "{} on the disk ({}) {belong} to no song, take or technique. {may} you deleted, or \
             that the library has lost.",
            count(files, "audio file", "audio files"),
            human_size(repairs.loose.bytes)
        ));
        let (them, one) = match files {
            1 => ("it", "it"),
            _ => ("them", "one"),
        };
        said.push(match selected_in_finder(&repairs.loose.files) {
            true => format!(
                "To listen to {them} first, choose {SHOW_IN_FINDER}. To keep {one}, choose \
                 Cancel, then drag it from Finder onto a take."
            ),
            // Finder can't select so many, and their names say nothing.
            false => format!(
                "{SHOW_IN_FINDER} opens the folder they are in, with the audio that your takes \
                 use. Once moved, they are together in the folder \u{201c}trash\u{201d} in the \
                 library folder. You can listen to them there, and drag one you want to keep \
                 from Finder onto a take."
            ),
        });
    }
    let kept = match (
        repairs.with_audio + files,
        repairs.removals() + repairs.cleared + repairs.unread + repairs.put_back,
    ) {
        (0, _) => "Before anything is changed, a copy of the library is kept.",
        (_, 0) => "The audio stays in the library\u{2019}s trash for 30 days.",
        _ => {
            "Before anything is changed, a copy of the library is kept, and the audio stays in \
             the library\u{2019}s trash for 30 days."
        }
    };
    said.push(format!("{IF_YOU_MISS} {kept}"));
    said.join("\n\n")
}

/// What a question tells whoever can't agree to it.
const IF_YOU_MISS: &str = "If you miss anything in Vocara, choose Cancel, make a copy of the \
                           library folder, and then restore the folder from a backup, such as \
                           Time Machine.";

/// What to do to go back to a copy of the library. With the other files of the
/// one there still beside it, SQLite takes what those have for changes to the
/// copy, and mixes the two.
pub const TO_GO_BACK: &str = "To go back to it, quit Vocara, take vocara.db out of the library \
                              folder, with vocara.db-wal and vocara.db-shm if they are there, \
                              and put the copy in its place as vocara.db.";

/// What a repair does about the rows that damage [changed].
fn changed_words(changed: &[Changed]) -> Vec<String> {
    let (back, others): (Vec<&Changed>, Vec<&Changed>) =
        changed.iter().partition(|row| row.can_be_put_back());
    let (letters, kept): (Vec<&Changed>, Vec<&Changed>) =
        others.iter().partition(|row| row.lacks_letters());
    let names = |rows: &[&Changed]| {
        let named: Vec<String> = rows.iter().map(|row| row.said.clone()).collect();
        first_few(&named, named.len())
    };
    let mut said = Vec::new();
    if !back.is_empty() {
        said.push(format!(
            "Damage to the library\u{2019}s file has changed {}. Vocara can tell what was there \
             before, and put it back.",
            names(&back)
        ));
    }
    if !letters.is_empty() {
        said.push(format!(
            "Damage to the library\u{2019}s file has changed letters of {}, and Vocara can\u{2019}t \
             tell all of them. You will see \u{201c}\u{fffd}\u{201d} in their place.",
            names(&letters)
        ));
    }
    if !kept.is_empty() {
        said.push(format!(
            "Two parts of the library disagree about {}, and Vocara can\u{2019}t tell which is \
             right. What you see in Vocara once it is mended may be an earlier version.",
            names(&kept)
        ));
    }
    said
}

/// The first few of [named], and how many more there are [of_all].
pub fn first_few(named: &[String], of_all: usize) -> String {
    const FEW: usize = 3;
    let few = named.iter().take(FEW).cloned();
    let more = of_all.saturating_sub(named.len().min(FEW));
    let more = (more > 0).then(|| format!("{more} more"));
    in_a_row(&few.chain(more).collect::<Vec<String>>())
}

/// What a repair did that the user kept from making [repairs], once the
/// library was [mended], if it was.
pub fn refused_words(repairs: &Repairs, mended: Option<&Mended>) -> String {
    // What `removal_title` asked.
    let removes = repairs.removals() + repairs.loose.files.len() > 0;
    let nothing = match (repairs.changed.is_empty() && removes, mended) {
        (true, _) => "Nothing was removed.",
        (false, None) => "Nothing was changed.",
        // Mending it changed something.
        (false, Some(_)) => "Nothing else was changed.",
    };
    let mended = mended.map(mended_words);
    let said: Vec<String> = mended.into_iter().chain([nothing.to_string()]).collect();
    said.join(" ")
}

/// What mending the library came to. Never that nothing was lost: a page of
/// the index that can't be read may have known of more.
pub fn mended_words(mended: &Mended) -> String {
    let (older, back) = (&mended.older_versions, &mended.put_back);
    let mut said = match mended.may_lack {
        true => {
            "The library was damaged and has been mended, but something may be missing from \
                 it: a song, a take, or a change you made."
        }
        false if older.is_empty() && back.is_empty() => {
            "Vocara\u{2019}s list of your songs and takes was damaged and has been rebuilt."
        }
        false => "The library was damaged and has been mended.",
    }
    .to_string();
    if !back.is_empty() {
        said.push_str(&format!(
            " What damage had changed was put back: {}.",
            first_few(back, back.len())
        ));
    }
    if !older.is_empty() {
        said.push_str(&format!(
            " There were two versions of {}. The newer was kept",
            first_few(older, older.len())
        ));
        said.push_str(&match &mended.copy {
            Some(copy) => format!(", and the older is in the copy {copy}."),
            None => ".".to_string(),
        });
    }
    said
}

/// What the repair did, in plain sentences with the report's numbers: a
/// paragraph for each matter, with the items of its list, if it has one, on
/// lines of their own that begin with [`LIST_ITEM`]. It was one paragraph of
/// up to eleven lines, with every song in it.
///
/// Its own function, and tested on its own, because what it counts is
/// checked INDEPENDENTLY — the index, integrity, the asset sweep, and the
/// pool's byte-level verification — so combinations the screen tests cannot
/// easily stage (a clean database holding a bit-rotted audio file) still have
/// to read as one coherent text.
pub fn repair_summary(report: &RepairReport) -> Vec<String> {
    let mut said = Vec::new();
    said.extend(report.mended.as_ref().map(mended_words));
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
        said.push(match repairs.unfiled {
            0 => format!(
                "Cleared {settings} that named something that is gone, such as a take\u{2019}s bus."
            ),
            n if n == repairs.cleared => format!(
                "Filed {} under no interpretation, as theirs is gone.",
                count(n, "take", "takes")
            ),
            _ => format!(
                "Cleared {settings} that named something that is gone, such as a take\u{2019}s \
                 interpretation."
            ),
        });
    }
    if repairs.unread > 0 {
        said.push(match repairs.unread {
            1 => "Cleared 1 setting that couldn\u{2019}t be read. Its song or technique can \
                  be opened again."
                .to_string(),
            n => format!(
                "Cleared {n} settings that couldn\u{2019}t be read. Their songs or techniques \
                 can be opened again."
            ),
        });
    }
    if repairs.put_back > 0 {
        said.push(match repairs.put_back {
            1 => "Put back 1 number that damage had changed. Its song or technique can be opened \
                  again."
                .to_string(),
            n => format!(
                "Put back {n} numbers that damage had changed. Their songs or techniques can be \
                 opened again."
            ),
        });
    }
    if report.assets_swept > 0 {
        let files = count(report.assets_swept, "unused file", "unused files");
        said.push(format!(
            "Moved {files} to the library\u{2019}s trash, which keeps {} for 30 days.",
            if report.assets_swept == 1 {
                "it"
            } else {
                "them"
            }
        ));
    }
    if report.unreclaimed {
        said.push(
            "Some unused audio files couldn\u{2019}t be moved to the trash, and are still in the \
             library folder."
                .to_string(),
        );
    }
    if report.still_held {
        said.push(
            "Not every step could be done, so Vocara deletes none of the library\u{2019}s audio \
             files until you have run Repair library again."
                .to_string(),
        );
    }
    if report.unrepaired > 0 {
        let problems = count(report.unrepaired, "problem", "problems");
        said.push(format!("{problems} couldn\u{2019}t be repaired."));
    }
    if !report.lyrics_unread.is_empty() {
        let unread = &report.lyrics_unread;
        let (songs, items) = match &unread[..] {
            [song] => (song.clone(), &[][..]),
            songs => (count(songs.len(), "song", "songs"), songs),
        };
        said.push(with_items(
            format!(
                "The lyrics of {songs} can\u{2019}t be read. Paste them again to replace them."
            ),
            items,
        ));
    }
    // A file that isn't there, can't be read or is damaged is no all-clear,
    // nor is it nothing to fix, and nothing was fixed about it: it is told
    // alone.
    if said.is_empty() && !names_files(report) && !report.folder_missing {
        // Nothing to fix and a damaged file that nothing uses are both true at
        // once, and the all-clear then contradicts the very next sentence. Say
        // what the repair DID instead of vouching for a library it just
        // reported damage in.
        let all_clear = report.corrupt_pool_files == 0 && !report.unverified;
        said.push(match all_clear {
            true => "Everything looks consistent.".to_string(),
            false => "Nothing needed fixing.".to_string(),
        });
    }
    if report.folder_missing {
        // Its name is the one it has on the disk.
        said.push(
            "The folder \u{201c}assets\u{201d} in the library folder, which has the \
             library\u{2019}s audio files, is missing. Put it back, for example from a backup, \
             or, if it is on another disk, connect that disk."
                .to_string(),
        );
    }
    if let Some((files, one, items)) = files_of(&report.missing, 0) {
        let (is, them) = if one { ("is", "it") } else { ("are", "them") };
        let text = format!(
            "{files} {is} missing from the library folder. Put {them} back, for example from a \
             backup, or add {them} again."
        );
        said.push(with_items(text, &items));
    }
    if let Some((files, one, items)) = files_of(&report.unreadable, 0) {
        let (them, was, may, is) = match one {
            true => ("it", "wasn\u{2019}t", "It won\u{2019}t", "it is"),
            false => ("them", "weren\u{2019}t", "They won\u{2019}t", "they are"),
        };
        let text = format!(
            "{files} can\u{2019}t be read, and {was} checked for damage. {may} play until Vocara \
             can open {them}. Check that the disk {is} on is connected, and in Finder, under \
             File > Get Info, that you can read the library folder and what is in it."
        );
        said.push(with_items(text, &items));
    }
    // Damaged audio is named on its own, never folded into a count of things
    // that were fixed: nothing was done about those files, and the sentence
    // has to say so.
    if report.corrupt_pool_files > 0 {
        // Some can be of nothing in use.
        let others = report
            .corrupt_pool_files
            .saturating_sub(report.corrupt.files);
        let (files, one, items) = files_of(&report.corrupt, others).unwrap_or_else(|| {
            let n = report.corrupt_pool_files;
            (count(n, "audio file", "audio files"), n == 1, Vec::new())
        });
        let (look, they) = match one {
            true => ("looks", "It was"),
            false => ("look", "They were"),
        };
        let text =
            format!("{files} {look} damaged and may not play correctly. {they} left as before.");
        said.push(with_items(text, &items));
    }
    if report.unverified {
        let not_every = match report.unreadable.files {
            0 => "Not every audio file could be read",
            // Those are told of above.
            _ => "Not every other audio file could be read either",
        };
        said.push(format!(
            "{not_every}, so not all of them were checked for damage."
        ));
    }
    if let Some(copy) = report.backup.as_ref().and_then(|b| b.file_name()) {
        said.push(format!(
            "A copy of the library from before the repair is in the folder \u{201c}backups\u{201d} \
             in the library folder: {}. {TO_GO_BACK}",
            copy.to_string_lossy()
        ));
    }
    said
}

/// [text] with the list of [items] under it.
fn with_items(text: String, items: &[String]) -> String {
    let mut lines = vec![text];
    lines.extend(items.iter().map(|item| {
        let mut item = item.chars();
        let first = item.next().into_iter().flat_map(char::to_uppercase);
        format!("{LIST_ITEM}{}", first.chain(item).collect::<String>())
    }));
    lines.join("\n")
}

/// Whether [report] names files that something is wrong with, by what they are
/// of.
fn names_files(report: &RepairReport) -> bool {
    [&report.missing, &report.unreadable, &report.corrupt]
        .iter()
        .any(|of| !of.of.is_empty())
}

/// Whether what [`repair_summary`] says of [report] is more than a toast's time
/// to read, or something to do: what is wrong with which files or lyrics, where
/// the library folder comes in, too, and what the repair couldn't do.
pub fn is_to_be_read(report: &RepairReport) -> bool {
    names_files(report)
        || report.folder_missing
        || !report.lyrics_unread.is_empty()
        || report.unrepaired > 0
        || report.still_held
        || report.mended.is_some()
        || report.backup.is_some()
}

/// The files that [of] is about, with so many [others] beside them that are of
/// nothing in use, whether that is one file, and what they are of, for a list,
/// where that is more than one thing. None if there are none to name.
fn files_of(of: &FilesOf, others: usize) -> Option<(String, bool, Vec<String>)> {
    if let ([only], 0) = (&of.of[..], others) {
        if let [what] = &only.named[..] {
            let named = format!("{what} of {}", only.owner);
            let (files, one) = files_named(&named, of.files, of.video);
            return Some((files, one, Vec::new()));
        }
    }
    if of.of.is_empty() {
        return None;
    }
    let files = of.files + others;
    let of_each = of.of.iter();
    let mut items: Vec<String> = of_each
        .map(|page| format!("{}: {}", page.owner, in_a_row(&takes_as_one(&page.named))))
        .collect();
    if others > 0 {
        items.push(count(
            others,
            "file that isn\u{2019}t in use",
            "files that aren\u{2019}t in use",
        ));
    }
    let what = file_noun(files == 1, of.video);
    Some((format!("{files} {what}"), files == 1, items))
}

/// [named] with its takes, if there are several, told as "the takes “A” and
/// “B”".
fn takes_as_one(named: &[String]) -> Vec<String> {
    let name_of = |what: &String| what.strip_prefix("the take ").map(str::to_string);
    let takes: Vec<String> = named.iter().filter_map(name_of).collect();
    if takes.len() < 2 {
        return named.to_vec();
    }
    let mut takes = Some(format!("the takes {}", in_a_row(&takes)));
    let told = named.iter().filter_map(|what| match name_of(what) {
        // All of them where the first one is.
        Some(_) => takes.take(),
        None => Some(what.clone()),
    });
    told.collect()
}

/// "The audio file of the take \u{201c}Take 1\u{201d}", with so many [files] of what is
/// [named], a [video] among them or not, and whether that is one file.
pub fn files_named(named: &str, files: usize, video: bool) -> (String, bool) {
    let one = files == 1;
    let what = file_noun(one, video);
    (format!("The {what} of {named}"), one)
}

/// What [one] file is called, or several, with a [video] among them or not.
fn file_noun(one: bool, video: bool) -> &'static str {
    match (video, one) {
        (true, true) => "video file",
        // Some of them can be audio.
        (true, false) => "files",
        (false, true) => "audio file",
        (false, false) => "audio files",
    }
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
    in_a_row(&kinds.collect::<Vec<String>>())
}

/// "a, b and c".
fn in_a_row(all: &[String]) -> String {
    match all.split_last() {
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
    use vocara_services::persistence::FilesIn;
    use vocara_store::db::LooseFiles;

    use super::*;

    fn removes(removed: &[(Removed, usize)], with_audio: usize, bereft: usize) -> Repairs {
        Repairs {
            removed: removed.iter().copied().collect(),
            with_audio,
            bereft,
            ..Repairs::default()
        }
    }

    /// What a repair did, as a toast has it.
    fn in_a_line(report: &RepairReport) -> String {
        repair_summary(report).join(" ")
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    // A title that was "Better", and one that was "Caf\u{e9}" or "CafC)".
    #[test]
    fn the_question_tells_what_is_put_back_from_letters_nobody_can_tell() {
        use vocara_services::persistence::{OpenOptions, Persistence, RepairOutcome};
        use vocara_store::repositories::SongPracticeRepository;
        let dir = tempfile::tempdir().expect("a temp dir");
        let library = Persistence::open(OpenOptions::new(dir.path())).expect("the library opens");
        for (title, damaged) in [("Better", "C26574746572"), ("Caf\u{e9}", "43616643A9")] {
            library.song_repo().create_practice(title).expect("saved");
            let sql =
                format!("UPDATE practices SET title = CAST(x'{damaged}' AS TEXT) WHERE title = ?");
            library.db().execute(&sql, [title]).expect("damaged");
        }
        let RepairOutcome::Asks { repairs, mended } = library.repair_library(None).expect("asked")
        else {
            panic!("no question");
        };
        assert_eq!(removal_title(&repairs).0, "Mend the library?");
        let body = removal_body(&repairs, mended.as_ref());
        let expected = "Damage to the library\u{2019}s file has changed the song \
                        \u{201c}Better\u{201d}. Vocara can tell what was there before, and put it \
                        back.\n\nDamage to the library\u{2019}s file has changed letters of the \
                        song \u{201c}CafC\u{fffd}\u{201d}, and Vocara can\u{2019}t tell all of \
                        them. You will see \u{201c}\u{fffd}\u{201d} in their place.\n\nBefore";
        assert!(body.starts_with(expected), "{body}");
    }

    // It counted "41 issues", which told nobody what was gone.
    #[test]
    fn what_a_repair_removes_is_named_and_counted() {
        let kinds = [
            (Removed::Clip, 31),
            (Removed::Note, 4),
            (Removed::Marker, 6),
        ];
        let repairs = Repairs {
            named: names(&["a clip of \u{201c}Take 2\u{201d} of \u{201c}Song\u{201d}"]),
            ..removes(&kinds, 31, 0)
        };
        let title = "Remove 41 items from the library?".to_string();
        assert_eq!(removal_title(&repairs), (title, "Remove"));
        assert_eq!(
            removal_body(&repairs, None),
            "31 clips, 4 notes and 6 markers belong to something that was deleted. The audio of 31 \
             of them is still there.\n\nThis is about a clip of \u{201c}Take 2\u{201d} of \
             \u{201c}Song\u{201d} and 40 more.\n\nIf you miss anything in Vocara, choose Cancel, \
             make a copy of the library folder, and then restore the folder from a backup, such as \
             Time Machine. Before anything is changed, a copy of the library is kept, and the \
             audio stays in the library\u{2019}s trash for 30 days."
        );
        let report = RepairReport {
            repairs,
            backup: Some("/library/backups/vocara-1.db".into()),
            ..RepairReport::default()
        };
        assert_eq!(
            in_a_line(&report),
            "Removed 31 clips, 4 notes and 6 markers that belonged to something that was deleted. \
             A copy of the library from before the repair is in the folder \u{201c}backups\u{201d} \
             in the library folder: vocara-1.db. To go back to it, quit Vocara, take vocara.db out \
             of the library folder, with vocara.db-wal and vocara.db-shm if they are there, and \
             put the copy in its place as vocara.db."
        );

        let one = removes(&[(Removed::Take, 1)], 0, 1);
        assert_eq!(removal_title(&one).0, "Remove 1 item from the library?");
        let mended = Mended::default();
        let body = removal_body(&one, Some(&mended));
        assert!(body.starts_with(&mended_words(&mended)), "{body}");
        assert!(body.contains("\n\n1 take belongs to something that is missing from the library."));
        let some = removes(&[(Removed::Bus, 2)], 0, 1);
        assert!(
            removal_body(&some, None).contains("2 buses belong to something that was deleted, or")
        );
    }

    #[test]
    fn a_question_about_files_alone_says_how_many_and_how_large_they_are() {
        let of = |files: usize| Repairs {
            loose: LooseFiles {
                files: vec!["/library/assets/a.wav".into(); files],
                bytes: 41_234_567,
            },
            ..Repairs::default()
        };
        let title = "Move 8 audio files to the trash?".to_string();
        assert_eq!(removal_title(&of(8)), (title, "Move to trash"));
        let body = removal_body(&of(8), None);
        let expected = "8 audio files on the disk (41.2 MB) belong to no song, take or technique. \
                        They may be of takes you deleted, or that the library has lost.\n\nTo \
                        listen to them first, choose Show in Finder. To keep one, choose Cancel, \
                        then drag it from Finder onto a take.\n\nIf you miss anything in Vocara, \
                        choose Cancel, make a copy of the library folder,";
        assert!(body.starts_with(expected), "{body}");
        assert!(body.ends_with("The audio stays in the library\u{2019}s trash for 30 days."));
        let body = removal_body(&of(1), None);
        assert!(body.contains("1 audio file on the disk (41.2 MB) belongs"));
        assert!(body.contains("To listen to it first, choose Show in Finder. To keep it, choose"));
        // Too many for Finder to select.
        let mut many = of(0);
        let file = |n| format!("/library/assets/{n}/a.wav").into();
        many.loose.files = (0..40).map(file).collect();
        let body = removal_body(&many, None);
        assert!(body.contains("\n\nShow in Finder opens the folder they are in,"));
        assert!(body.contains("the folder \u{201c}trash\u{201d} in the library folder. You can"));
        let both = Repairs {
            loose: of(1).loose,
            ..removes(&[(Removed::Note, 2)], 0, 0)
        };
        let title = removal_title(&both).0;
        assert_eq!(title, "Remove 2 items and 1 audio file from the library?");
    }

    #[test]
    fn a_question_about_what_takes_are_filed_under_says_so() {
        let repairs = Repairs {
            cleared: 62,
            unfiled: 61,
            named: names(&["the take \u{201c}A\u{201d}", "the take \u{201c}B\u{201d}"]),
            ..Repairs::default()
        };
        let title = "Clear 62 settings in the library?".to_string();
        assert_eq!(removal_title(&repairs), (title, "Clear"));
        let body = removal_body(&repairs, None);
        let expected =
            "61 takes are filed under an interpretation that is gone, and will be filed \
                        under none. 1 other setting names something else that is gone and will be \
                        cleared.\n\nThis is about the take \u{201c}A\u{201d}, the take \
                        \u{201c}B\u{201d} and 59 more.\n\n";
        assert!(body.starts_with(expected), "{body}");
        assert!(body.ends_with("a copy of the library is kept."), "{body}");
    }

    // Without them, the song could not be opened again.
    #[test]
    fn a_question_about_settings_that_cant_be_read_names_them() {
        let repairs = Repairs {
            unread: 4,
            unread_named: names(&["the reverb of the song \u{201c}A\u{201d}", "b", "c"]),
            ..Repairs::default()
        };
        let title = "Clear 4 settings in the library?".to_string();
        assert_eq!(removal_title(&repairs), (title, "Clear"));
        let body = removal_body(&repairs, None);
        let expected = "4 settings can\u{2019}t be read, which keeps their songs or techniques \
                        from opening: the reverb of the song \u{201c}A\u{201d}, b, c and 1 more. \
                        They will be cleared, as if you had never set them. This changes nothing \
                        else in the songs or techniques.\n\n";
        assert!(body.starts_with(expected), "{body}");
        assert!(body.ends_with("a copy of the library is kept."), "{body}");
        let report = RepairReport {
            repairs,
            ..RepairReport::default()
        };
        assert_eq!(
            in_a_line(&report),
            "Cleared 4 settings that couldn\u{2019}t be read. Their songs or techniques can be \
             opened again."
        );
    }

    #[test]
    fn a_number_put_back_is_told_and_not_asked_about_alone() {
        let report = |put_back| {
            in_a_line(&RepairReport {
                repairs: Repairs {
                    put_back,
                    ..Repairs::default()
                },
                ..RepairReport::default()
            })
        };
        let one = "Put back 1 number that damage had changed. Its song or technique can be opened \
                   again.";
        assert_eq!(report(1), one);
        assert!(report(2).starts_with("Put back 2 numbers that damage had changed. Their songs"));
        let beside = Repairs {
            put_back: 1,
            ..removes(&[(Removed::Note, 9)], 0, 0)
        };
        let body = removal_body(&beside, None);
        let said = "\n\nDamage has changed 1 number. Vocara can tell what was there before, and \
                    puts it back.\n\n";
        assert!(body.contains(said), "{body}");
    }

    #[test]
    fn lyrics_that_cant_be_read_are_no_all_clear() {
        let said = |songs: &[&str]| {
            in_a_line(&RepairReport {
                lyrics_unread: names(songs),
                ..RepairReport::default()
            })
        };
        let (a, b) = ("the song \u{201c}A\u{201d}", "the song \u{201c}B\u{201d}");
        assert_eq!(
            said(&[a]),
            "The lyrics of the song \u{201c}A\u{201d} can\u{2019}t be read. Paste them again to \
             replace them."
        );
        assert_eq!(
            said(&[a, b]),
            "The lyrics of 2 songs can\u{2019}t be read. Paste them again to replace them.\n\
             \u{2022} The song \u{201c}A\u{201d}\n\
             \u{2022} The song \u{201c}B\u{201d}"
        );
    }

    // Whatever the library's indexes knew more than its tables may be gone.
    #[test]
    fn what_mending_the_library_came_to_never_says_that_nothing_was_lost() {
        let copy = || Some("vocara-1-damaged.db".to_string());
        let plain = Mended {
            copy: copy(),
            ..Mended::default()
        };
        let lacking = Mended {
            may_lack: true,
            ..plain.clone()
        };
        let older = Mended {
            older_versions: names(&["the song \u{201c}A\u{201d}", "b", "c", "d", "e"]),
            put_back: names(&["the song \u{201c}B\u{201d}"]),
            ..plain.clone()
        };
        let list = "Vocara\u{2019}s list of your songs and takes was damaged and has been rebuilt.";
        assert_eq!(mended_words(&plain), list);
        assert_eq!(
            mended_words(&lacking),
            "The library was damaged and has been mended, but something may be missing from it: a \
             song, a take, or a change you made."
        );
        assert_eq!(
            mended_words(&older),
            "The library was damaged and has been mended. What damage had changed was put back: \
             the song \u{201c}B\u{201d}. There were two versions of the song \
             \u{201c}A\u{201d}, b, c and 2 more. The newer was kept, and the older is in the copy \
             vocara-1-damaged.db."
        );
        let report = RepairReport {
            mended: Some(plain.clone()),
            ..RepairReport::default()
        };
        assert_eq!(in_a_line(&report), list);
    }

    // Cancel in "Mend the library?" said that nothing was removed.
    #[test]
    fn a_question_answered_with_cancel_says_that_what_it_asked_was_not_done() {
        let mended = Mended::default();
        let list = mended_words(&mended);
        let files = Repairs {
            loose: LooseFiles {
                files: vec!["/library/assets/a.wav".into()],
                bytes: 1,
            },
            ..Repairs::default()
        };
        for repairs in [removes(&[(Removed::Take, 1)], 0, 1), files] {
            assert_eq!(refused_words(&repairs, None), "Nothing was removed.");
            assert_eq!(
                refused_words(&repairs, Some(&mended)),
                format!("{list} Nothing was removed.")
            );
        }
        let clears = Repairs {
            unread: 1,
            ..Repairs::default()
        };
        assert_eq!(refused_words(&clears, None), "Nothing was changed.");
        assert_eq!(
            refused_words(&clears, Some(&mended)),
            format!("{list} Nothing else was changed.")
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
            in_a_line(&RepairReport {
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

    /// So many files, of these things of these songs and techniques.
    fn files_of_each(files: usize, of: &[(&str, &[&str])]) -> FilesOf {
        let of = of.iter().map(|(owner, named)| FilesIn {
            owner: owner.to_string(),
            named: names(named),
        });
        FilesOf {
            files,
            of: of.collect(),
            video: false,
        }
    }

    const SONG: &str = "\u{201c}Song\u{201d}";

    // It said "Everything looks consistent." of a take whose file was gone.
    #[test]
    fn a_missing_audio_file_is_named_and_is_no_all_clear() {
        let said = |missing| {
            in_a_line(&RepairReport {
                missing,
                ..RepairReport::default()
            })
        };
        let take = "the take \u{201c}Take 1\u{201d}";
        let backing = "the backing track \u{201c}Piano\u{201d}";
        assert_eq!(
            said(files_of_each(1, &[(SONG, &[take])])),
            "The audio file of the take \u{201c}Take 1\u{201d} of \u{201c}Song\u{201d} is missing \
             from the library folder. Put it back, for example from a backup, or add it again."
        );
        // A line for each song and technique, all of them.
        let twang = "the technique \u{201c}Twang\u{201d}";
        let another = "\u{201c}Another\u{201d}";
        let (a, b) = ("the take \u{201c}A\u{201d}", "the take \u{201c}B\u{201d}");
        let original = "the original of the backing track";
        let many = files_of_each(
            8,
            &[
                (SONG, &[backing, take]),
                (another, &[a, b, take, original]),
                (twang, &["2 examples"]),
            ],
        );
        assert_eq!(
            said(many.clone()),
            "8 audio files are missing from the library folder. Put them back, for example from a \
             backup, or add them again.\n\
             \u{2022} \u{201c}Song\u{201d}: the backing track \u{201c}Piano\u{201d} and the take \
             \u{201c}Take 1\u{201d}\n\
             \u{2022} \u{201c}Another\u{201d}: the takes \u{201c}A\u{201d}, \u{201c}B\u{201d} and \
             \u{201c}Take 1\u{201d} and the original of the backing track\n\
             \u{2022} The technique \u{201c}Twang\u{201d}: 2 examples"
        );
        // Two takes of one file.
        let shared = said(files_of_each(
            1,
            &[(SONG, &[take, "the take \u{201c}B\u{201d}"])],
        ));
        assert!(shared.starts_with("1 audio file is missing"), "{shared}");
        assert!(shared.contains("Put it back"), "{shared}");
        // With a video among them.
        let video = |of| FilesOf { video: true, ..of };
        assert!(said(video(many)).starts_with("8 files are missing"));
        let one = files_of_each(1, &[(twang, &["an example"])]);
        let one = said(video(one));
        assert!(one.starts_with(
            "The video file of an example of the technique \u{201c}Twang\u{201d} is missing"
        ));
    }

    // With all of them gone, it said that nothing needed fixing.
    #[test]
    fn the_folder_of_the_audio_files_missing_is_said_alone() {
        let report = RepairReport {
            folder_missing: true,
            ..RepairReport::default()
        };
        assert_eq!(
            in_a_line(&report),
            "The folder \u{201c}assets\u{201d} in the library folder, which has the \
             library\u{2019}s audio files, is missing. Put it back, for example from a backup, \
             or, if it is on another disk, connect that disk."
        );
    }

    // It counted them, and left the user to look for them.
    #[test]
    fn a_damaged_audio_file_is_named() {
        let said = |corrupt_pool_files, corrupt| {
            in_a_line(&RepairReport {
                corrupt_pool_files,
                corrupt,
                ..RepairReport::default()
            })
        };
        let of: [(&str, &[&str]); 1] = [(SONG, &["the take \u{201c}A\u{201d}"])];
        assert_eq!(
            said(1, files_of_each(1, &of)),
            "The audio file of the take \u{201c}A\u{201d} of \
             \u{201c}Song\u{201d} looks damaged and may not play correctly. It was left as before."
        );
        // Another is of nothing in use.
        assert_eq!(
            said(2, files_of_each(1, &of)),
            "2 audio files look damaged and may not play correctly. They were left as before.\n\
             \u{2022} \u{201c}Song\u{201d}: the take \u{201c}A\u{201d}\n\
             \u{2022} 1 file that isn\u{2019}t in use"
        );
    }

    // It said that not every file could be read, and of none which.
    #[test]
    fn a_file_that_can_not_be_read_is_named_with_what_to_look_at() {
        let said = |unreadable| {
            in_a_line(&RepairReport {
                unreadable,
                ..RepairReport::default()
            })
        };
        let take = "the take \u{201c}A\u{201d}";
        assert_eq!(
            said(files_of_each(1, &[(SONG, &[take])])),
            "The audio file of the take \u{201c}A\u{201d} of \u{201c}Song\u{201d} can\u{2019}t be \
             read, and wasn\u{2019}t checked for damage. It won\u{2019}t play until Vocara can open \
             it. Check that the disk it is on is connected, and in Finder, under File > Get Info, \
             that you can read the library folder and what is in it."
        );
        assert_eq!(
            said(files_of_each(3, &[(SONG, &[take, "b", "c"])])),
            "3 audio files can\u{2019}t be read, and weren\u{2019}t checked for damage. They \
             won\u{2019}t play until Vocara can open them. Check that the disk they are on is \
             connected, and in Finder, under File > Get Info, that you can read the library folder \
             and what is in it.\n\
             \u{2022} \u{201c}Song\u{201d}: the take \u{201c}A\u{201d}, b and c"
        );
    }

    // Each kind of trouble with the files is found on its own, so any of them
    // can come together: what the repair did first, never that nothing needed
    // fixing or that all is well, and what is wrong with which files after it.
    #[test]
    fn the_troubles_with_the_files_read_as_one_text_however_they_come() {
        let (all_clear, no_fix) = ("Everything looks consistent.", "Nothing needed fixing.");
        for mix in 0..64 {
            let has = |bit: usize| mix & (1 << bit) != 0;
            let of = |bit: usize, name: &str| match has(bit) {
                true => files_of_each(1, &[(SONG, &[name])]),
                false => FilesOf::default(),
            };
            let report = RepairReport {
                missing: of(0, "m"),
                unreadable: of(1, "u"),
                corrupt: of(2, "d"),
                corrupt_pool_files: usize::from(has(2)) + usize::from(has(3)),
                unverified: has(4),
                assets_swept: usize::from(has(5)),
                ..RepairReport::default()
            };
            // Each on its own, as it is told in the dialog.
            let matters = [has(0), has(1), has(2) || has(3), has(4), has(5)];
            let matters = matters.iter().filter(|has| **has).count();
            let none_fixed = !(has(0) || has(1) || has(2) || has(5));
            assert_eq!(
                repair_summary(&report).len(),
                matters + usize::from(none_fixed)
            );
            let said = in_a_line(&report);
            let names = has(0) || has(1) || has(2);
            assert_eq!(is_to_be_read(&report), names, "{said}");
            assert_eq!(said.contains(all_clear), mix == 0, "{said}");
            let bare = !names && !has(5) && mix != 0;
            assert_eq!(said.starts_with(no_fix), bare, "{said}");
            assert_eq!(said.matches(no_fix).count(), usize::from(bare), "{said}");
            let places: Vec<usize> = [
                (5, "Moved 1 unused file"),
                (0, "The audio file of m of \u{201c}Song\u{201d} is missing"),
                (
                    1,
                    "The audio file of u of \u{201c}Song\u{201d} can\u{2019}t be read",
                ),
                (
                    2,
                    match has(3) {
                        true => "\u{201c}Song\u{201d}: d\n",
                        false => "The audio file of d of \u{201c}Song\u{201d} looks damaged",
                    },
                ),
                (
                    4,
                    match has(1) {
                        true => "Not every other audio file could be read either, so",
                        false => "Not every audio file could be read, so",
                    },
                ),
            ]
            .iter()
            .filter(|(bit, _)| has(*bit))
            .map(|(_, words)| {
                said.find(words)
                    .unwrap_or_else(|| panic!("{words}: {said}"))
            })
            .collect();
            assert!(places.is_sorted(), "{said}");
        }
    }

    // The songs whose lyrics are to be pasted again passed by in a toast.
    #[test]
    fn what_is_left_to_do_after_a_repair_is_no_toast() {
        let nothing = RepairReport::default;
        let swept = RepairReport {
            assets_swept: 3,
            ..nothing()
        };
        assert!(!is_to_be_read(&nothing()) && !is_to_be_read(&swept));
        let lyrics = RepairReport {
            lyrics_unread: names(&["the song \u{201c}A\u{201d}"]),
            ..nothing()
        };
        let left = RepairReport {
            unrepaired: 1,
            ..nothing()
        };
        let held = RepairReport {
            still_held: true,
            ..nothing()
        };
        let mended = RepairReport {
            mended: Some(Mended::default()),
            ..nothing()
        };
        for report in [lyrics, left, held, mended] {
            assert!(is_to_be_read(&report), "{report:?}");
        }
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
            in_a_line(&report),
            "Cleared 1 setting that named something that is gone, such as a take\u{2019}s bus. \
             Moved 4 unused files to the library\u{2019}s trash, which keeps them for 30 days. 1 \
             problem couldn\u{2019}t be repaired. 1 audio file looks \
             damaged and may not play correctly. It was left as before."
        );
    }

    // The rows are gone by then, so that nothing was changed isn't so.
    #[test]
    fn what_fails_after_the_repair_is_said_beside_what_it_did() {
        let report = RepairReport {
            repairs: removes(&[(Removed::Note, 2)], 0, 0),
            unreclaimed: true,
            still_held: true,
            unverified: true,
            backup: Some("/library/backups/vocara-1.db".into()),
            ..RepairReport::default()
        };
        assert_eq!(
            in_a_line(&report),
            "Removed 2 notes that belonged to something that was deleted. Some unused audio files \
             couldn\u{2019}t be moved to the trash, and are still in the library folder. Not every \
             step could be done, so Vocara deletes none of the library\u{2019}s audio files until \
             you have run Repair library again. Not every audio file could be read, so not all of them \
             were checked for damage. A copy of the \
             library from before the repair is in the folder \u{201c}backups\u{201d} in the library \
             folder: vocara-1.db. To go back to it, quit Vocara, take vocara.db out of the library \
             folder, with vocara.db-wal and vocara.db-shm if they are there, and put the copy in \
             its place as vocara.db."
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
            assert!(body(why).contains(helps) && body(why).contains(" 41.2 MB "));
            assert!(body(why).ends_with("Nothing was changed."));
        }
    }
}
