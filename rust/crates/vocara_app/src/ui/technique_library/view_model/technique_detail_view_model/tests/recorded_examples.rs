//! An example recorded in the app, between Record and the Save that takes
//! it: what a quit, a crash or a power cut leaves the next launch to bring
//! back, and what an example given up leaves it.

use std::fs;
use std::path::{Path, PathBuf};

use vocara_services::persistence::{OpenOptions, Persistence};
use vocara_store::repositories::TechniqueRepository;

use super::support::*;
use crate::ui::technique_library::view_model::technique_detail_view_model::{
    Answer, JobKind, TechniqueDetailDeps, TechniqueDetailViewModel,
};

fn open(dir: &Path) -> Persistence {
    Persistence::open(OpenOptions::new(dir)).expect("the library opens")
}

/// A technique's page over a real library on disk, only its microphone and
/// its analysis faked.
struct OnDisk {
    library: Persistence,
    dir: tempfile::TempDir,
    s: Setup,
}

impl OnDisk {
    fn new() -> OnDisk {
        let dir = tempfile::tempdir().unwrap();
        let library = open(dir.path());
        library
            .tech_repo()
            .save_technique(&twang(ID, vec![]))
            .unwrap();
        let s = Setup::new(twang(ID, vec![])).media(FakeMedia::real(dir.path()));
        OnDisk { library, dir, s }
    }

    /// The page, its editor open.
    fn edited(&self) -> Rig {
        let deps = TechniqueDetailDeps {
            repository: self.library.tech_repo().clone(),
            ..self.s.deps()
        };
        let (vm, next) = TechniqueDetailViewModel::new(deps);
        let mut rig = Rig::from_parts(vm, next);
        rig.settle();
        rig.vm.begin_media_draft();
        rig.vm.begin_edit();
        rig
    }

    /// Records an example: its file.
    fn record(&self, rig: &mut Rig) -> PathBuf {
        rig.call_settled(|vm| vm.start_example_recording());
        assert!(rig.vm.is_recording_example());
        let path = PathBuf::from(self.s.recorder.st().path.clone().unwrap());
        write_take(&path);
        path
    }

    /// The examples a launch finds after the power went now, and once more
    /// after that launch ended the same way.
    fn after_a_power_cut(&self) -> [Vec<String>; 2] {
        let disk = tempfile::tempdir().unwrap();
        copy_dir(self.dir.path(), disk.path());
        [(); 2].map(|()| {
            let launched = open(disk.path());
            assert!(launched.take_set_aside().is_empty(), "it found its place");
            let stored = launched.tech_repo().get_technique(ID).unwrap();
            stored
                .media
                .iter()
                .map(|m| {
                    assert!(Path::new(&m.path).is_file());
                    m.label.clone()
                })
                .collect()
        })
    }
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}

fn recovered() -> [Vec<String>; 2] {
    [(); 2].map(|()| vec!["Recording 1 (recovered)".to_string()])
}

fn nothing() -> [Vec<String>; 2] {
    [(); 2].map(|()| Vec::new())
}

#[test]
fn an_example_a_crash_or_a_power_cut_caught_before_its_save_comes_back_once() {
    let on_disk = OnDisk::new();
    let mut rig = on_disk.edited();
    let path = on_disk.record(&mut rig);
    assert_eq!(
        on_disk.after_a_power_cut(),
        recovered(),
        "while it recorded"
    );

    rig.call_settled(|vm| vm.stop_example_recording());
    let staged = rig.vm.effective_media();
    assert_eq!(staged.len(), 1);
    assert_eq!(Path::new(&staged[0].path), path, "staged where it is");
    assert_eq!(on_disk.after_a_power_cut(), recovered(), "stopped");

    // Saved, it is the technique's, and nothing is left to recover.
    let edited = rig.vm.technique().unwrap().clone();
    rig.take_answers();
    rig.call_settled(|vm| vm.save(edited));
    assert_eq!(rig.take_answers(), [Answer::Saved(true)]);
    let saved = [(); 2].map(|()| vec!["Recording 1".to_string()]);
    assert_eq!(on_disk.after_a_power_cut(), saved, "saved");
}

/// Dropped while it records, or once it is stopped: with the draft (Cancel,
/// or a quit's "Discard"), by its own Remove, or with the page.
#[test]
fn an_example_given_up_does_not_come_back() {
    type GiveUp = fn(&mut Rig);
    let discard: GiveUp = |rig| rig.call_settled(|vm| vm.discard_media_draft());
    let remove: GiveUp = |rig| {
        let id = rig.vm.effective_media()[0].id.clone();
        rig.call_settled(|vm| vm.remove_media(&id));
    };
    let leave: GiveUp = |rig| {
        rig.dispose();
        rig.settle();
    };
    for (what, stopped, give_up) in [
        ("discarded recording", false, discard),
        ("left recording", false, leave),
        ("discarded stopped", true, discard),
        ("removed", true, remove),
        ("left stopped", true, leave),
    ] {
        let on_disk = OnDisk::new();
        let mut rig = on_disk.edited();
        let path = on_disk.record(&mut rig);
        if stopped {
            rig.call_settled(|vm| vm.stop_example_recording());
        }
        assert_eq!(on_disk.after_a_power_cut(), recovered(), "{what}: before");
        // Another window's, or another edit's: not this page's to delete.
        let other = path.with_file_name("other.wav");
        fs::write(&other, b"not a recording").unwrap();

        give_up(&mut rig);
        assert!(!path.exists(), "{what}");
        assert!(other.exists(), "{what}: only its own");
        assert_eq!(on_disk.after_a_power_cut(), nothing(), "{what}");
    }
}

#[test]
fn giving_up_a_stopped_example_holds_the_quit_until_its_file_is_gone() {
    // Cut off before the delete, the quit left it for the next launch to
    // bring back.
    type GiveUp = fn(&mut Rig);
    let ways: [(&str, GiveUp); 3] = [
        ("discarded", |rig| {
            rig.call_settled(|vm| vm.discard_media_draft())
        }),
        ("removed", |rig| {
            let id = rig.vm.effective_media()[0].id.clone();
            rig.call_settled(|vm| vm.remove_media(&id));
        }),
        ("left", |rig| {
            rig.dispose();
            rig.settle();
        }),
    ];
    for (what, give_up) in ways {
        let on_disk = OnDisk::new();
        let mut rig = on_disk.edited();
        let path = on_disk.record(&mut rig);
        rig.call_settled(|vm| vm.stop_example_recording());
        rig.hold(JobKind::DeleteMedia);
        assert!(!on_disk.s.finalizer.has_active());
        give_up(&mut rig);
        assert!(path.exists() && on_disk.s.finalizer.has_active(), "{what}");
        rig.release(JobKind::DeleteMedia);
        assert!(
            !path.exists() && !on_disk.s.finalizer.has_active(),
            "{what}"
        );
    }
}

#[test]
fn a_save_that_fails_leaves_the_recording_where_the_next_launch_finds_it() {
    let s = Setup::new(twang(ID, vec![example("E1", "/tmp/e1.wav")]));
    let mut rig = s.loaded();
    rig.vm.begin_media_draft();
    rig.vm.begin_edit();
    assert!(rig.vm.unsaved_recordings().is_empty());
    rig.call_settled(|vm| vm.start_example_recording());
    let path = s.recorder.st().path.clone().unwrap();
    assert!(
        path.starts_with(&s.root().to_string_lossy().into_owned()),
        "in the library's folder: {path}"
    );
    rig.call_settled(|vm| vm.stop_example_recording());
    s.repo.st().fail_next_save = true;
    let edited = rig.vm.technique().unwrap().clone();
    rig.take_answers();
    rig.call_settled(|vm| vm.save(edited.clone()));
    assert_eq!(rig.take_answers(), [Answer::Saved(false)]);
    assert_eq!(rig.vm.unsaved_recordings(), [&*path]);
    assert!(Path::new(&path).exists());

    // Tried again once there is room.
    rig.call_settled(|vm| vm.save(edited));
    assert_eq!(rig.take_answers(), [Answer::Saved(true)]);
    assert!(rig.vm.unsaved_recordings().is_empty());
    assert_eq!(s.repo.technique().media.len(), 2);
}

/// A take the disk failed under, which cannot be read back now.
fn stopped_unreadable(s: &Setup, left: impl FnOnce(&Path)) -> (Rig, String) {
    let mut rig = s.loaded();
    rig.vm.begin_media_draft();
    rig.vm.begin_edit();
    rig.call_settled(|vm| vm.start_example_recording());
    let path = s.recorder.st().path.clone().unwrap();
    left(Path::new(&path));
    s.recorder.st().clean = false;
    rig.take_answers();
    rig.call_settled(|vm| vm.stop_example_recording());
    assert_eq!(rig.take_answers(), [Answer::ExampleStop(None)]);
    assert!(rig.vm.effective_media().is_empty(), "not staged");
    assert!(!rig.vm.saving_example());
    (rig, path)
}

#[test]
fn a_recording_that_cannot_be_read_is_kept_and_told_of_once() {
    // Its message named "a temporary folder", which macOS empties and no
    // launch looks through.
    let s = Setup::new(twang(ID, vec![]));
    let (mut rig, path) = stopped_unreadable(&s, write_take);
    assert_eq!(rig.vm.take_kept_recording().as_deref(), Some(&*path));
    assert_eq!(rig.vm.take_kept_recording(), None, "once");
    // It outlives the page, for the next launch to try again.
    rig.dispose();
    rig.settle();
    assert!(Path::new(&path).exists());
}

#[test]
fn a_file_that_is_no_recording_is_not_kept() {
    let s = Setup::new(twang(ID, vec![]));
    let (mut rig, path) = stopped_unreadable(&s, |path| fs::write(path, b"RIFF").unwrap());
    assert_eq!(rig.vm.take_kept_recording(), None);
    assert_eq!(
        rig.vm.recording_notice(),
        Some("Recording failed. The example couldn\u{2019}t be saved.")
    );
    assert!(!Path::new(&path).exists());
}

#[test]
fn an_edit_discarded_while_its_failed_take_is_read_takes_the_file_along() {
    let s = Setup::new(twang(ID, vec![])).analysis(Outcome::Fresh);
    let mut rig = s.loaded();
    rig.vm.begin_media_draft();
    rig.vm.begin_edit();
    rig.call_settled(|vm| vm.start_example_recording());
    let path = s.recorder.st().path.clone().unwrap();
    s.recorder.st().clean = false;
    rig.hold(JobKind::ValidateExample);
    rig.call_settled(|vm| vm.stop_example_recording());
    assert!(rig.vm.saving_example(), "being read");
    rig.call_settled(|vm| vm.discard_media_draft());

    rig.release(JobKind::ValidateExample);
    assert!(rig.vm.effective_media().is_empty(), "not staged");
    assert!(!Path::new(&path).exists());
    assert!(!s.finalizer.has_active());
}
