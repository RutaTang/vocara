//! A file on its way into another's place: written whole elsewhere on the
//! same disk, then put there in one step, so nothing that stops it on the
//! way (a full disk, a quit, a power cut) costs the file it replaces.
//!
//! On macOS that is Foundation's safe save, as its documents have it. The
//! file is written in a folder the system hands out for it: the save panel
//! gave access to the picked file alone, and one beside it on the Desktop
//! had macOS ask for that folder. The swap keeps what belongs to the file
//! rather than to what is in it: its permissions, its creation date, its
//! Finder tags and comments.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::util::id::new_id;

/// A replacement of a file under way. Dropped before
/// [`put_in_place`](Self::put_in_place), it leaves nothing behind.
pub(super) struct Replacement {
    dest: PathBuf,
    /// Where the new file is written.
    partial: PathBuf,
    /// The folder made for it, if one was.
    folder: Option<PathBuf>,
}

impl Replacement {
    /// Of [dest], a file that exists: refused where it could not be written.
    pub(super) fn of(dest: &Path) -> io::Result<Replacement> {
        fs::OpenOptions::new().write(true).open(dest)?;
        let folder = platform::folder_for(dest);
        let name = format!(".{}.part", new_id());
        let partial = match &folder {
            Some(folder) => folder.join(name),
            None => dest.with_file_name(name),
        };
        Ok(Replacement {
            dest: dest.to_path_buf(),
            partial,
            folder,
        })
    }

    pub(super) fn partial(&self) -> &Path {
        &self.partial
    }

    /// The new file, whole, takes the old one's place. On an error the old
    /// one is as it was.
    pub(super) fn put_in_place(self) -> io::Result<()> {
        // On the disk first: renamed before its bytes were, a power cut left
        // an empty file in the old one's place.
        flush(&fs::OpenOptions::new().write(true).open(&self.partial)?)?;
        platform::replace(&self.dest, &self.partial)
    }
}

impl Drop for Replacement {
    fn drop(&mut self) {
        // Gone already once it took its place.
        let _ = fs::remove_file(&self.partial);
        if let Some(folder) = &self.folder {
            let _ = fs::remove_dir(folder);
        }
    }
}

/// Has the drive hold [file]'s bytes, as far as its file system can: some
/// (network shares) know no full flush, or none at all, which is no failure
/// of the copy.
fn flush(file: &fs::File) -> io::Result<()> {
    let unknown = |e: &io::Error| {
        matches!(
            e.raw_os_error(),
            Some(libc::EINVAL | libc::ENOTSUP | libc::ENOTTY)
        )
    };
    let mut flushed = file.sync_all();
    #[cfg(target_os = "macos")]
    if flushed.as_ref().is_err_and(unknown) {
        use std::os::fd::AsRawFd;
        // SAFETY: `file` owns an open descriptor for the whole call.
        flushed = match unsafe { libc::fsync(file.as_raw_fd()) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        };
    }
    if flushed.as_ref().is_err_and(unknown) {
        flushed = Ok(());
    }
    flushed
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;

    /// None: beside the file it replaces.
    pub(super) fn folder_for(_dest: &Path) -> Option<PathBuf> {
        None
    }

    pub(super) fn replace(dest: &Path, partial: &Path) -> io::Result<()> {
        fs::set_permissions(partial, fs::metadata(dest)?.permissions())?;
        fs::rename(partial, dest)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{
        NSFileManager, NSFileManagerItemReplacementOptions, NSSearchPathDirectory,
        NSSearchPathDomainMask, NSURL,
    };

    use super::*;

    /// The system's folder for what is to replace [dest], on its disk. None
    /// when it has none to give: then beside it.
    pub(super) fn folder_for(dest: &Path) -> Option<PathBuf> {
        autoreleasepool(|_| {
            let folder = NSFileManager::defaultManager()
                .URLForDirectory_inDomain_appropriateForURL_create_error(
                    NSSearchPathDirectory::ItemReplacementDirectory,
                    NSSearchPathDomainMask::UserDomainMask,
                    Some(&*NSURL::from_file_path(dest)?),
                    true,
                );
            folder.ok()?.to_file_path()
        })
    }

    pub(super) fn replace(dest: &Path, partial: &Path) -> io::Result<()> {
        let replaced = autoreleasepool(|_| {
            let (Some(dest), Some(partial)) =
                (NSURL::from_file_path(dest), NSURL::from_file_path(partial))
            else {
                return false;
            };
            NSFileManager::defaultManager()
                .replaceItemAtURL_withItemAtURL_backupItemName_options_resultingItemURL_error(
                    &dest,
                    &partial,
                    None,
                    NSFileManagerItemReplacementOptions::empty(),
                    None,
                )
                .is_ok()
        });
        if replaced {
            return Ok(());
        }
        // A disk its swap does not work on: the plain one, in one step too.
        fs::rename(partial, dest)
    }
}
