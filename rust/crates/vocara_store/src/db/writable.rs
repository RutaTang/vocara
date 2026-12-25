//! Whether the library folder can be written to.

use std::fs;
use std::path::Path;

use vocara_model::util::id::new_id;

use crate::error::{Error, Unwritable};

/// How much is written to find out: what SQLite needs at once to open a
/// library, and more.
const TRIED_BYTES: usize = 64 * 1024;

/// Why nothing can be written into the library folder [folder], when that is
/// so. A write that fails is not always enough to tell: SQLite says of a
/// folder it may not write to that it can't open the library, and of a full
/// disk that it failed. So this writes a file, and removes it.
pub fn why_unwritable(folder: &Path) -> Option<Unwritable> {
    let file = folder.join(format!("write-test-{}.tmp", new_id()));
    let written = fs::write(&file, vec![0; TRIED_BYTES]);
    let _ = fs::remove_file(&file);
    Error::from(written.err()?).unwritable()
}
