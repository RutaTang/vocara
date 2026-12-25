//! Showing the user a file of theirs: Finder, with the file selected, or a
//! folder, open.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use iced::Task;

/// The button that does.
pub const SHOW_IN_FINDER: &str = "Show in Finder";

/// The most folders whose files are selected: Finder opens a window for each.
const WINDOWS: usize = 10;

/// Whether [`show_in_finder`] selects [files], or only opens the folder that
/// all of them are in.
pub fn selected_in_finder(files: &[PathBuf]) -> bool {
    let folders: HashSet<_> = files.iter().map(|file| file.parent()).collect();
    folders.len() <= WINDOWS
}

/// Shows [files] in Finder, selected in their folders where those are few.
/// Best-effort: nothing waits for it, and the dialog that offered it has said
/// where they are.
pub fn show_in_finder<M: Send + 'static>(files: Vec<PathBuf>) -> Task<M> {
    Task::future(super::blocking(move || {
        if let Some(mut opener) = opener(&files, cfg!(target_os = "macos")) {
            let _ = opener.status();
        }
    }))
    .discard()
}

/// Opens [folder] in Finder. Best-effort, as [`show_in_finder`] is.
pub fn open_in_finder<M: Send + 'static>(folder: PathBuf) -> Task<M> {
    Task::future(super::blocking(move || open_folder(&folder))).discard()
}

/// Opens [folder] in Finder, or what the Linux development build has for
/// one, and waits for the opener. Blocking: run it off the UI thread.
pub fn open_folder(folder: &Path) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = Command::new(opener).arg(folder).status();
}

/// The command that shows [files]: Finder's own on [macos]; the Linux
/// development build opens the folder that all of them are in.
fn opener(files: &[PathBuf], macos: bool) -> Option<Command> {
    let mut folders = files.first()?.parent()?.ancestors();
    let folder = folders.find(|folder| files.iter().all(|file| file.starts_with(folder)))?;
    let mut command = Command::new(if macos { "open" } else { "xdg-open" });
    if macos && selected_in_finder(files) {
        command.arg("-R").args(files);
    } else {
        command.arg(folder);
    }
    Some(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finder_selects_every_file_and_linux_opens_their_folder() {
        let files = [PathBuf::from("/l/recovered/a.wav"), "/l/recovered/b".into()];
        let args = |macos| -> Vec<String> {
            let command = opener(&files, macos).expect("a command");
            std::iter::once(command.get_program())
                .chain(command.get_args())
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(
            args(true),
            ["open", "-R", "/l/recovered/a.wav", "/l/recovered/b"]
        );
        assert_eq!(args(false), ["xdg-open", "/l/recovered"]);
        assert!(opener(&[], true).is_none());
    }

    // The library keeps each file in a folder of its own.
    #[test]
    fn finder_opens_no_window_for_each_of_many_folders() {
        let files = |n: usize| -> Vec<PathBuf> {
            let file = |i: usize| format!("/l/assets/{i:02}/ab/{i}.wav").into();
            (0..n).map(file).collect()
        };
        for (n, selected) in [(1, true), (10, true), (11, false), (500, false)] {
            assert_eq!(selected_in_finder(&files(n)), selected, "{n}");
            let command = opener(&files(n), true).expect("a command");
            let args: Vec<_> = command.get_args().collect();
            match selected {
                true => assert!(args[0] == "-R" && args.len() == n + 1, "{args:?}"),
                false => assert_eq!(args, ["/l/assets"]),
            }
        }
    }
}
