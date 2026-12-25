//! A library that was damaged once. Whole again, it doesn't tell what it
//! lost: nothing in it is removed, and no audio moved, until the user has
//! answered a repair.

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use rusqlite::Connection;
use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::id::new_id;
use vocara_services::audio_edit_service::AudioEditService;
use vocara_services::audio_file_service::AudioFileService;
use vocara_services::local_storage_service::LocalStorageService;
use vocara_services::persistence::{LibraryTrouble, Persistence, RepairOutcome, Repairs};
use vocara_store::db::disagreement::Changed;
use vocara_store::db::hold;
use vocara_store::db::library_check::{set_debug_at_step, LibraryCheck};
use vocara_store::db::schema::SYNCED_TABLES;
use vocara_store::repositories::{SongPracticeRepository, TechniqueRepository};
use vocara_store::Error;

use crate::damaged_library::*;
use crate::support::*;

/// The song with the most takes.
fn main_song(p: &Persistence) -> String {
    let songs = listed(p).into_iter();
    songs.max_by_key(|(_, takes)| *takes).unwrap().0
}

/// Records takes of so many [samples] each, one save after the other, and
/// returns their audio in the pool.
fn record(p: &Persistence, samples: &[usize]) -> Vec<PathBuf> {
    let imports = tempfile::tempdir().unwrap();
    let id = main_song(p);
    for n in samples {
        let file = imports.path().join(format!("{n}.wav"));
        write(&file, &mono_wav(*n));
        let take = AudioTrack::new(new_id(), AudioTrackKind::Vocal, "New take", DateTime::now());
        let take = take.with_audio(text(&file), 0, 100, vec![0.5; 1000]);
        let mut song = reload(p, &id);
        song.vocal_tracks.push(Arc::new(take));
        p.song_repo().save_practice(&song).unwrap();
    }
    // Past the sweep's day of grace for a save under way.
    p.db()
        .execute("UPDATE assets SET created_at = 1, updated_at = 1", [])
        .unwrap();
    let takes = reload(p, &id).vocal_tracks;
    let new = takes[takes.len() - samples.len()..].iter();
    new.map(|t| PathBuf::from(&t.primary_clip().unwrap().audio_file_path))
        .collect()
}

/// A library, and its file from before the last eight takes were recorded.
/// Theirs are the last of its audio.
fn evolved() -> (Library, Vec<u8>) {
    let mut library = Library::of_everything();
    let old = library.healthy.clone();
    let p = boot(library.root());
    let new = record(&p, &[500, 501, 502, 503, 504, 505, 506, 507]);
    p.close().unwrap();
    library.healthy = library.file();
    library.in_use.extend(new);
    (library, old)
}

/// The library's file with the pages of [btrees] as [old] had them: a drive
/// lost the last writes to those.
fn with_old_pages(library: &Library, old: &[u8], btrees: &[&str]) -> Vec<u8> {
    library.replace(&library.healthy);
    let mut file = library.healthy.clone();
    for at in btrees.iter().flat_map(|btree| library.pages(btree)) {
        let page = at..at + library.page_size;
        if page.end <= old.len() {
            file[page.clone()].copy_from_slice(&old[page]);
        }
    }
    file
}

/// Changes rows of [table] by [sql], and none of its indexes.
fn change_the_table_alone(library: &Library, table: &str, sql: &str) {
    library.change(sql);
    let file = with_old_pages(library, &library.file(), &[table]);
    library.replace(&file);
}

/// Every audio file of the library that has gone from its place.
fn moved(library: &Library) -> Vec<&PathBuf> {
    library.in_use.iter().filter(|f| !f.exists()).collect()
}

fn told(p: &Persistence) -> vocara_store::db::hold::Mended {
    match p.take_trouble() {
        Some(LibraryTrouble::WasDamaged(mended)) => mended,
        other => panic!("{other:?}"),
    }
}

/// The first value that [sql] finds.
fn text_of(p: &Persistence, sql: &str) -> String {
    p.db().query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Empties [index] of the library that [p] has open, so that no row is found
/// by it.
fn empty_while_open(library: &Library, p: &Persistence, index: &str) {
    let mut emptied = vec![0; library.page_size];
    emptied[0] = 0x0A; // A leaf of an index, with no entries.
    emptied[5..7].copy_from_slice(&(library.page_size as u16).to_be_bytes());
    for at in library.pages(index) {
        library.turn_bad_while_open(p, at, &emptied);
    }
}

// The rows of the newest takes were lost with their index entries, which
// nothing in the library tells of once it is mended; their audio went to the
// trash at the same launch.
#[test]
fn takes_lost_from_the_table_and_its_indexes_keep_their_audio_until_the_user_says_so() {
    let (library, old) = evolved();
    let with_old = |other| {
        let clips = ["clips", "sqlite_autoindex_clips_1", "ix_clips_track"];
        with_old_pages(&library, &old, &[&clips[..], &[other]].concat())
    };
    let newest = "SELECT rowid FROM clips ORDER BY rowid DESC LIMIT 8";
    let lost = format!("DELETE FROM clips WHERE rowid IN ({newest})");
    library.change(&lost);
    let logged = library.file();
    library.change(&format!(
        "DELETE FROM oplog WHERE entity_id IN (SELECT id FROM clips WHERE rowid IN ({newest})); \
         UPDATE sqlite_sequence SET seq = (SELECT MAX(seq) FROM oplog); {lost}"
    ));
    let without_a_sign = library.file();
    for (other, file, damaged) in [
        (
            "a cache",
            with_old("sqlite_autoindex_waveform_cache_1"),
            true,
        ),
        ("the songs", with_old("practices"), true),
        ("the log of changes", logged, true),
        ("no sign", without_a_sign, false),
    ] {
        library.replace(&file);
        for launch in 1..=2 {
            drop(boot(library.root()));
            assert_eq!(moved(&library), Vec::<&PathBuf>::new(), "{other} {launch}");
            assert_eq!(library.is_held(), damaged, "{other}");
        }
        let p = boot(library.root());
        let mut repairs = asked(&p);
        if !repairs.changed.is_empty() {
            let more = p.repair_library(Some(&repairs)).unwrap();
            let RepairOutcome::Asks { repairs: more, .. } = more else {
                panic!("{other}: {more:?}");
            };
            repairs = more;
        }
        // It names the audio, and moves nothing until the answer.
        let lost: Vec<&PathBuf> = library.in_use.iter().rev().take(8).collect();
        let loose = &repairs.loose.files;
        assert!(lost.iter().all(|f| loose.contains(f)), "{other}: {loose:?}");
        assert_eq!(library.is_held(), damaged, "{other}");
        assert_eq!(moved(&library).len(), 0, "{other}");
        repair_agreed(&p, &repairs);
        assert_eq!(moved(&library).len(), 8, "{other}");
        assert!(!library.is_held(), "{other}");
        drop(p);
        library.put_back();
    }
}

// The indexes tell of it as long as they aren't made again.
#[test]
fn a_row_that_only_the_indexes_still_have_is_said_to_be_missing() {
    let library = Library::of_everything();
    let mut mended = 0;
    for table in SYNCED_TABLES {
        library.lose_the_newest_row(table);
        let p = boot(library.root());
        assert!(moved(&library).is_empty() && library.is_held(), "{table}");
        match p.take_trouble() {
            // Where other pages took over some of its rows, without that.
            Some(LibraryTrouble::Damaged) => {}
            Some(LibraryTrouble::WasDamaged(what)) if what.may_lack => mended += 1,
            other => panic!("{table}: {other:?}"),
        }
    }
    assert!(mended >= 5, "{mended}");
}

// Whether the last thing done to these takes was that they were brought back
// is in no index. Their clips' page had the row as deleted still.
#[test]
fn takes_whose_undone_deletion_a_lost_write_did_again_are_put_back() {
    let mut library = Library::of_everything();
    let dated = |p: &Persistence, at: &str| {
        // Before the sweep's day of grace, or in it.
        let sql = format!("UPDATE assets SET created_at = {at}, updated_at = {at}");
        p.db().execute(&sql, []).unwrap();
    };
    let p = boot(library.root());
    let song = main_song(&p);
    let mut without = reload(&p, &song);
    let taken: Vec<_> = without.vocal_tracks.drain(10..14).collect();
    p.song_repo().save_practice(&without).unwrap();
    dated(&p, "unixepoch() * 1000");
    p.close().unwrap();
    let old = library.file();
    let p = boot(library.root());
    let mut again = reload(&p, &song);
    for take in taken {
        again.vocal_tracks.insert(10, take);
    }
    p.song_repo().save_practice(&again).unwrap();
    dated(&p, "1");
    let songs = listed(&p);
    p.close().unwrap();
    library.healthy = library.file();
    drop(boot(library.root()));
    assert!(library.has_all_its_audio() && !library.is_held());
    library.healthy = library.file();

    // One page at a time, whatever it is of.
    let (mut put_back, mut mended) = (0, 0);
    for btree in library.found("SELECT DISTINCT name FROM dbstat") {
        library.replace(&library.healthy);
        for at in library.pages(&btree) {
            let page = at..at + library.page_size;
            if page.end > old.len() || old[page.clone()] == library.healthy[page.clone()] {
                continue;
            }
            let what = format!("{btree} at {at}");
            // Of the assets only the dates differ.
            let is_told = SYNCED_TABLES.contains(&&*btree) && btree != "assets";
            library.damage(at, &old[page]);
            for launch in 1..=2 {
                let p = boot(library.root());
                let trouble = p.take_trouble();
                assert!(moved(&library).is_empty(), "{what}, {launch}: {trouble:?}");
                assert!(library.is_held() || !is_told, "{what}, {launch}");
                assert!(trouble.is_some() || !is_told, "{what}, {launch}");
                let damaged = matches!(trouble, Some(LibraryTrouble::Damaged));
                assert!(!damaged, "{what}, {launch}: {trouble:?}");
                mended += usize::from(matches!(trouble, Some(LibraryTrouble::WasDamaged(_))));
            }
            let p = boot(library.root());
            let mut answered = p.repair_library(None).unwrap();
            while let RepairOutcome::Asks { repairs, .. } = answered {
                put_back += repairs.changed.len();
                // The date alone is no last write that the log has.
                let clear = |row: &Changed| row.can_be_put_back() || row.said.contains("song");
                assert!(repairs.changed.iter().all(clear), "{what}: {repairs:?}");
                assert_eq!((repairs.removals(), repairs.cleared), (0, 0), "{what}");
                answered = p.repair_library(Some(&repairs)).unwrap();
            }
            assert_eq!(listed(&p), songs, "{what}");
            let takes = reload(&p, &song).vocal_tracks;
            assert!(takes.iter().all(|t| !t.clips.is_empty()), "{what}");
            drop(p);
            // It has told once.
            let p = boot(library.root());
            assert_eq!(p.take_trouble(), None, "{what}");
            assert!(library.has_all_its_audio() && !library.is_held(), "{what}");
        }
    }
    // Each take, and its clip.
    assert!(put_back >= 8 && mended >= 10, "{put_back} {mended}");

    // With the takes deleted again, a repair took their markers for those of
    // deleted takes, and removed them unasked.
    let marked = "SELECT COUNT(*) FROM technique_markers WHERE deleted_at IS NULL";
    let markers = library.read(&marked.replace("COUNT(*)", "CAST(COUNT(*) AS TEXT)"));
    let of_takes = ["tracks", "ix_tracks_practice", "sqlite_autoindex_tracks_1"];
    let log = library.found(
        "SELECT name FROM sqlite_schema WHERE rootpage AND tbl_name IN ('oplog', 'sqlite_sequence')",
    );
    for with in [Vec::new(), log] {
        let btrees = of_takes.into_iter().chain(with.iter().map(String::as_str));
        let file = with_old_pages(&library, &old, &btrees.collect::<Vec<_>>());
        library.replace(&file);
        for launch in 1..=2 {
            let p = boot(library.root());
            let trouble = p.take_trouble();
            assert!(
                moved(&library).is_empty(),
                "{with:?}, {launch}: {trouble:?}"
            );
            assert!(trouble.is_some() && library.is_held(), "{with:?}, {launch}");
        }
        let p = boot(library.root());
        let repairs = asked(&p);
        assert_eq!(count(&p, marked, &[]).to_string(), markers, "{with:?}");
        if with.is_empty() {
            assert_eq!(repairs.changed.len(), 4, "{repairs:?}");
            p.repair_library(Some(&repairs)).unwrap();
            assert_eq!(count(&p, marked, &[]).to_string(), markers);
            assert_eq!(listed(&p), songs);
        }
    }

    // The other way round: with only these written, the clips are as old as the
    // log, and that is older than the takes, or has fewer entries than SQLite
    // counted.
    for btree in ["tracks", "sqlite_sequence"] {
        library.replace(&library.healthy);
        let mut file = old.clone();
        for at in library.pages(btree) {
            let page = at..at + library.page_size;
            file[page.clone()].copy_from_slice(&library.healthy[page]);
        }
        library.replace(&file);
        let db = Connection::open(db_path(library.root())).unwrap();
        db.execute_batch("UPDATE assets SET created_at = 1, updated_at = 1")
            .unwrap();
        db.close().unwrap();
        for launch in 1..=2 {
            let p = boot(library.root());
            assert!(moved(&library).is_empty(), "{btree}, {launch}");
            let lacks = told(&p).may_lack && library.is_held();
            assert!(lacks, "{btree}, {launch}");
        }
        let p = boot(library.root());
        let repairs = asked(&p);
        assert_eq!(repairs.loose.files.len(), 4, "{btree}: {repairs:?}");
        assert!(moved(&library).is_empty(), "{btree}");
    }
}

// What its log has can be read from its end as well.
#[test]
fn a_damaged_log_still_tells_of_a_write_that_was_lost() {
    let mut library = Library::of_everything();
    let p = boot(library.root());
    let song = main_song(&p);
    let whole = reload(&p, &song);
    let mut without = whole.clone();
    without.vocal_tracks.drain(10..14);
    p.song_repo().save_practice(&without).unwrap();
    let settled = "PRAGMA wal_checkpoint(TRUNCATE)";
    p.db().query_row(settled, [], |_| Ok(())).unwrap();
    let old = library.file();
    p.song_repo().save_practice(&whole).unwrap();
    // As many as fill some pages after it.
    for n in 0..60 {
        let named = "INSERT INTO oplog (entity_table, entity_id, op, hlc_packed, payload_hash, \
                     created_at) SELECT 'practices', id, 'update', hlc_packed, ?, 1 FROM practices";
        p.db().execute(named, [format!("{n:0200}")]).unwrap();
    }
    p.close().unwrap();
    library.healthy = library.file();
    let mut file = with_old_pages(&library, &old, &["clips"]);
    let first = library.pages("oplog")[1];
    file[first..first + library.page_size].fill(0);
    library.replace(&file);
    let p = boot(library.root());
    let trouble = p.take_trouble();
    assert!(
        matches!(&trouble, Some(LibraryTrouble::Changed(rows)) if rows.len() == 4),
        "{trouble:?}"
    );
}

// The rows that they were of are gone as well, so none is logged again.
#[test]
fn entries_that_the_log_lost_are_told_of_once() {
    let library = Library::of_everything();
    let log = SYNCED_TABLES.iter().map(|table| {
        format!(
            "INSERT INTO oplog (entity_table, entity_id, op, hlc_packed, payload_hash, created_at) \
             SELECT '{table}', id, 'update', hlc_packed, '', 1 FROM {table} \
             WHERE id NOT IN (SELECT entity_id FROM oplog); "
        )
    });
    let lost = "UPDATE sqlite_sequence SET seq = seq + 5 WHERE name = 'oplog'";
    library.change(&(log.collect::<String>() + lost));
    let p = boot(library.root());
    assert!(told(&p).may_lack);
    p.trouble_told();
    drop(p);
    let p = boot(library.root());
    assert_eq!(p.take_trouble(), None);
    assert!(library.is_held() && moved(&library).is_empty());
}

// Of a checkpoint cut short with the rest lost, there was no other sign than
// a page that nothing uses: the newest takes' rows were in it.
#[test]
fn pages_that_nothing_uses_hold_a_library() {
    let (library, old) = evolved();
    let size = library.page_size;
    let page = |file: &[u8], n: usize| file.get(n * size..(n + 1) * size).map(<[u8]>::to_vec);
    let pages = library.healthy.len() / size;
    let changed: Vec<usize> = (0..pages)
        .filter(|n| page(&old, *n) != page(&library.healthy, *n))
        .collect();
    let mut held = 0;
    for cut in 1..changed.len() {
        let mut file = library.healthy.clone();
        for n in &changed[cut..] {
            let at = n * size..(n + 1) * size;
            let before = page(&old, *n).unwrap_or_else(|| vec![0; size]);
            file[at].copy_from_slice(&before);
        }
        library.replace(&file);
        let _ = fs::remove_dir_all(library.root().join("backups"));
        for _ in 1..=2 {
            // One that can't be read at all is refused, and left alone.
            if boot_with(library.root(), fake_analyze(), None).is_ok() {
                held += usize::from(library.is_held());
            }
            assert_eq!(moved(&library), Vec::<&PathBuf>::new(), "cut at {cut}");
        }
    }
    assert!(held > 0);
}

/// Flips a bit in the header of one row of [table], the one [rowid], whose
/// byte for a value is [from] and then [to], where that has [sql] find
/// "yes". One flipped bit does all of this.
fn turn(library: &Library, table: &str, rowid: &str, (from, to): (u8, u8), sql: &str) {
    assert_eq!((from ^ to).count_ones(), 1);
    let id = library.read(&format!("SELECT id FROM {table} WHERE rowid = ({rowid})"));
    for at in library.pages(table) {
        let page = &library.healthy[at..at + library.page_size];
        // The header is right before the id, the row's first value.
        let rows = page.windows(id.len()).enumerate();
        for (row, _) in rows.filter(|(_, held)| *held == id.as_bytes()) {
            for b in (row.saturating_sub(40)..row).filter(|b| page[*b] == from) {
                library.damage(at + b, &[to]);
                let db = Connection::open(db_path(library.root())).unwrap();
                let is = db.query_row(sql, [], |r| r.get::<_, String>(0));
                drop(db);
                if is.is_ok_and(|is| is == "yes") {
                    library.damage(at + b, &[to]);
                    return;
                }
            }
        }
    }
    panic!("no such bit in {table}");
}

/// The live row of [table] that the song with the takes has first.
fn a_row(table: &str) -> String {
    match table {
        "practices" => "SELECT p.rowid FROM practices p JOIN tracks t ON t.practice_id = p.id \
                        WHERE t.deleted_at IS NULL GROUP BY p.id ORDER BY COUNT(*) DESC LIMIT 1"
            .to_string(),
        _ => format!("SELECT MIN(rowid) FROM {table} WHERE deleted_at IS NULL"),
    }
}

/// Makes "not deleted" in [`a_row`] of [table] read as deleted at 0.
fn deleted_by_a_bit(library: &Library, table: &str) {
    let row = a_row(table);
    let is = format!(
        "SELECT CASE deleted_at WHEN 0 THEN 'yes' END FROM {table} NOT INDEXED WHERE rowid = ({})",
        library.read(&format!("SELECT CAST(({row}) AS TEXT)"))
    );
    turn(library, table, &row, (0, 8), &is);
}

// The index still had the song. The launch made it again from the damaged
// row: the song was gone from Home, and the repair took its 60 takes for
// those of a deleted one.
#[test]
fn a_song_that_one_flipped_bit_deleted_is_put_back_by_a_repair_that_asks() {
    let library = Library::of_everything();
    let whole = boot(library.root());
    let (rows, songs) = (all_rows(&whole), listed(&whole));
    drop(whole);
    library.put_back();
    deleted_by_a_bit(&library, "practices");
    let pages = library.pages("practices");
    let damaged = library.file();
    let song = "the song \u{201c}Song\u{201d}".to_string();
    for _ in 1..=2 {
        let p = boot(library.root());
        assert_eq!(
            p.take_trouble(),
            Some(LibraryTrouble::Changed(vec![song.clone()]))
        );
        assert_eq!(listed(&p), songs, "the index still finds it");
        assert!(library.is_held() && moved(&library).is_empty());
        assert!(library.backups().is_empty());
    }
    let p = boot(library.root());
    let repairs = asked(&p);
    assert_eq!(repairs.changed.len(), 1);
    assert_eq!(repairs.changed[0].said, song);
    assert!(repairs.changed[0].can_be_put_back());
    // Asked is not answered.
    for at in pages {
        let page = at..at + library.page_size;
        assert_eq!(library.file()[page.clone()], damaged[page]);
    }
    assert!(library.is_held());

    let (more, report) = match p.repair_library(Some(&repairs)).unwrap() {
        RepairOutcome::Finished(report) => (Repairs::default(), report),
        RepairOutcome::Asks { repairs, mended } => {
            assert_eq!(mended.unwrap().put_back, [song]);
            let report = repair_agreed(&p, &repairs);
            (repairs, report)
        }
    };
    assert_eq!((more.removals(), more.cleared), (0, 0), "{more:?}");
    assert_eq!(report.repairs.removals(), 0);
    assert_eq!((all_rows(&p), listed(&p)), (rows, songs));
    assert!(library.has_all_its_audio() && !library.is_held());
}

// Each value that an index has a second time.
#[test]
fn whatever_an_index_still_has_of_a_damaged_row_is_put_back() {
    let library = Library::of_everything();
    let whole = boot(library.root());
    let rows = all_rows(&whole);
    drop(whole);
    for (table, change) in [
        // Its own id, which others name.
        ("practices", "id = 'x'"),
        ("tracks", "id = 'x'"),
        ("techniques", "id = 'x'"),
        ("assets", "id = 'x'"),
        // What it belongs to.
        ("tracks", "practice_id = 'x'"),
        ("clips", "track_id = 'x'"),
        ("practice_notes", "track_id = 'x'"),
        ("technique_media", "technique_id = 'x'"),
        ("tracks", "id = 'x', practice_id = 'y'"),
        // What it is, and when it was deleted.
        ("assets", "content_hash = 'x'"),
        ("practices", "deleted_at = 0"),
        ("practices", "updated_at = -1"),
    ] {
        // The backing track: what a take's index of its own holds is more.
        let row = match table {
            "tracks" => "SELECT MIN(rowid) FROM tracks WHERE kind = 'accompaniment'".to_string(),
            "techniques" => "SELECT rowid FROM techniques ORDER BY id DESC LIMIT 1".to_string(),
            _ => a_row(table),
        };
        let what = format!("{table}: {change}");
        let sql = format!("UPDATE {table} SET {change} WHERE rowid = ({row})");
        change_the_table_alone(&library, table, &sql);
        let p = boot(library.root());
        assert!(moved(&library).is_empty(), "{what}");
        let mut repairs = asked(&p);
        assert!(!repairs.changed.is_empty(), "{what}: {repairs:?}");
        let back = repairs.changed.iter().all(|row| row.can_be_put_back());
        assert!(back, "{what}: {:?}", repairs.changed);
        // What it asks next is about files at most.
        loop {
            let (mended, more) = match p.repair_library(Some(&repairs)).unwrap() {
                RepairOutcome::Asks { repairs, mended } => (mended, Some(repairs)),
                RepairOutcome::Finished(report) => (report.mended, None),
            };
            let lacks = mended.is_some_and(|mended| mended.may_lack);
            assert!(!lacks, "{what}: put back, and called missing");
            let Some(more) = more else { break };
            assert_eq!((more.removals(), more.cleared), (0, 0), "{what}: {more:?}");
            repairs = more;
        }
        assert_eq!(all_rows(&p), rows, "{what}");
        assert!(library.has_all_its_audio(), "{what}");
        assert!(!library.is_held(), "{what}");
    }
}

// Either may be the earlier one.
#[test]
fn a_repair_that_can_not_tell_which_value_is_right_says_so() {
    let library = Library::of_everything();
    let row = a_row("practices");
    let later = format!("UPDATE practices SET updated_at = updated_at + 1 WHERE rowid = ({row})");
    change_the_table_alone(&library, "practices", &later);
    let p = boot(library.root());
    assert!(matches!(p.take_trouble(), Some(LibraryTrouble::Changed(_))));
    let repairs = asked(&p);
    assert_eq!(repairs.changed.len(), 1);
    assert!(!repairs.changed[0].can_be_put_back());
    let mut agreed = p.repair_library(Some(&repairs)).unwrap();
    if let RepairOutcome::Asks { repairs, .. } = agreed {
        agreed = p.repair_library(Some(&repairs)).unwrap();
    }
    assert!(matches!(agreed, RepairOutcome::Finished(_)), "{agreed:?}");
    LibraryCheck::new(p.db()).passed().unwrap();
}

// It is in no index, and SQLite finds nothing wrong with it: the take was
// silent, or gone, and nothing said so.
#[test]
fn a_row_that_one_flipped_bit_deleted_is_told_of_and_put_back_whatever_it_is() {
    let library = Library::of_everything();
    let whole = boot(library.root());
    let rows = all_rows(&whole);
    drop(whole);
    for table in SYNCED_TABLES {
        library.replace(&library.healthy);
        let row = library.read(&format!("SELECT CAST(({}) AS TEXT)", a_row(table)));
        deleted_by_a_bit(&library, table);
        for launch in 1..=2 {
            let p = boot(library.root());
            let trouble = p.take_trouble();
            let Some(LibraryTrouble::Changed(what)) = &trouble else {
                panic!("{table} {launch}: {trouble:?}");
            };
            assert_eq!(what.len(), 1, "{table}: {what:?}");
            // Asked, and answered with Cancel.
            let repairs = asked(&p);
            assert!(repairs.changed[0].can_be_put_back(), "{table}: {repairs:?}");
            assert!(library.is_held() && moved(&library).is_empty(), "{table}");
        }
        let p = boot(library.root());
        let agreed = p.repair_library(Some(&asked(&p))).unwrap();
        let RepairOutcome::Finished(report) = agreed else {
            panic!("{table}: {agreed:?}");
        };
        assert_eq!(report.mended.unwrap().put_back.len(), 1, "{table}");
        assert_eq!(all_rows(&p), rows, "{table}");
        let live =
            format!("SELECT COUNT(*) FROM {table} WHERE rowid = {row} AND deleted_at IS NULL");
        assert_eq!(count(&p, &live, &[]), 1, "{table}");
        drop(p);
        assert!(!library.is_held() && moved(&library).is_empty(), "{table}");
        assert_eq!(boot(library.root()).take_trouble(), None, "{table}");
    }
}

// The index that gives a song one backing track had it still, and SQLite's
// check found nothing wrong: no other one could be saved, before a repair or
// after.
#[test]
fn a_backing_track_that_reads_as_deleted_is_in_the_way_of_no_other() {
    let imports = tempfile::tempdir().unwrap();
    let file = imports.path().join("backing.wav");
    write(&file, &mono_wav(700));
    let library = Library::of_everything();
    let backing = "SELECT id FROM tracks WHERE kind = 'accompaniment' ORDER BY id LIMIT 1";
    let id = library.read(backing);
    let song = library.read(&format!("SELECT practice_id FROM tracks WHERE id = '{id}'"));
    let entry = |op: &str| {
        format!(
            "; INSERT INTO oplog (entity_table, entity_id, op, hlc_packed, payload_hash, created_at) \
             SELECT 'tracks', id, '{op}', hlc_packed || '1', '', 1 FROM tracks WHERE id = '{id}'"
        )
    };
    for (change, log, can_be_put_back) in [
        ("deleted_at = 0", String::new(), true),
        // Only the log of changes tells whether the deletion was the last write.
        ("deleted_at = updated_at", String::new(), false),
        ("deleted_at = updated_at", entry("update"), true),
        ("deleted_at = updated_at", entry("tombstone"), false),
    ] {
        let what = format!("{change}{log}");
        let sql = format!("UPDATE tracks SET {change} WHERE id = '{id}'{log}");
        library.change(&sql);
        let file_now = with_old_pages(&library, &library.file(), &["tracks", "oplog"]);
        library.replace(&file_now);
        let p = boot(library.root());
        assert!(library.is_held() && moved(&library).is_empty(), "{what}");
        match p.take_trouble() {
            Some(LibraryTrouble::Changed(_)) if can_be_put_back => {}
            Some(LibraryTrouble::WasDamaged(what)) if what.may_lack && !can_be_put_back => {}
            other => panic!("{what}: {other:?}"),
        }
        let mut asked = 0;
        let mut answered = p.repair_library(None).unwrap();
        while let RepairOutcome::Asks { repairs, .. } = answered {
            asked += repairs.changed.len();
            answered = p.repair_library(Some(&repairs)).unwrap();
        }
        assert_eq!(asked, usize::from(can_be_put_back), "{what}");
        let mut now = reload(&p, &song);
        assert_eq!(now.accompaniment.is_some(), can_be_put_back, "{what}");
        let other = AudioTrack::new(
            new_id(),
            AudioTrackKind::Accompaniment,
            "Another",
            DateTime::now(),
        );
        now.accompaniment = Some(Arc::new(other.with_audio(
            text(&file),
            0,
            100,
            vec![0.5; 10],
        )));
        p.song_repo().save_practice(&now).unwrap();
    }
}

// Of a song that got another one, whose own deletion was lost as well. It has
// one place for them.
#[test]
fn a_backing_track_is_not_put_back_in_the_place_of_another() {
    let library = Library::of_everything();
    let id = library.read("SELECT id FROM tracks WHERE kind = 'accompaniment' LIMIT 1");
    let song = library.read(&format!("SELECT practice_id FROM tracks WHERE id = '{id}'"));
    let stamps = "created_at, updated_at, hlc_wall, hlc_ctr, hlc_node, hlc_packed";
    let entry = |id: &str, op: &str| {
        format!(
            "INSERT INTO oplog (entity_table, entity_id, op, hlc_packed, payload_hash, \
             created_at) VALUES ('tracks', '{id}', '{op}', '9', '', 1);"
        )
    };
    library.change(&format!(
        "UPDATE tracks SET deleted_at = updated_at WHERE id = '{id}'; \
         INSERT INTO tracks (id, {stamps}, practice_id, kind) \
         SELECT '{id}2', {stamps}, practice_id, kind FROM tracks WHERE id = '{id}'; {} {}",
        entry(&format!("{id}2"), "tombstone"),
        entry(&id, "update")
    ));
    let p = boot(library.root());
    assert!(told(&p).may_lack && library.is_held());
    let mut answered = p.repair_library(None).unwrap();
    while let RepairOutcome::Asks { repairs, .. } = answered {
        assert!(repairs.changed.is_empty(), "{repairs:?}");
        answered = p.repair_library(Some(&repairs)).unwrap();
    }
    let backing = reload(&p, &song).accompaniment.clone();
    assert_eq!(backing.unwrap().id, format!("{id}2"));
}

// SQLite reads "none" as 0, and a text as bytes: a song whose title was those
// didn't open.
#[test]
fn a_value_that_one_flipped_bit_made_of_another_is_put_back() {
    let library = Library::of_everything();
    let whole = boot(library.root());
    let rows = all_rows(&whole);
    drop(whole);
    // Every column with a row that has nothing in it, and every one with a text.
    let db = Connection::open(db_path(library.root())).unwrap();
    let mut flips = Vec::new();
    for table in SYNCED_TABLES {
        let columns = "SELECT name, type FROM pragma_table_info(?) WHERE \
                       name NOT IN ('deleted_at', 'color_value')";
        let mut columns = db.prepare(columns).unwrap();
        let columns = columns.query_map([table], |r| Ok((r.get(0)?, r.get(1)?)));
        for column in columns.unwrap() {
            let (column, kind): (String, String) = column.unwrap();
            let row = format!("SELECT MIN(rowid) FROM {table} WHERE {column} IS NULL");
            let row: Option<i64> = db.query_row(&row, [], |r| r.get(0)).unwrap();
            flips.extend(row.map(|row| (*table, column.clone(), row, (0, 8), "integer")));
            let row = format!(
                "SELECT rowid, length(CAST({column} AS BLOB)) FROM {table} \
                 WHERE {column} <> '' ORDER BY rowid LIMIT 1"
            );
            let row = db.query_row(&row, [], |r| Ok((r.get(0)?, r.get::<_, i64>(1)?)));
            if let (Ok((row, length)), "TEXT") = (row, &*kind) {
                // The last byte of its number in the header.
                let is = ((13 + 2 * length) & 0x7F) as u8;
                flips.push((*table, column, row, (is, is ^ 1), "blob"));
            }
        }
    }
    drop(db);
    let of = |kind| flips.iter().filter(|flip| flip.4 == kind).count();
    assert!(of("integer") >= 10 && of("blob") >= 40, "{flips:?}");
    for (table, column, row, bits, kind) in flips {
        let is = format!(
            "SELECT CASE typeof({column}) WHEN '{kind}' THEN 'yes' END FROM {table} \
             NOT INDEXED WHERE rowid = {row}"
        );
        library.replace(&library.healthy);
        turn(&library, table, &row.to_string(), bits, &is);
        let p = boot(library.root());
        let trouble = p.take_trouble();
        let what = format!("{table}.{column}: {trouble:?}");
        assert!(
            matches!(trouble, Some(LibraryTrouble::Changed(_))),
            "{what}"
        );
        let agreed = p.repair_library(Some(&asked(&p))).unwrap();
        assert!(
            matches!(agreed, RepairOutcome::Finished(_)),
            "{what}: {agreed:?}"
        );
        assert_eq!(all_rows(&p), rows, "{what}");
        assert!(moved(&library).is_empty(), "{what}");
    }
}

/// Flips the top bit of the first letter in the [column] of the row [rowid] of
/// [table].
fn misspell(library: &Library, table: &str, column: &str, rowid: i64) {
    let text = format!("SELECT CAST({column} AS TEXT) FROM {table} WHERE rowid = {rowid}");
    let mut text = library.read(&text).into_bytes();
    let was = text.clone();
    text[0] ^= 0x80;
    let hex: String = text.iter().map(|byte| format!("{byte:02X}")).collect();
    let is = format!(
        "SELECT COUNT(*) FROM {table} NOT INDEXED \
         WHERE rowid = {rowid} AND CAST({column} AS BLOB) = x'{hex}'"
    );
    for at in library.pages(table) {
        let page = &library.healthy[at..at + library.page_size];
        let rows = page.windows(was.len()).enumerate();
        for (letter, _) in rows.filter(|(_, held)| *held == was) {
            library.damage(at + letter, &text[..1]);
            let db = Connection::open(db_path(library.root())).unwrap();
            let is = db.query_row(&is, [], |r| r.get::<_, i64>(0));
            drop(db);
            if is.is_ok_and(|is| is == 1) {
                library.damage(at + letter, &text[..1]);
                return;
            }
        }
    }
    panic!("no such letter in {table}.{column}");
}

// The title was no UTF-8 any more, and Home listed no song at all. A repair
// found nothing wrong.
#[test]
fn one_wrong_letter_hides_no_song_and_is_put_right() {
    let mut library = Library::of_everything();
    library.change(
        "UPDATE practices SET lyrics_json = '[]'; UPDATE techniques SET tags_json = '[\"A\"]'",
    );
    library.healthy = library.file();
    let whole = boot(library.root());
    let (rows, songs) = (all_rows(&whole), listed(&whole));
    let titles = |p: &Persistence| {
        let songs = p.song_repo().list_practice_summaries().unwrap();
        songs.into_iter().map(|s| s.title).collect::<Vec<_>>()
    };
    let (named, techniques) = (titles(&whole), whole.tech_repo().list_techniques());
    let techniques = techniques.unwrap().len();
    drop(whole);
    let db = Connection::open(db_path(library.root())).unwrap();
    let mut texts = Vec::new();
    for table in SYNCED_TABLES {
        let columns = "SELECT name FROM pragma_table_info(?) WHERE type = 'TEXT'";
        let mut columns = db.prepare(columns).unwrap();
        let columns = columns.query_map([table], |r| r.get(0)).unwrap();
        for column in columns {
            let column: String = column.unwrap();
            let row = format!("SELECT MIN(rowid) FROM {table} WHERE {column} <> ''");
            let row: Option<i64> = db.query_row(&row, [], |r| r.get(0)).unwrap();
            texts.extend(row.map(|row| (*table, column, row)));
        }
    }
    drop(db);
    assert!(texts.len() >= 40, "{texts:?}");
    for (table, column, row) in texts {
        library.replace(&library.healthy);
        misspell(&library, table, &column, row);
        let p = boot(library.root());
        let trouble = p.take_trouble();
        let what = format!("{table}.{column}: {trouble:?}");
        assert!(
            matches!(trouble, Some(LibraryTrouble::Changed(_))),
            "{what}"
        );
        assert_eq!(titles(&p), named, "{what}");
        p.song_repo().list_practice_previews().unwrap();
        let shown = p.tech_repo().list_techniques().unwrap().len();
        assert_eq!(shown, techniques, "{what}");
        p.tech_repo().technique_names().unwrap();
        let agreed = p.repair_library(Some(&asked(&p))).unwrap();
        assert!(
            matches!(agreed, RepairOutcome::Finished(_)),
            "{what}: {agreed:?}"
        );
        assert_eq!((all_rows(&p), listed(&p)), (rows.clone(), songs.clone()));
        assert!(moved(&library).is_empty() && !library.is_held(), "{what}");
    }
}

// It stopped the mend of an index as well: "restore a backup", for a letter.
#[test]
fn a_wrong_letter_stops_neither_a_mend_nor_a_migration() {
    let mut library = Library::of_everything();
    let row = library.read(&format!("SELECT CAST(({}) AS TEXT)", a_row("practices")));
    library.change(&format!(
        "UPDATE practices SET title = 'Caf\u{e9}' WHERE rowid = {row}"
    ));
    // Which has the deleted take's audio swept.
    boot(library.root()).close().unwrap();
    library.healthy = library.file();
    let title = |p: &Persistence| p.song_repo().get_practice(&main_song(p)).unwrap().title;
    // It can have been a letter with an accent, or a "C" and a bracket.
    let wrong = library.pages("practices").into_iter().find_map(|at| {
        let page = &library.healthy[at..at + library.page_size];
        let found = page
            .windows(5)
            .position(|held| held == "Caf\u{e9}".as_bytes());
        found.map(|letter| at + letter + 3)
    });
    let wrong = wrong.unwrap();
    let (index, page) = {
        let mut indexes = library.damaged_indexes().into_iter();
        let (_, at, page) = indexes.find(|(what, ..)| what.starts_with("ones")).unwrap();
        (at, page)
    };
    let mut file = library.healthy.clone();
    file[wrong] ^= 0x80;
    let letter = file.clone();
    file[index..index + library.page_size].copy_from_slice(&page);
    for (what, file, is_old) in [("mend", &file, false), ("migration", &letter, true)] {
        library.replace(file);
        if is_old {
            library.as_of_version_1();
        }
        for _ in 0..2 {
            let p = boot(library.root());
            let trouble = p.take_trouble();
            let Some(LibraryTrouble::Changed(rows)) = &trouble else {
                panic!("{what}: {trouble:?}");
            };
            assert_eq!(
                rows[..],
                ["the song \u{201c}CafC\u{fffd}\u{201d}"],
                "{what}"
            );
        }
        let p = boot(library.root());
        assert_eq!(title(&p), "CafC\u{fffd}", "{what}");
        let repairs = asked(&p);
        assert!(repairs.changed[0].lacks_letters(), "{what}: {repairs:?}");
        let agreed = p.repair_library(Some(&repairs)).unwrap();
        let RepairOutcome::Finished(report) = agreed else {
            panic!("{what}: {agreed:?}");
        };
        let mended = report.mended.unwrap();
        assert!(mended.may_lack && mended.put_back.is_empty(), "{mended:?}");
        assert_eq!(title(&p), "CafC\u{fffd}", "{what}");
        drop(p);
        let p = boot(library.root());
        assert_eq!(p.take_trouble(), None, "{what}");
        assert!(moved(&library).is_empty() && !library.is_held(), "{what}");
    }
}

#[test]
fn a_wrong_letter_in_an_id_does_not_keep_other_rows_from_being_put_back() {
    let mut library = Library::of_everything();
    let whole = boot(library.root());
    let rows = all_rows(&whole);
    whole.close().unwrap();
    library.healthy = library.file();
    let take = "SELECT MIN(rowid) FROM tracks WHERE kind = 'accompaniment'";
    let moved_away = format!("UPDATE tracks SET practice_id = 'x' WHERE rowid = ({take})");
    change_the_table_alone(&library, "tracks", &moved_away);
    let damaged = library.file();
    let healthy = std::mem::replace(&mut library.healthy, damaged);
    let song = library.read("SELECT CAST(MAX(rowid) AS TEXT) FROM practices");
    misspell(&library, "practices", "id", song.parse().unwrap());
    library.healthy = healthy;
    let p = boot(library.root());
    let repairs = asked(&p);
    assert_eq!(repairs.changed.len(), 2, "{repairs:?}");
    let agreed = p.repair_library(Some(&repairs)).unwrap();
    assert!(matches!(agreed, RepairOutcome::Finished(_)), "{agreed:?}");
    assert_eq!(all_rows(&p), rows);
}

// Whatever its asset's row says of itself, the clip is in use.
#[test]
fn a_clip_whose_audio_reads_as_deleted_is_not_removed_unasked() {
    let library = Library::of_everything();
    library.change(
        "UPDATE technique_media SET deleted_at = updated_at; \
         UPDATE practices SET separation_asset_id = NULL; \
         UPDATE assets SET deleted_at = updated_at WHERE id = \
         (SELECT asset_id FROM clips WHERE deleted_at IS NULL ORDER BY id LIMIT 1)",
    );
    let p = boot(library.root());
    assert!(moved(&library).is_empty());
    let repairs = asked(&p);
    assert_eq!((repairs.removals(), repairs.with_audio), (1, 1));
    // Nor if its file isn't there now.
    let away = library.root().join("assets-away");
    fs::rename(library.root().join("assets"), &away).unwrap();
    let clips = "SELECT COUNT(*) FROM clips WHERE deleted_at IS NULL";
    let before = count(&p, clips, &[]);
    let repairs = asked(&p);
    assert_eq!((repairs.removals(), repairs.with_audio), (1, 0));
    assert_eq!(count(&p, clips, &[]), before);
}

// A save that found no row in a damaged index wrote it anew, and no mend
// worked from then on.
#[test]
fn a_song_saved_while_its_index_was_damaged_is_as_it_was_saved_last() {
    let library = Library::of_everything();
    for index in [
        "sqlite_autoindex_practices_1",
        "sqlite_autoindex_tracks_1",
        "sqlite_autoindex_clips_1",
        "ix_tracks_practice",
        "ix_clips_track",
    ] {
        library.replace(&library.healthy);
        let _ = fs::remove_dir_all(library.root().join("backups"));
        let p = boot(library.root());
        let id = main_song(&p);
        let read = p.song_repo().load_practice(&id).unwrap();
        empty_while_open(&library, &p, index);
        let mut song = read.aggregate.clone();
        song.title = "Renamed".to_string();
        song.vocal_tracks[0] = Arc::new(AudioTrack {
            display_name: "My best take".to_string(),
            ..(*song.vocal_tracks[0]).clone()
        });
        let saved = p
            .song_repo()
            .save_practice_with_base(&song, &read.base_hashes);
        drop(p);
        let twins = |table: &str| {
            let db = Connection::open(db_path(library.root())).unwrap();
            let sql = format!(
                "SELECT COUNT(*) FROM (SELECT 1 FROM {table} NOT INDEXED GROUP BY +id \
                 HAVING COUNT(*) > 1)"
            );
            db.query_row(&sql, [], |r| r.get::<_, i64>(0)).unwrap()
        };
        let twice: i64 = ["practices", "tracks", "clips"].map(twins).iter().sum();

        let p = boot(library.root());
        let mended = told(&p);
        assert_eq!(listed(&p).len(), TAKES + 1, "{index}");
        assert_eq!(reload(&p, &id).vocal_tracks.len(), TAKES, "{index}");
        for table in ["practices", "tracks", "clips"] {
            assert_eq!(twins(table), 0, "{index}: {table}");
        }
        if saved.is_ok() {
            let song = reload(&p, &id);
            assert_eq!(song.title, "Renamed", "{index}");
            assert_eq!(song.vocal_tracks[0].display_name, "My best take", "{index}");
        }
        if index == "sqlite_autoindex_practices_1" {
            assert!(twice > 0 && saved.is_ok(), "{index}: {saved:?}");
            // It says of which song there is an older version, and where.
            assert_eq!(mended.older_versions, ["the song \u{201c}Song\u{201d}"]);
            let copy = library.root().join("backups").join(mended.copy.unwrap());
            let copy = Connection::open(copy).unwrap();
            let both = format!("SELECT COUNT(*) FROM practices NOT INDEXED WHERE +id = '{id}'");
            assert_eq!(copy.query_row(&both, [], |r| r.get::<_, i64>(0)), Ok(2));
        }
        assert!(library.has_all_its_audio() && library.is_held(), "{index}");
    }
}

/// Has [table] hold its first live row a second time, changed by [set].
fn twin(library: &Library, table: &str, set: &str) {
    library.replace(&library.healthy);
    let p = boot(library.root());
    empty_while_open(library, &p, &format!("sqlite_autoindex_{table}_1"));
    p.db()
        .execute_batch(&format!(
            "PRAGMA foreign_keys = OFF; CREATE TEMP TABLE twin AS SELECT * FROM {table} \
             NOT INDEXED WHERE +deleted_at IS NULL ORDER BY +id LIMIT 1; UPDATE twin SET {set}; \
             INSERT INTO {table} SELECT * FROM twin"
        ))
        .unwrap();
    p.close().unwrap();
}

#[test]
fn of_two_rows_alike_one_is_kept_and_of_two_as_new_neither_is_left_out() {
    let library = Library::of_everything();
    let whole = boot(library.root());
    let rows = all_rows(&whole);
    drop(whole);

    twin(&library, "practice_notes", "content = content");
    let p = boot(library.root());
    let mended = told(&p);
    assert_eq!(mended.older_versions, Vec::<String>::new());
    assert_eq!(all_rows(&p), rows);
    drop(p);

    twin(&library, "practice_notes", "content = 'Another'");
    let file = library.file();
    let copies = library.backups();
    let p = boot(library.root());
    assert_eq!(p.take_trouble(), Some(LibraryTrouble::Damaged));
    assert!(matches!(p.repair_library(None), Err(Error::Damaged(_))));
    drop(p);
    let of_notes = library.pages("practice_notes");
    let now = library.file();
    for at in of_notes {
        let page = at..at + library.page_size;
        assert_eq!(now[page.clone()], file[page]);
    }
    assert_eq!(library.backups(), copies);
    assert!(library.is_held() && moved(&library).is_empty());
}

// One bad page of the drawn waveforms, and the song didn't open, and a repair
// said to restore the library from a backup.
#[test]
fn a_damaged_table_that_vocara_can_make_again_costs_nothing_the_user_made() {
    let library = Library::of_everything();
    let whole = boot(library.root());
    let (rows, songs) = (all_rows(&whole), listed(&whole));
    let assets = "SELECT group_concat(id || content_hash || local_rel_path) FROM \
                  (SELECT * FROM assets ORDER BY id)";
    let of_the_audio = text_of(&whole, assets);
    drop(whole);
    for table in [
        "waveform_cache",
        "recordings_inflight",
        "oplog",
        "sync_state",
        "sync_quarantine",
        "asset_sync",
        "sqlite_sequence",
    ] {
        library.replace(&library.healthy);
        for at in library.pages(table) {
            for page in [vec![0; library.page_size], vec![0xFF; library.page_size]] {
                library.damage(at, &page);
                let p = boot(library.root());
                assert!(!told(&p).may_lack, "{table}");
                assert_eq!((all_rows(&p), listed(&p)), (rows.clone(), songs.clone()));
                assert_eq!(text_of(&p, assets), of_the_audio, "{table}");
                LibraryCheck::for_a_repair(p.db(), library.root())
                    .passed()
                    .unwrap();
                // Whatever a sync hasn't sent is still to be sent.
                for of in SYNCED_TABLES {
                    let unlogged = format!(
                        "SELECT COUNT(*) FROM {of} r WHERE NOT EXISTS (SELECT 1 FROM oplog \
                         WHERE entity_table = '{of}' AND entity_id = r.id)"
                    );
                    let before = {
                        let db = Connection::open(library.backups().last().unwrap()).unwrap();
                        db.query_row(&unlogged, [], |r| r.get::<_, i64>(0))
                    };
                    let now = count(&p, &unlogged, &[]);
                    let kept = before.is_ok_and(|before| now <= before);
                    assert!(now == 0 || kept, "{table}: {now} of {of}");
                }
                drop(p);
                assert!(library.is_held() && library.has_all_its_audio(), "{table}");
            }
        }
    }
}

// 61 takes lost what they were filed under, and nothing asked.
#[test]
fn a_repair_asks_before_it_clears_a_takes_interpretation() {
    let library = Library::of_everything();
    let filed = "SELECT COUNT(*) FROM tracks WHERE interpretation_id IS NOT NULL \
                 AND deleted_at IS NULL";
    let the_songs = "(SELECT interpretation_id FROM tracks WHERE deleted_at IS NULL \
                     AND kind = 'vocal' LIMIT 1)";
    for (lose, all) in [
        // Of the backing track, too.
        (
            format!("DELETE FROM interpretations WHERE id = {the_songs}"),
            TAKES + 1,
        ),
        // Deleted in order, but for its takes.
        (
            format!("UPDATE interpretations SET deleted_at = updated_at WHERE id = {the_songs}"),
            TAKES,
        ),
    ] {
        library.change(&lose);
        let p = boot(library.root());
        let before = count(&p, filed, &[]);
        let repairs = asked(&p);
        assert_eq!((repairs.removals(), repairs.unfiled), (0, all), "{lose}");
        assert!(!repairs.named.is_empty(), "{lose}");
        assert_eq!(count(&p, filed, &[]), before, "{lose}");
        repair_agreed(&p, &repairs);
        assert_eq!(count(&p, filed, &[]), before - all as i64, "{lose}");
    }

    // Of one take alone, too.
    library.change(&format!(
        "UPDATE tracks SET interpretation_id = NULL WHERE id NOT IN \
         (SELECT MIN(id) FROM tracks WHERE kind = 'vocal' AND deleted_at IS NULL); \
         UPDATE interpretations SET deleted_at = updated_at WHERE id = {the_songs}"
    ));
    let p = boot(library.root());
    assert_eq!(asked(&p).unfiled, 1);
}

/// Moves what is in the trash [days] back in time.
fn age_the_trash(library: &Library, days: i64) {
    for e in fs::read_dir(library.root().join("trash")).unwrap() {
        let path = e.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let (ms, rest) = name.split_once('-').unwrap();
        let ms = ms.parse::<i64>().unwrap() - days * 86_400_000;
        fs::rename(&path, path.with_file_name(format!("{ms}-{rest}"))).unwrap();
    }
}

// The takes made since the copy went to the trash at the first launch on it.
#[test]
fn a_copy_put_back_keeps_the_takes_made_since_and_has_the_audio_of_what_was_removed() {
    let library = Library::of_everything();
    library.change(
        "UPDATE technique_media SET deleted_at = updated_at; \
         UPDATE practices SET separation_asset_id = NULL; \
         UPDATE tracks SET deleted_at = updated_at WHERE id = \
         (SELECT track_id FROM clips WHERE deleted_at IS NULL LIMIT 1)",
    );
    let p = boot(library.root());
    let report = repair_agreed(&p, &asked(&p));
    assert_eq!(moved(&library).len(), 1);
    let copy = fs::read(report.backup.unwrap()).unwrap();
    let since = record(&p, &[9000]).swap_remove(0);
    p.close().unwrap();
    assert!(!library.is_held());

    // Within the month that the trash is kept, as the repair said.
    age_the_trash(&library, 28);
    library.restore(&copy);
    for _ in 1..=2 {
        let p = boot(library.root());
        assert!(
            library.has_all_its_audio(),
            "that of the removed take is back"
        );
        assert!(since.exists());
        let loose = asked(&p).loose.files;
        assert!(loose.contains(&since), "{loose:?}");
        // Another repair's copy is as good.
        LibraryCheck::for_a_repair(p.db(), library.root())
            .passed()
            .unwrap();
        assert!(LibraryCheck::new(p.db()).passed().is_err());
    }
}

// The question about them has them shown in Finder, where one can be listened
// to and dragged onto a take.
#[test]
fn audio_of_no_take_can_be_imported_from_where_it_is() {
    let (library, old) = evolved();
    library.replace(&old);
    let p = boot(library.root());
    let mut loose = asked(&p).loose.files;
    let [.., lost, kept] = &library.in_use[..] else {
        panic!("too few takes")
    };
    assert!(loose.contains(kept) && loose.contains(lost), "{loose:?}");
    let storage = LocalStorageService::with_root(library.root());
    let files = Arc::new(AudioFileService::new(Arc::new(storage)));
    let edits = AudioEditService::new(files.clone());
    let song = main_song(&p);
    // As the app imports one, and what its take then plays.
    let import = |from: &Path| {
        let copy = files.import_audio(&song, &text(from)).unwrap();
        assert_eq!(edits.ensure_streamable_wav(&song, &copy).unwrap(), copy);
        let take = AudioTrack::new(new_id(), AudioTrackKind::Vocal, "Kept", DateTime::now());
        let mut changed = reload(&p, &song);
        let take = take.with_audio(copy, 0, 100, Vec::new());
        changed.vocal_tracks.push(Arc::new(take));
        p.song_repo().save_practice(&changed).unwrap();
        let take = reload(&p, &song).vocal_tracks.pop().unwrap();
        PathBuf::from(&take.primary_clip().unwrap().audio_file_path)
    };
    let audio = [kept, lost].map(|f| fs::read(f).unwrap());
    assert_eq!(import(kept), *kept);
    assert_eq!(fs::read(kept).unwrap(), audio[0]);

    // The others are asked about as before, and stay until the answer.
    loose.retain(|f| f != kept);
    let repairs = asked(&p);
    assert_eq!(repairs.loose.files, loose);
    assert!(moved(&library).is_empty());
    repair_agreed(&p, &repairs);
    let gone: Vec<&PathBuf> = loose.iter().filter(|f| !f.exists()).collect();
    assert_eq!(gone.len(), loose.len());
    assert!(kept.exists());

    // From the trash too, where they are together.
    let name = format!("-{}", text(Path::new(lost.file_name().unwrap())));
    let trash = fs::read_dir(library.root().join("trash")).unwrap();
    let mut trash = trash.map(|e| e.unwrap().path());
    let thrown_away = trash.find(|f| text(f).ends_with(&name)).unwrap();
    assert_eq!(import(&thrown_away), *lost);
    for file in [lost, &thrown_away] {
        assert_eq!(fs::read(file).unwrap(), audio[1]);
    }
}

// It kept the library as it was, and nobody knew why the trash never emptied.
#[test]
fn a_hold_whose_file_says_nothing_is_told_of_once_and_ends_with_a_repair() {
    let library = Library::new();
    for said in ["", "{\"mayLack\": tr"] {
        library.replace(&library.healthy);
        write(&library.root().join(hold::FILE_NAME), said.as_bytes());
        let p = boot(library.root());
        assert_eq!(p.take_trouble(), Some(LibraryTrouble::Held));
        p.trouble_told();
        drop(p);
        let p = boot(library.root());
        assert_eq!(p.take_trouble(), None);
        assert!(library.is_held() && library.deleted.exists(), "{said:?}");
        assert_eq!(asked(&p).loose.files, [library.deleted.as_path()]);
        repair_answered(&p);
        assert!(!library.is_held() && moved(&library).is_empty());
        drop(p);
        assert_eq!(boot(library.root()).take_trouble(), None);
        library.put_back();
    }
}

// Not one that is damaged: neither held, nor copied, nor to be restored from
// a backup.
#[test]
fn a_library_that_another_program_has_locked_is_said_to_be_in_use() {
    let library = Library::of_everything();
    let (_, at, page) = library.damaged_indexes().swap_remove(0);
    library.damage(at, &page);
    let other = Connection::open(db_path(library.root())).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let p = boot(library.root());
    assert_eq!(p.take_trouble(), Some(LibraryTrouble::InUse));
    assert!(matches!(p.repair_library(None), Err(e) if e.in_use()));
    assert!(!library.is_held() && library.backups().is_empty());
    assert!(moved(&library).is_empty() && library.deleted.exists());
    drop(p);
    drop(other);
    told(&boot(library.root()));
    assert!(library.is_held());
    assert_eq!(library.backups().len(), 1);
}

/// Copies the folder [from] with all that is in it to [to].
fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let to = to.join(e.file_name());
        match e.file_type().unwrap().is_dir() {
            true => copy_folder(&e.path(), &to),
            false => {
                fs::copy(e.path(), &to).unwrap();
            }
        }
    }
}

// Whatever is left of a launch that ended in the middle of a mend, the next
// one goes on from there, and the library is held, and the user told.
#[test]
fn a_launch_cut_short_at_any_step_of_a_mend_leaves_a_held_library() {
    let (library, old) = evolved();
    // Mended in its place, and put together anew without the newest takes'
    // clips.
    let leaf = *library.pages("ix_clips_track").last().unwrap();
    let mut damages = library.damaged_indexes().into_iter();
    let (_, at, page) = damages.find(|(_, at, _)| *at == leaf).unwrap();
    library.damage(at, &page);
    let in_its_place = library.file();
    let clips = ["clips", "sqlite_autoindex_clips_1", "ix_clips_track"];
    let anew = with_old_pages(&library, &old, &clips);
    let relative = |f: &PathBuf| f.strip_prefix(library.root()).unwrap().to_path_buf();
    let audio: Vec<PathBuf> = library.in_use.iter().map(relative).collect();

    let mut steps_seen = Vec::new();
    for (file, lacks) in [(&in_its_place, false), (&anew, true)] {
        library.replace(file);
        let _ = fs::remove_dir_all(library.root().join("backups"));
        let left = tempfile::tempdir().unwrap();
        let steps = Rc::new(RefCell::new(Vec::new()));
        let (from, to, seen) = (library.root().to_path_buf(), left.path(), steps.clone());
        let to = to.to_path_buf();
        set_debug_at_step(Some(Box::new(move |step| {
            copy_folder(&from, &to.join(step));
            seen.borrow_mut().push(step.to_string());
        })));
        let p = boot(library.root());
        set_debug_at_step(None);
        let rows = all_rows(&p);
        drop(p);
        let steps = steps.take();
        for step in &steps {
            let root = left.path().join(step);
            for launch in 1..=2 {
                let p = boot(&root);
                assert_eq!(all_rows(&p), rows, "{step} {launch}");
                assert!(root.join(hold::FILE_NAME).exists(), "{step} {launch}");
                let there = audio.iter().all(|f| root.join(f).exists());
                assert!(there, "{step} {launch}");
                let trouble = p.take_trouble();
                assert!(
                    matches!(&trouble, Some(LibraryTrouble::WasDamaged(m)) if m.may_lack == lacks),
                    "{step} {launch}: {trouble:?}"
                );
                let left = root.join("vocara.rebuilding.db");
                assert!(!left.exists(), "{step} {launch}");
            }
        }
        steps_seen.push(steps);
    }
    assert_eq!(steps_seen[0], ["held", "copied", "told", "written back"]);
    let anew = ["held", "copied", "told", "rebuilt", "written back"];
    assert_eq!(steps_seen[1], anew);
}

/// Leaves the library with one take whose track was deleted and whose clip,
/// note and marker weren't, and has a repair remove them. Returns the copy.
fn repaired(library: &Library) -> PathBuf {
    library.change(
        "UPDATE tracks SET deleted_at = updated_at WHERE id = \
         (SELECT track_id FROM clips WHERE deleted_at IS NULL LIMIT 1)",
    );
    let p = boot(library.root());
    let copy = repair_agreed(&p, &asked(&p)).backup.unwrap();
    p.close().unwrap();
    copy
}

// Each launch left a copy of a library it couldn't mend, and the third pushed
// out the one that the user had been told has what a repair removed.
#[test]
fn no_launch_pushes_out_the_copy_that_a_repair_told_of() {
    let mut library = Library::of_everything();
    let copy = repaired(&library);
    let content = fs::read(&copy).unwrap();
    library.healthy = library.file();

    // A value that every row has is gone from one: no mend can help.
    let row = a_row("practice_notes");
    let is = "SELECT 'yes' FROM practice_notes NOT INDEXED WHERE typeof(position_ms) = 'null'";
    turn(&library, "practice_notes", &row, (8, 0), is);
    for _ in 1..=4 {
        let p = boot(library.root());
        assert_eq!(p.take_trouble(), Some(LibraryTrouble::Damaged));
        assert!(matches!(p.repair_library(None), Err(Error::Damaged(_))));
        assert_eq!(library.backups(), [copy.as_path()]);
    }

    // Nor do the mends of as many damaged ones, each with one copy, however
    // often it is damaged so.
    let index = library.damaged_indexes();
    let damages = index.iter().filter(|(what, ..)| what.starts_with("ones"));
    for (_, at, page) in damages.take(5) {
        library.damage(*at, page);
        drop(boot(library.root()));
        let copies = library.backups();
        library.damage(*at, page);
        drop(boot(library.root()));
        assert_eq!(library.backups(), copies);
    }
    assert_eq!(library.backups().len(), 1 + 3);
    assert_eq!(fs::read(&copy).unwrap(), content);
}

#[test]
fn the_copy_of_which_the_user_is_still_to_be_told_stays_until_then() {
    let library = Library::of_everything();
    let index = library.damaged_indexes();
    let damages = index.iter().filter(|(what, ..)| what.starts_with("ones"));
    let mut first = None;
    for (_, at, page) in damages.take(6) {
        let mut file = library.healthy.clone();
        file[*at..at + page.len()].copy_from_slice(page);
        // On hold as before.
        library.restore(&file);
        let copy = told(&boot(library.root())).copy.unwrap();
        let first = first.get_or_insert(copy.clone());
        assert_eq!(copy, *first);
        assert!(library.root().join("backups").join(copy).is_file());
    }
}

// Nothing in it is damaged, and the user can go on with it as it is.
#[test]
fn a_library_that_lacks_a_row_tells_of_it_once() {
    let library = Library::of_everything();
    library.change("DELETE FROM practices WHERE id IN (SELECT practice_id FROM tracks)");
    let p = boot(library.root());
    assert!(told(&p).may_lack);
    p.trouble_told();
    drop(p);
    for _ in 1..=2 {
        let p = boot(library.root());
        assert_eq!(p.take_trouble(), None);
        assert!(library.is_held() && moved(&library).is_empty());
    }
}

// It said that nothing was changed, with the rows gone, and named no copy.
#[test]
fn what_fails_once_the_rows_are_removed_is_no_failure_of_the_repair() {
    let library = Library::of_everything();
    library.change(
        "UPDATE technique_media SET deleted_at = updated_at; \
         UPDATE practices SET separation_asset_id = NULL; \
         UPDATE tracks SET deleted_at = updated_at WHERE id = \
         (SELECT track_id FROM clips WHERE deleted_at IS NULL LIMIT 1)",
    );
    let p = boot(library.root());
    let _ = fs::remove_dir_all(library.root().join("trash"));
    let repairs = asked(&p);
    write(&library.root().join("trash"), b"in the way");
    let report = repair_agreed(&p, &repairs);
    assert_eq!(report.repairs, repairs);
    assert!(report.unreclaimed && report.backup.is_some(), "{report:?}");
    assert_eq!(report.assets_swept, 0);
    assert!(moved(&library).is_empty());
    drop(p);

    // Nor what fails after that: the hold, here, is in the way as well.
    fs::remove_file(library.root().join("trash")).unwrap();
    let hold = library.root().join(hold::FILE_NAME);
    fs::create_dir(&hold).unwrap();
    let p = boot(library.root());
    let (_, report) = repair_answered(&p);
    assert!(report.still_held && !report.unreclaimed, "{report:?}");
    drop(p);
    fs::remove_dir(&hold).unwrap();
    library.put_back();

    if runs_as_root() {
        // Which reads any folder.
        return;
    }
    // Nor a part of the pool that can't be read: nothing there is asked about.
    let (_, at, page) = library.damaged_indexes().swap_remove(0);
    library.damage(at, &page);
    let p = boot(library.root());
    let folder = library.in_use[0].parent().unwrap().to_path_buf();
    let mode = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o000);
    let repaired = p.repair_library(None);
    mode(0o755);
    let Ok(RepairOutcome::Finished(report)) = repaired else {
        panic!("{repaired:?}");
    };
    assert!(report.unverified && report.still_held, "{report:?}");
    assert!(library.is_held() && moved(&library).is_empty());
}

#[test]
fn what_a_launch_cut_short_left_of_a_mend_is_cleared_away() {
    let library = Library::new();
    let left = [
        "vocara.rebuilding.db",
        "vocara.rebuilding.db-journal",
        "backups/vocara-2026-01-01-000000-damaged.part",
        "backups/vocara-2026-01-01-000000-damaged.part-journal",
    ]
    .map(|name| library.root().join(name));
    let own = library.root().join("backups").join("my notes.part");
    for file in left.iter().chain([&own]) {
        write(file, b"half");
    }
    drop(boot(library.root()));
    assert!(!left.iter().any(|file| file.exists()));
    assert!(own.exists());
}

// It went by how many there were.
#[test]
fn leave_to_remove_one_take_is_none_to_remove_another() {
    let library = Library::of_everything();
    let take = |n: usize| {
        library.read(&format!(
            "SELECT track_id FROM clips WHERE deleted_at IS NULL ORDER BY track_id LIMIT 1 \
             OFFSET {n}"
        ))
    };
    let (one, other) = (take(0), take(1));
    library.change(&format!(
        "UPDATE tracks SET deleted_at = updated_at WHERE id = '{one}'"
    ));
    let p = boot(library.root());
    let repairs = asked(&p);
    p.db()
        .execute_batch(&format!(
            "UPDATE tracks SET deleted_at = NULL WHERE id = '{one}'; \
             UPDATE tracks SET deleted_at = updated_at WHERE id = '{other}'"
        ))
        .unwrap();
    let rows = all_rows(&p);
    let again = p.repair_library(Some(&repairs)).unwrap();
    let RepairOutcome::Asks { repairs: now, .. } = again else {
        panic!("{again:?}");
    };
    assert_eq!(
        (&now.removed, now.with_audio),
        (&repairs.removed, repairs.with_audio)
    );
    assert_ne!(now.rows, repairs.rows);
    assert_eq!(all_rows(&p), rows);
}

// Another Vocara, of a version that shares the library, say.
#[test]
fn what_is_saved_while_a_library_is_put_together_anew_is_not_lost() {
    let library = Library::of_everything();
    let index = library.damaged_indexes();
    // One that can't be read, or no new file is needed.
    let (_, at, page) = index
        .iter()
        .find(|(what, ..)| what.starts_with("ones"))
        .unwrap();
    library.damage(*at, page);
    let file = db_path(library.root());
    let saved = Rc::new(RefCell::new(0));
    let seen = saved.clone();
    set_debug_at_step(Some(Box::new(move |step| {
        if step == "rebuilt" {
            let other = Connection::open(&file).unwrap();
            let sql = "UPDATE technique_markers SET technique_name_snapshot = 'Meanwhile'";
            *seen.borrow_mut() += other.execute(sql, []).unwrap();
        }
    })));
    let p = boot(library.root());
    set_debug_at_step(None);
    assert!(saved.take() > 0);
    assert_eq!(p.take_trouble(), Some(LibraryTrouble::InUse));
    assert!(library.backups().is_empty() && library.is_held());
    // Nor is the user to be told of a mend, with a copy that isn't there.
    assert_eq!(hold::untold(library.root()), None);
    drop(p);
    let p = boot(library.root());
    let mended = told(&p);
    assert_eq!((mended.may_lack, library.backups().len()), (false, 1));
    let edited = "SELECT COUNT(*) FROM technique_markers WHERE \
                  technique_name_snapshot = 'Meanwhile'";
    assert!(count(&p, edited, &[]) > 0);
}

// Its copy was removed as that of a mend that failed, with the library as it
// was already written over.
#[test]
fn the_copy_stays_once_the_library_is_written_over_whatever_fails_then() {
    let library = Library::of_everything();
    let index = library.damaged_indexes();
    let (_, at, page) = index
        .iter()
        .find(|(what, ..)| what.starts_with("ones"))
        .unwrap();
    library.damage(*at, page);
    let damaged = library.file();
    let file = db_path(library.root());
    let half = library.root().join("vocara.rebuilding.db");
    let boot_with = |after: Box<dyn Fn()>| {
        set_debug_at_step(Some(Box::new(move |step| {
            if step == "written back" {
                after();
            }
        })));
        let p = boot(library.root());
        set_debug_at_step(None);
        p
    };
    let in_the_way = half.clone();
    let p = boot_with(Box::new(move || {
        fs::remove_file(&in_the_way).unwrap();
        fs::create_dir(&in_the_way).unwrap();
    }));
    assert!(told(&p).copy.is_some());
    drop(p);
    assert_eq!(library.backups().len(), 1);
    fs::remove_dir(&half).unwrap();

    fs::remove_dir_all(library.root().join("backups")).unwrap();
    library.replace(&damaged);
    let p = boot_with(Box::new(move || {
        // Damage of another kind: pages that nothing uses.
        let other = Connection::open(&file).unwrap();
        let forgotten = "PRAGMA writable_schema = ON; \
                         DELETE FROM sqlite_schema WHERE name = 'ix_clips_track'";
        other.execute_batch(forgotten).unwrap();
    }));
    assert_eq!(p.take_trouble(), Some(LibraryTrouble::Damaged));
    drop(p);
    let of_it_as_it_was = library.backups();
    assert_eq!(of_it_as_it_was.len(), 1);
    assert!(library.is_held() && moved(&library).is_empty());
    let copy = told(&boot(library.root())).copy.unwrap();
    assert!(of_it_as_it_was[0].ends_with(copy));
}

// The number in its header is all that holds it there.
#[test]
fn a_copy_opens_and_migrates_as_any_library_and_is_held_wherever_it_is_put() {
    let library = Library::of_everything();
    let whole = boot(library.root());
    let rows = all_rows(&whole);
    drop(whole);
    library.replace(&library.healthy);
    library.as_of_version_1();
    let old = library.file();
    let index = library.pages("ix_clips_track")[0];
    let mut damaged = old.clone();
    damaged[index..index + library.page_size].fill(0);
    library.replace(&damaged);
    drop(boot(library.root()));
    let copy = fs::read(library.backups().swap_remove(0)).unwrap();
    // As every version of the app reads it: 4 bytes at 60.
    assert_eq!(copy[60..64], [0, 0, 0, 1], "the version it is of");

    library.replace(&copy);
    let p = boot(library.root());
    assert_eq!(all_rows(&p), rows);
    assert!(LibraryCheck::new(p.db()).passed().is_err());
    drop(p);
    for _ in 1..=2 {
        let p = boot(library.root());
        assert!(moved(&library).is_empty() && library.deleted.exists());
        repair_answered(&p);
        LibraryCheck::new(p.db()).passed().unwrap();
        // For good: the number is gone, too.
        p.close().unwrap();
        library.put_back();
        library.replace(&copy);
    }
}

#[test]
fn a_healthy_library_is_never_written_to_by_a_look_at_it() {
    let library = Library::of_everything();
    let p = boot(library.root());
    let other = Connection::open(db_path(library.root())).unwrap();
    let version = || {
        let version = other.pragma_query_value(None, "data_version", |r| r.get::<_, i64>(0));
        version.unwrap()
    };
    let before = version();
    for _ in 1..=2 {
        LibraryCheck::new(p.db()).passed().unwrap();
        LibraryCheck::for_a_repair(p.db(), library.root())
            .passed()
            .unwrap();
    }
    assert_eq!(version(), before);
    assert!(!library.is_held() && library.backups().is_empty());
    assert_eq!(p.take_trouble(), None);
}

/// Numbers in a row that are the same in every run (xorshift).
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// One more damage to [file]: some of its pages as [old] had them, zeroed, in
/// each other's place, or with a bit flipped.
fn damage_somewhere(file: &mut [u8], old: &[u8], of_btrees: &[Vec<usize>], n: &mut Numbers) {
    let size = usize::from(u16::from_be_bytes([old[16], old[17]]));
    let btree = &of_btrees[n.below(of_btrees.len())];
    let at = btree[n.below(btree.len())];
    let page = at..at + size;
    match n.below(6) {
        // Writes to whole tables and indexes that a drive lost.
        0 | 1 => {
            for btree in of_btrees {
                if n.below(3) == 0 {
                    for at in btree.iter().filter(|at| **at + size <= old.len()) {
                        file[*at..at + size].copy_from_slice(&old[*at..at + size]);
                    }
                }
            }
        }
        2 if page.end <= old.len() => file[page.clone()].copy_from_slice(&old[page]),
        3 => file[page].fill(0),
        4 => {
            let from = btree[n.below(btree.len())];
            file.copy_within(from..from + size, at);
        }
        _ => file[at + n.below(size)] ^= 1 << n.below(8),
    }
}

// Whatever happens to the library, once or again, before a launch and after a
// mend: no audio that a row named, or an index alone, goes without a yes.
#[test]
fn no_mixture_of_damage_moves_audio_that_the_user_was_not_asked_about() {
    const ROUNDS: usize = 60;
    let (library, old) = evolved();
    let btrees: Vec<Vec<usize>> = library
        .found("SELECT DISTINCT name FROM dbstat")
        .iter()
        .map(|btree| library.pages(btree))
        .collect();
    let mut n = Numbers(0x5EED_0FDA_4A6E);
    let (mut opened, mut mended, mut asked) = (0, 0, 0);
    'rounds: for round in 0..ROUNDS {
        let mut file = library.healthy.clone();
        library.replace(&file);
        let _ = fs::remove_dir_all(library.root().join("backups"));
        let mut done = Vec::new();
        for _ in 0..1 + n.below(4) {
            for _ in 0..1 + n.below(3) {
                damage_somewhere(&mut file, &old, &btrees, &mut n);
            }
            library.restore(&file);
            for _ in 0..1 + n.below(2) {
                done.push("launch");
                let Ok(p) = boot_with(library.root(), fake_analyze(), None) else {
                    // Refused, and left as it is.
                    assert!(moved(&library).is_empty(), "{round}: {done:?}");
                    continue;
                };
                opened += 1;
                mended += usize::from(!library.backups().is_empty());
                assert!(moved(&library).is_empty(), "{round}: {done:?}");
                if n.below(2) == 0 {
                    done.push("repair");
                    let mut repaired = p.repair_library(None);
                    let mut about = Vec::new();
                    while let Ok(RepairOutcome::Asks { repairs, .. }) = &repaired {
                        assert!(moved(&library).is_empty(), "{round}: {done:?}, {repairs:?}");
                        about.push(repairs.clone());
                        // As often as not it is cancelled.
                        if n.below(2) == 0 {
                            break;
                        }
                        done.push("yes");
                        repaired = p.repair_library(about.last());
                    }
                    asked += about.len();
                    // What it said it would move, or remove with its audio.
                    let agreed = |f: &PathBuf| {
                        let mut about = about.iter();
                        about.any(|r| r.loose.files.contains(f) || r.with_audio > 0)
                    };
                    let gone = moved(&library);
                    let unasked: Vec<_> = gone.iter().filter(|f| !agreed(f)).collect();
                    assert!(
                        unasked.is_empty(),
                        "{round}: {done:?}, {about:?}: {unasked:?}"
                    );
                    if !gone.is_empty() {
                        // The library knows by now that it is done with them.
                        library.put_back();
                        continue 'rounds;
                    }
                }
            }
            file = library.file();
            if file.len() < library.healthy.len() {
                break;
            }
        }
    }
    assert!(opened > ROUNDS && mended > 0 && asked > 0);
}
