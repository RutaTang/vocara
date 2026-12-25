//! Showing the user a file of theirs: Finder, with the file selected.

use std::path::PathBuf;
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
