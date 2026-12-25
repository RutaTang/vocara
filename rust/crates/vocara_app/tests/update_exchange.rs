//! The step of an update that Vocara's own binary makes for the swap helper,
//! once Vocara has quit (`vocara_services::self_update::install`): run for
//! real, from an app folder, as the helper runs it.

use std::path::{Path, PathBuf};
use std::process::Command;

use vocara_services::self_update::files::SwapPlaces;
use vocara_services::self_update::install::{swap_script, SwapPlan, EXCHANGE_ARG};
use vocara_store::db::durable_fs::SystemDurableFs;

/// An installed app with the real binary in it, on the target folder's
/// volume, so that the binary is linked and not copied.
struct Installed {
    root: tempfile::TempDir,
    app: PathBuf,
}

impl Installed {
    fn new() -> Installed {
        let root = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        // As the binary finds itself: with no link in its path.
        let app = root.path().canonicalize().unwrap().join("vocara.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::hard_link(env!("CARGO_BIN_EXE_vocara"), exe_of(&app)).unwrap();
        std::fs::write(app.join("Contents/version"), "old").unwrap();
        Installed { root, app }
    }

    /// Where the helper's Vocara would keep its data, if it opened any.
    fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .env("HOME", self.home())
            .env_remove("XDG_DATA_HOME")
            .env("VOCARA_FLAVOR", "test");
        command
    }
}

fn exe_of(app: &Path) -> PathBuf {
    app.join("Contents/MacOS/vocara")
}

fn put_new_version(at: &Path) {
    std::fs::create_dir_all(at.join("Contents")).unwrap();
    std::fs::write(at.join("Contents/version"), "new").unwrap();
}

fn version_of(app: &Path) -> Option<String> {
    std::fs::read_to_string(app.join("Contents/version")).ok()
}

/// The whole of it, script and binary: the two versions change places in the
/// binary's one step, not in the renames the script falls back to, and
/// nothing of the app runs for it.
#[test]
fn the_helper_has_the_installed_app_swap_itself_for_the_new_version() {
    let installed = Installed::new();
    let updates = installed.root.path().join("updates");
    let staging = updates.join("stage-1-0");
    std::fs::create_dir_all(&staging).unwrap();
    let places = SwapPlaces::claim(&updates, &staging, &installed.app, &SystemDurableFs).unwrap();
    put_new_version(&places.new);
    let mut vocara = Command::new("/usr/bin/true").spawn().unwrap();
    let pid = vocara.id();
    vocara.wait().unwrap();
    let log = updates.join("update.log");
    let script = swap_script(&SwapPlan {
        pid,
        staging: &staging,
        places: &places,
        exe: &exe_of(&installed.app),
        log: &log,
        failed_marker: &updates.join("failed"),
        opener: Path::new("/usr/bin/true"),
        wait_ticks: 50,
    });
    let status = installed
        .command("/bin/bash")
        .arg("-c")
        .arg(script)
        .status()
        .unwrap();
    let log = std::fs::read_to_string(log).unwrap_or_default();
    assert!(status.success(), "{log}");
    assert!(!log.contains("two renames"), "{log}");
    assert_eq!(version_of(&installed.app).as_deref(), Some("new"));
    assert_eq!(version_of(&places.previous).as_deref(), Some("old"));
    assert!(!places.new.exists());
    assert!(!installed.home().exists(), "no library, no log of its own");
}

/// Handed anything but an update of the app it is in, the binary changes
/// nothing and says so, for the script to go on another way.
#[test]
fn the_binary_moves_nothing_but_its_own_apps_update() {
    let installed = Installed::new();
    let other = installed.app.with_file_name("other.app.new-1-0");
    put_new_version(&other);
    for args in [vec![other.as_path()], vec![]] {
        let out = installed
            .command(exe_of(&installed.app))
            .arg(EXCHANGE_ARG)
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(said.contains("no update of this app"), "{said}");
    }
    assert_eq!(version_of(&installed.app).as_deref(), Some("old"));
    assert_eq!(version_of(&other).as_deref(), Some("new"));
    assert!(!installed.home().exists());
}
