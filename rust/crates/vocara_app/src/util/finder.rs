//! Showing the user a file of theirs: Finder, with the file selected, or a
//! folder, open.

use std::path::{Path, PathBuf};
use std::process::Command;

use iced::Task;

/// The button that does.
pub const SHOW_IN_FINDER: &str = "Show in Finder";

/// Shows [files] in Finder, selected in their folder. Best-effort: nothing
/// waits for it, and the dialog that offered it has said where they are.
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
/// development build opens the folder of the first.
fn opener(files: &[PathBuf], macos: bool) -> Option<Command> {
    let folder = files.first()?.parent()?;
    let mut command = Command::new(if macos { "open" } else { "xdg-open" });
    if macos {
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
}
