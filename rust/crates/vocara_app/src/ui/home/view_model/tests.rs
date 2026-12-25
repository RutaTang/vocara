//! The home view model: listing, create, delete, and the reload guards
//! (`list_remote_refresh_test.dart`'s and `list_read_failure_create_test.dart`'s
//! Home cases, over fakes as they were; the basics over the real repository).

use std::sync::Arc;

use super::*;
use crate::app::library::Library;
use crate::ui::home::testing::{remote_applied, summary, FakePractices};

fn titles(vm: &HomeViewModel) -> Vec<&str> {
    vm.projects().iter().map(|p| p.title.as_str()).collect()
}

fn ids(vm: &HomeViewModel) -> Vec<&str> {
    vm.projects().iter().map(|p| p.id.as_str()).collect()
}

/// Runs `effects` now and lands them, and so on for everything they start,
/// until nothing more runs.
fn settle(vm: &mut HomeViewModel, effects: impl IntoIterator<Item = Effect>) {
    let mut next: Vec<Effect> = effects.into_iter().collect();
    while let Some(effect) = next.pop() {
        next.extend(vm.land(effect.run()));
    }
}

/// A view model whose first read has landed.
fn loaded(repo: &Arc<FakePractices>) -> HomeViewModel {
    let (mut vm, first) = HomeViewModel::new(repo.clone(), finalizer());
    settle(&mut vm, Some(first));
    vm
}

/// A finalizer of the view model's own, with nothing landing.
fn finalizer() -> Arc<RecordingFinalizer> {
    Arc::new(RecordingFinalizer::for_testing())
}

fn remote_change() -> RemoteApplied {
    remote_applied(&[], &["a"], &[])
}

// ---------------------------------------------------------------- basics

#[test]
fn it_lists_creates_and_deletes_through_the_real_repository() {
    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    repo.create_practice("First").expect("create");
    repo.create_practice("Second").expect("create");

    let (mut vm, first) = HomeViewModel::new(repo.clone(), finalizer());
    assert!(vm.load().running(), "the first read starts on creation");
    assert!(vm.projects().is_empty());
    settle(&mut vm, Some(first));
    assert!(vm.load().completed());
    assert_eq!(titles(&vm), ["Second", "First"]);

    // A create lands its card on top at once.
    let create = vm.execute_create("Third".into());
    assert!(vm.create_project().running());
    settle(&mut vm, create);
    let Some(Ok(created)) = vm.create_project().result() else {
        panic!("created")
    };
    assert_eq!(created.title, "Third");
    assert_eq!(titles(&vm), ["Third", "Second", "First"]);

    // A delete takes its card off.
    let second = vm.projects()[1].id.clone();
    let delete = vm.execute_delete(second);
    settle(&mut vm, delete);
    assert!(vm.delete_project().completed());
    assert_eq!(titles(&vm), ["Third", "First"]);

    // And a fresh read agrees.
    let reload = vm.refresh();
    assert!(reload.is_some());
    settle(&mut vm, reload);
    assert_eq!(titles(&vm), ["Third", "First"]);
}

#[test]
fn a_command_drops_a_call_made_while_it_runs() {
    let repo = FakePractices::with(vec![summary("a", "A")]);
    let (mut vm, first) = HomeViewModel::new(repo.clone(), finalizer());
    assert!(vm.execute_load().is_none(), "the first read still runs");
    let delete = vm.execute_delete("a".into());
    assert!(delete.is_some());
    assert!(vm.execute_delete("a".into()).is_none());
    let create = vm.execute_create("New".into());
    assert!(create.is_some());
    assert!(vm.execute_create("Other".into()).is_none());
    settle(&mut vm, Some(first));
    settle(&mut vm, delete);
    settle(&mut vm, create);
    assert_eq!(repo.state().deletes, 1);
    assert_eq!(repo.state().creates, 1);
}

#[test]
fn a_failed_create_or_delete_keeps_the_list_and_reports_its_error() {
    let repo = FakePractices::with(vec![summary("a", "A")]);
    let mut vm = loaded(&repo);
    repo.state().uncreatable = true;
    repo.state().undeletable = true;
    let create = vm.execute_create("New".into());
    settle(&mut vm, create);
    assert!(vm.create_project().error());
    let delete = vm.execute_delete("a".into());
    settle(&mut vm, delete);
    assert!(vm.delete_project().error());
    assert_eq!(ids(&vm), ["a"]);
    assert!(vm.clear_create_result().is_none());
    assert!(vm.clear_delete_result().is_none());
    assert!(vm.create_project().result().is_none());
    assert!(vm.delete_project().result().is_none());
}

#[test]
fn a_rename_saves_the_title_and_a_blank_or_failed_one_keeps_it() {
    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    let p = repo.create_practice("Frist").expect("create");
    let (mut vm, first) = HomeViewModel::new(repo.clone(), finalizer());
    settle(&mut vm, Some(first));
    assert!(
        vm.execute_rename(p.id.clone(), "   ".into()).is_none(),
        "blank"
    );
    let rename = vm.execute_rename(p.id.clone(), " First ".into());
    assert!(vm.renaming(&p.id));
    settle(&mut vm, rename);
    assert!(!vm.renaming(&p.id) && !vm.rename_failed());
    assert_eq!(titles(&vm), ["First"]);
    assert_eq!(repo.get_practice(&p.id).expect("kept").title, "First");
    // Saved through the store: the interpretation it had stays.
    assert_eq!(
        repo.get_practice(&p.id).expect("kept").versions.len(),
        p.versions.len()
    );
    // A practice gone meanwhile: an error, the card as it was.
    let fake = FakePractices::with(vec![summary("a", "A")]);
    let mut vm = loaded(&fake);
    let rename = vm.execute_rename("a".into(), "B".into());
    assert_eq!(titles(&vm), ["B"], "shown while it runs");
    let landed = rename.expect("a rename").run();
    let owed = vm.land(landed);
    assert!(vm.rename_failed());
    assert_eq!(titles(&vm), ["A"]);
    settle(&mut vm, owed);
    assert_eq!(titles(&vm), ["A"]);
    assert!(vm.clear_rename_result().is_none());
    assert!(!vm.rename_failed());
}

// A renamed card was held in its place only once its rename landed: a list
// read landing first (a remote change while the rename saved) put the card
// on top, as the store lists it, and the rename's landing put it back. It
// is held from the rename's start.
#[test]
fn a_renamed_card_holds_its_place_from_the_renames_start() {
    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    let typo = repo.create_practice("Frist").expect("create");
    repo.create_practice("Later").expect("create");
    let (mut vm, first) = HomeViewModel::new(repo.clone(), finalizer());
    settle(&mut vm, Some(first));
    assert_eq!(titles(&vm), ["Later", "Frist"]);
    let rename = vm
        .execute_rename(typo.id.clone(), "First".into())
        .expect("a rename");
    // The rename saves; a remote change's read, after it, lands first.
    let renamed = rename.run();
    let read = vm.on_remote_applied(&remote_change()).expect("a load");
    let owed = vm.land(read.run());
    assert!(owed.is_empty());
    assert_eq!(titles(&vm), ["Later", "First"], "where it was");
    let owed = vm.land(renamed);
    settle(&mut vm, owed);
    assert_eq!(titles(&vm), ["Later", "First"]);
    vm.release_order();
    assert_eq!(titles(&vm), ["First", "Later"], "Home shown again");
}

// A rename that fails changes nothing: its card goes where the store lists
// it again, not held there until Home is shown again.
#[test]
fn a_failed_rename_gives_its_cards_place_up() {
    let mut a = summary("a", "A");
    a.updated_at = DateTime::local_ymd(2026, 1, 2);
    let repo = FakePractices::with(vec![a, summary("b", "B")]);
    let mut vm = loaded(&repo);
    // Renamed here (which the fake refuses), changed on another device.
    let rename = vm
        .execute_rename("b".into(), "Bee".into())
        .expect("a rename");
    repo.state().practices[1].updated_at = DateTime::local_ymd(2026, 1, 3);
    repo.state().practices.swap(0, 1);
    let read = vm.on_remote_applied(&remote_change()).expect("a load");
    let owed = vm.land(read.run());
    assert!(owed.is_empty());
    assert_eq!(ids(&vm), ["a", "b"], "held while the rename runs");
    let owed = vm.land(rename.run());
    assert!(vm.rename_failed());
    settle(&mut vm, owed);
    assert_eq!(ids(&vm), ["b", "a"], "as the store lists them");
}

// This build writes a practice's timeline only along with a change to the
// rest of its row, so audio added since left the stored one short of it: an
// older build, which grows a stored timeline that is unset or short of the
// audio on open, then wrote the whole row for that alone, over whatever
// another device had changed in it meanwhile. A rename on Home writes the
// row anyway, and the timeline now goes with it.
#[test]
fn a_rename_on_home_writes_a_timeline_no_older_build_would_grow() {
    use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
    use vocara_model::util::dart_date_time::DateTime;
    use vocara_model::util::id::new_id;

    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    let dir = tempfile::tempdir().expect("a source folder");
    let source = dir.path().join("backing.wav");
    std::fs::write(&source, b"backing").expect("a source file");
    let with_backing = |title: &str, timeline_duration_ms: i64| {
        let created = repo.create_practice(title).expect("create");
        let backing = AudioTrack::new(
            new_id(),
            AudioTrackKind::Accompaniment,
            "Backing",
            DateTime::now(),
        )
        .with_audio(source.to_string_lossy().into_owned(), 0, 24_000, Vec::new());
        repo.save_practice(&SongPractice {
            accompaniment: Some(Arc::new(backing)),
            timeline_duration_ms,
            ..created
        })
        .expect("saved")
    };
    // What an older build does on open: an unset timeline, or one short of
    // the audio, grows (and the row is written).
    let older_build_grows = |p: &SongPractice| {
        p.timeline_duration_ms <= 0 || p.timeline_duration_ms < p.content_end_ms()
    };
    let short = with_backing("Short", 0);
    let long = with_backing("Long", 60_000);
    assert!(older_build_grows(&short));
    let (mut vm, first) = HomeViewModel::new(repo.clone(), finalizer());
    settle(&mut vm, Some(first));
    for (p, title) in [(&short, "Short, renamed"), (&long, "Long, renamed")] {
        let rename = vm.execute_rename(p.id.clone(), title.into());
        settle(&mut vm, rename);
    }
    let short = repo.get_practice(&short.id).expect("kept");
    assert_eq!(short.title, "Short, renamed");
    assert_eq!(
        short.timeline_duration_ms,
        24_000 + 3600,
        "what the practice opens on"
    );
    assert!(!older_build_grows(&short));
    // One already past the audio is left as it was.
    let long = repo.get_practice(&long.id).expect("kept");
    assert_eq!(long.title, "Long, renamed");
    assert_eq!(long.timeline_duration_ms, 60_000);
}

/// Practice `p` of `repo` as its page read it, and the save that page then
/// lands: the take it stopped, sung past the timeline's end, lengthened
/// it.
fn landing_save(
    repo: &Arc<dyn vocara_store::repositories::SongPracticeRepository>,
    p: &SongPractice,
) -> impl FnOnce() -> SongPractice {
    let read = repo.load_practice(&p.id).expect("load");
    let repo = Arc::clone(repo);
    move || {
        let longer = SongPractice {
            timeline_duration_ms: read.aggregate.timeline_duration_ms + 60_000,
            ..read.aggregate.clone()
        };
        repo.save_practice_with_base(&longer, &read.base_hashes)
            .expect("the landing save")
            .aggregate
    }
}

// A rename on Home waited for what was landing on its practice with no
// limit, and one rename ran at a time: renaming another practice meanwhile
// closed its dialog and kept its title, with no word said.
#[test]
fn a_practices_rename_runs_while_anothers_waits_on_a_long_landing() {
    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    let a = repo.create_practice("Frist").expect("create");
    let b = repo.create_practice("Secnod").expect("create");
    let finalizer = finalizer();
    let (mut vm, first) = HomeViewModel::new(repo.clone(), Arc::clone(&finalizer));
    settle(&mut vm, Some(first));
    // A's take still lands (stopped on its page, then Back).
    let landing = finalizer.begin_landing(&a.id);
    let land = landing_save(&repo, &a);
    let waiting = vm
        .execute_rename(a.id.clone(), "First".into())
        .expect("A's");
    let waiting = std::thread::spawn(move || waiting.run());
    let rename = vm.execute_rename(b.id.clone(), "Second".into());
    assert!(rename.is_some(), "B's runs meanwhile");
    settle(&mut vm, rename);
    assert_eq!(repo.get_practice(&b.id).expect("kept").title, "Second");
    // A's card shows its title meanwhile, a list read since too; the store
    // takes it once the take has landed.
    assert_eq!(titles(&vm), ["Second", "First"]);
    assert_eq!(repo.get_practice(&a.id).expect("kept").title, "Frist");
    assert!(vm.renaming(&a.id));
    let landed = land();
    drop(landing);
    let renamed = waiting.join().expect("A's lands");
    let owed = vm.land(renamed);
    settle(&mut vm, owed);
    let stored = repo.get_practice(&a.id).expect("kept");
    assert_eq!(stored.title, "First");
    assert_eq!(stored.timeline_duration_ms, landed.timeline_duration_ms);
    assert_eq!(
        titles(&vm),
        ["First", "Second"],
        "the most recently changed"
    );
    assert!(!vm.rename_failed());
}

// The practice's page opens past a short grace on what is stored, but
// holds its edits until what is landing has landed; a rename on Home does
// too, and asked for again meanwhile, the last title is saved after it.
#[test]
fn a_rename_past_the_landing_grace_shows_at_once_and_saves_after_the_landing() {
    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    let p = repo.create_practice("Frist").expect("create");
    let finalizer = finalizer();
    let (mut vm, first) = HomeViewModel::new(repo.clone(), Arc::clone(&finalizer));
    settle(&mut vm, Some(first));
    let landing = finalizer.begin_landing(&p.id);
    let land = landing_save(&repo, &p);
    let rename = vm
        .execute_rename(p.id.clone(), "First".into())
        .expect("a rename");
    assert_eq!(titles(&vm), ["First"], "shown at once");
    let waiting = std::thread::spawn(move || rename.run());
    assert!(
        vm.execute_rename(p.id.clone(), "The First".into())
            .is_none(),
        "saved after the one under way"
    );
    assert_eq!(titles(&vm), ["The First"]);
    // Past the page's grace (300 ms) the take still lands, and a list read
    // keeps showing the title.
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert!(!waiting.is_finished(), "the save waits for the landing");
    let reload = vm.refresh();
    assert!(reload.is_some(), "a rename holds no list read");
    settle(&mut vm, reload);
    assert_eq!(titles(&vm), ["The First"]);
    let landed = land();
    drop(landing);
    let renamed = waiting.join().expect("it lands");
    let next = vm.land(renamed);
    assert!(vm.renaming(&p.id), "the last title asked for runs");
    assert_eq!(titles(&vm), ["The First"]);
    settle(&mut vm, next);
    let stored = repo.get_practice(&p.id).expect("kept");
    assert_eq!(stored.title, "The First");
    assert_eq!(stored.timeline_duration_ms, landed.timeline_duration_ms);
    assert_eq!(titles(&vm), ["The First"]);
    assert!(!vm.renaming(&p.id) && !vm.rename_failed());
}

// A rename, then Cmd+Q at once: the card showed the new title, and the next
// launch the old one. The quit waits for it, and for the one asked for while
// it ran.
#[test]
fn a_quit_waits_for_a_rename() {
    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    let p = repo.create_practice("Frist").expect("create");
    let finalizer = finalizer();
    let (mut vm, first) = HomeViewModel::new(repo.clone(), Arc::clone(&finalizer));
    settle(&mut vm, Some(first));
    assert!(!finalizer.has_active());
    let rename = vm
        .execute_rename(p.id.clone(), "First".into())
        .expect("a rename");
    assert!(finalizer.has_active(), "from its start");
    assert!(vm
        .execute_rename(p.id.clone(), "The First".into())
        .is_none());
    let next = vm.land(rename.run());
    assert_eq!(repo.get_practice(&p.id).expect("kept").title, "First");
    assert!(
        finalizer.has_active(),
        "the last title asked for is to come"
    );
    settle(&mut vm, next);
    assert_eq!(repo.get_practice(&p.id).expect("kept").title, "The First");
    assert!(!finalizer.has_active());
}

#[test]
fn nothing_more_starts_once_disposed() {
    let repo = FakePractices::with(vec![summary("a", "A")]);
    let mut vm = loaded(&repo);
    vm.dispose();
    assert!(vm.refresh().is_none());
    assert!(vm.on_remote_applied(&remote_change()).is_none());
}

// ------------------------------------------- list_remote_refresh_test (Home)
//
// Home keeps its list fresh as the library does. It had none of the
// library's guards: a remote rename landing during a load was dropped, a
// read taken before a delete brought the card back, and the reload on
// return was dropped behind a running load.

fn held_repo() -> (Arc<FakePractices>, HomeViewModel) {
    let repo = FakePractices::with(vec![summary("a", "Old"), summary("b", "B")]);
    let vm = loaded(&repo);
    (repo, vm)
}

#[test]
fn a_remote_change_landing_during_a_load_is_loaded_after_it() {
    let (repo, mut vm) = held_repo();
    let held = vm.refresh().expect("a load");
    assert!(vm.load().running());
    let read = held.run(); // read now, returned when let go
    repo.state().practices = vec![summary("a", "New"), summary("b", "B")];
    assert!(
        vm.on_remote_applied(&remote_change()).is_none(),
        "held while the load runs"
    );
    let owed = vm.land(read);
    assert!(!owed.is_empty(), "the remote change is loaded after it");
    settle(&mut vm, owed);
    assert_eq!(titles(&vm), ["New", "B"]);
}

#[test]
fn a_load_read_before_a_delete_does_not_bring_the_card_back() {
    let (_repo, mut vm) = held_repo();
    let held = vm.on_remote_applied(&remote_change()).expect("a load");
    assert!(vm.load().running());
    let read = held.run(); // still holds "a"
    let delete = vm.execute_delete("a".into());
    settle(&mut vm, delete);
    assert_eq!(ids(&vm), ["b"]);
    // The older read lands.
    let owed = vm.land(read);
    assert_eq!(ids(&vm), ["b"]);
    settle(&mut vm, owed);
    assert_eq!(ids(&vm), ["b"]);
}

#[test]
fn a_return_from_a_practice_while_a_load_runs_loads_again_after_it() {
    let (repo, mut vm) = held_repo();
    let held = vm.on_remote_applied(&remote_change()).expect("a load");
    let read = held.run();
    repo.state().practices = vec![summary("a", "Renamed there"), summary("b", "B")];
    assert!(vm.refresh().is_none(), "dropped as re-entry, but owed");
    let owed = vm.land(read);
    settle(&mut vm, owed);
    assert_eq!(titles(&vm), ["Renamed there", "B"]);
}

// Regression: Home filtered on the practices TABLE, and a take recorded on
// another device ships only tracks/clips/notes rows — the card's take and
// note counts never refreshed.
#[test]
fn home_reloads_when_a_remote_page_carries_only_a_practices_takes_and_notes() {
    let repo = FakePractices::with(Vec::new());
    let mut vm = loaded(&repo);
    assert_eq!(repo.state().summary_reads, 1);

    let reload = vm.on_remote_applied(&remote_applied(
        &[("tracks", "TR1"), ("practice_notes", "N1")],
        &["P1"],
        &[],
    ));
    settle(&mut vm, reload);
    assert_eq!(repo.state().summary_reads, 2);

    // A page touching no practice at all still leaves Home alone.
    let reload = vm.on_remote_applied(&remote_applied(&[("technique_media", "M1")], &[], &["T1"]));
    assert!(reload.is_none());
    assert_eq!(repo.state().summary_reads, 2);
}

// --------------------------------- list_read_failure_create_test (Home)
//
// Home shows its read error only over an empty list. A create after a failed
// read added its card to the list never read: the error gave way to that one
// card, every later read failed too, and the rest of the library looked lost.

fn unreadable() -> Arc<FakePractices> {
    let repo = FakePractices::with(vec![PracticeSummary {
        updated_at: vocara_model::util::dart_date_time::DateTime::local_ymd(2026, 6, 20),
        ..summary("P1", "Kept")
    }]);
    repo.state().unreadable = true;
    repo
}

#[test]
fn home_keeps_its_read_error_over_a_practice_created_after_it() {
    let repo = unreadable();
    let mut vm = loaded(&repo);
    assert!(vm.load().error());

    let create = vm.execute_create("New".into());
    settle(&mut vm, create);
    assert!(matches!(vm.create_project().result(), Some(Ok(_))));
    assert!(vm.projects().is_empty(), "the error still shows");

    repo.state().unreadable = false;
    let reload = vm.refresh();
    settle(&mut vm, reload);
    assert_eq!(titles(&vm), ["New", "Kept"]);
}

// The guard also let a create through while the first read still ran (its
// error not yet known): that read and the one the create owed then failed,
// and the one new card stood in for the whole library.
#[test]
fn home_shows_no_lone_new_card_when_the_read_it_overtook_fails() {
    let repo = unreadable();
    let (mut vm, first) = HomeViewModel::new(repo.clone(), finalizer());
    assert!(vm.load().running());
    let create = vm.execute_create("New".into());
    settle(&mut vm, create);
    settle(&mut vm, Some(first));
    assert!(vm.load().error());
    assert!(vm.projects().is_empty(), "the error still shows");
    assert_eq!(repo.state().summary_reads, 2, "the create owed a read");
}
