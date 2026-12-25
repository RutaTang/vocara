//! A library whose file is damaged but still opens. Every pass that moves or
//! deletes files goes by what the library names, and rows can be missing from
//! a damaged one, or name something else, with every query answered.

use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::types::Value;
use rusqlite::Connection;
use vocara_model::diagnostics::DiagnosticsLog;
use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::models::song_practice::SongPractice;
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::id::new_id;
use vocara_services::persistence::{
    LibraryTrouble, OpenTrouble, Persistence, Removed, RepairOutcome, Repairs,
};
use vocara_store::db::hold;
use vocara_store::db::safe_migrator::SafeMigrator;
use vocara_store::db::schema::SYNCED_TABLES;
use vocara_store::error::Unwritable;
use vocara_store::repositories::{SongPracticeRepository, TechniqueRepository};
use vocara_store::Error;

use crate::support::*;

pub const TAKES: usize = 60;

/// A closed library of [`TAKES`] takes, and one the user deleted, whose audio
/// a boot on it would move to the trash.
pub struct Library {
    root: tempfile::TempDir,
    /// The database file as it was closed.
    pub healthy: Vec<u8>,
    pub page_size: usize,
    /// The takes' audio in the pool.
    pub in_use: Vec<PathBuf>,
    pub deleted: PathBuf,
}

impl Library {
    pub fn new() -> Library {
        let root = tempfile::tempdir().unwrap();
        let imports = tempfile::tempdir().unwrap();
        let p = boot(root.path());
        let song = create_practice(&p);
        let take = |i: usize| {
            let file = imports.path().join(format!("{i}.wav"));
            write(&file, &mono_wav(10 + i));
            let track = AudioTrack::new(new_id(), AudioTrackKind::Vocal, "Take", DateTime::now());
            Arc::new(track.with_audio(text(&file), 0, 100, Vec::new()))
        };
        let save = |vocal_tracks| {
            let song = SongPractice {
                vocal_tracks,
                ..song.clone()
            };
            p.song_repo().save_practice(&song).unwrap();
            reload(&p, &song.id).vocal_tracks
        };
        let mut takes = save((0..=TAKES).map(take).collect());
        let deleted = takes.pop().unwrap();
        save(takes.clone());
        // Past the sweep's day of grace for a save under way.
        p.db()
            .execute("UPDATE assets SET created_at = 1, updated_at = 1", [])
            .unwrap();
        p.close().unwrap();
        let audio = |t: &Arc<AudioTrack>| PathBuf::from(&t.primary_clip().unwrap().audio_file_path);
        let healthy = fs::read(db_path(root.path())).unwrap();
        Library {
            page_size: usize::from(u16::from_be_bytes([healthy[16], healthy[17]])),
            in_use: takes.iter().map(audio).collect(),
            deleted: audio(&deleted),
            healthy,
            root,
        }
    }

    /// [`Library::new`] with rows in every table.
    pub fn of_everything() -> Library {
        let mut library = Library::new();
        let db = Connection::open(db_path(library.root())).unwrap();
        let stamps = "created_at, updated_at, hlc_wall, hlc_ctr, hlc_node, hlc_packed";
        let from = |table: &str, columns: &str, letter: char, values: &str, of: &str| {
            db.execute_batch(&format!(
                "INSERT INTO {table} (id, {stamps}, {columns}) \
                 SELECT id || '{letter}', {stamps}, {values} FROM {of} WHERE deleted_at IS NULL"
            ))
            .unwrap();
        };
        from("practices", "title", 'P', "'Another song'", "tracks");
        let slot = "practice_id, kind";
        from("tracks", slot, 'A', "id, 'accompaniment'", "practices");
        from(
            "fx_buses",
            "practice_id, name",
            'B',
            "id, 'Bus'",
            "practices",
        );
        from(
            "interpretations",
            "practice_id, name",
            'I',
            "id, 'Slow'",
            "practices",
        );
        from("techniques", "name", 'T', "'Belt'", "practices");
        from(
            "practice_notes",
            "track_id, content",
            'N',
            "id, 'Breathe'",
            "tracks",
        );
        let marker = "track_id, technique_id, technique_name_snapshot";
        from(
            "technique_markers",
            marker,
            'M',
            "id, 'any', 'Belt'",
            "tracks",
        );
        let example = "asset_id, technique_id";
        let technique = "asset_id, (SELECT MAX(id) FROM techniques)";
        // Of one take: whatever loses the clips of the others may cost their audio.
        let a_clip = "(SELECT * FROM clips WHERE deleted_at IS NULL ORDER BY id LIMIT 1)";
        from("technique_media", example, 'E', technique, a_clip);
        let of_its_song = |id: &str, table: &str| {
            let song = "practice_id = tracks.practice_id AND deleted_at IS NULL";
            format!("{id} = (SELECT MAX(id) FROM {table} WHERE {song})")
        };
        db.execute_batch(&format!(
            "UPDATE tracks SET {}, {} WHERE deleted_at IS NULL; \
             UPDATE practices SET separation_asset_id = \
             (SELECT MIN(id) FROM assets WHERE deleted_at IS NULL); \
             INSERT INTO waveform_cache SELECT content_hash, 1, x'0000803F' FROM assets; \
             INSERT INTO asset_sync SELECT content_hash, 1 FROM assets; \
             INSERT INTO recordings_inflight SELECT id, practice_id, 1, 1 FROM tracks; \
             INSERT INTO sync_state SELECT id, 'any' FROM tracks; \
             INSERT INTO sync_quarantine SELECT 'practices', id, '', 1, '{{}}', '', 1 FROM tracks",
            of_its_song("bus_id", "fx_buses"),
            of_its_song("interpretation_id", "interpretations"),
        ))
        .unwrap();
        db.close().unwrap();
        library.healthy = fs::read(db_path(library.root())).unwrap();
        library
    }

    pub fn root(&self) -> &Path {
        self.root.path()
    }

    /// Changes the closed library as it was by [sql], which the references
    /// in it don't hold back.
    pub fn change(&self, sql: &str) {
        self.replace(&self.healthy);
        let db = Connection::open(db_path(self.root())).unwrap();
        db.pragma_update(None, "foreign_keys", false).unwrap();
        db.execute_batch(sql).unwrap();
        db.close().unwrap();
    }

    /// Leaves the closed library as version 1 of the app had it.
    pub fn as_of_version_1(&self) {
        let db = Connection::open(db_path(self.root())).unwrap();
        db.execute_batch(
            "DROP TABLE sync_state; DROP TABLE sync_quarantine; DROP TABLE asset_sync; \
             PRAGMA user_version = 1",
        )
        .unwrap();
    }

    /// The first column of what [sql] finds in the library as it was closed.
    pub fn found(&self, sql: &str) -> Vec<String> {
        self.replace(&self.healthy);
        let db = Connection::open(db_path(self.root())).unwrap();
        let mut found = db.prepare(sql).unwrap();
        let found = found.query_map([], |r| r.get(0)).unwrap();
        found.map(Result::unwrap).collect()
    }

    /// Every index damaged in the ways a page is, each page of it in turn:
    /// what it is, and where in the file which page goes.
    pub fn damaged_indexes(&self) -> Vec<(String, usize, Vec<u8>)> {
        let indexes = "SELECT name FROM sqlite_schema WHERE type = 'index' ORDER BY name";
        let indexes = self.found(indexes);
        let page = |at: usize| self.healthy[at..at + self.page_size].to_vec();
        let of_a_table = page(*self.pages("clips").last().unwrap());
        let mut emptied = vec![0; self.page_size];
        emptied[0] = 0x0A; // A leaf of an index, with no entries.
        emptied[5..7].copy_from_slice(&(self.page_size as u16).to_be_bytes());
        let mut damages = Vec::new();
        for index in indexes {
            for at in self.pages(&index) {
                let mut halved = page(at);
                let entries = u16::from_be_bytes([halved[3], halved[4]]);
                halved[3..5].copy_from_slice(&(entries / 2).to_be_bytes());
                for (what, page) in [
                    ("no entries", emptied.clone()),
                    ("half its entries", halved),
                    ("zeros", vec![0; self.page_size]),
                    ("ones", vec![0xFF; self.page_size]),
                    ("a page of a table", of_a_table.clone()),
                ] {
                    damages.push((format!("{what} at {at} in {index}"), at, page));
                }
            }
        }
        damages
    }

    /// Where in the file each page of [btree], a table or an index, starts.
    pub fn pages(&self, btree: &str) -> Vec<usize> {
        let db = Connection::open(db_path(self.root())).unwrap();
        let mut found = db
            .prepare("SELECT pageno FROM dbstat WHERE name = ? ORDER BY pageno")
            .unwrap();
        let pages = found.query_map([btree], |r| r.get::<_, u32>(0)).unwrap();
        pages
            .map(|p| (p.unwrap() as usize - 1) * self.page_size)
            .collect()
    }

    /// Puts [page] at [at] in the closed library.
    pub fn damage(&self, at: usize, page: &[u8]) {
        let mut file = self.healthy.clone();
        file[at..at + page.len()].copy_from_slice(page);
        self.replace(&file);
    }

    /// Puts [page] at [at] in the library [p] has open.
    pub fn turn_bad_while_open(&self, p: &Persistence, at: usize, page: &[u8]) {
        // All of it in the file, and none of it in memory.
        let settled = "PRAGMA wal_checkpoint(TRUNCATE); PRAGMA shrink_memory";
        p.db().execute_batch(settled).unwrap();
        let mut file = OpenOptions::new();
        let mut file = file.write(true).open(db_path(self.root())).unwrap();
        file.seek(SeekFrom::Start(at as u64)).unwrap();
        file.write_all(page).unwrap();
        // Closed, it would give up the locks SQLite has on the file.
        std::mem::forget(file);
    }

    /// Puts [file] in the closed library's place, as one that was never
    /// damaged.
    pub fn replace(&self, file: &[u8]) {
        self.restore(file);
        let _ = fs::remove_file(self.root().join(hold::FILE_NAME));
    }

    /// Puts [file] in the closed library's place, as the user does.
    pub fn restore(&self, file: &[u8]) {
        for left in ["vocara.db-wal", "vocara.db-shm"] {
            let _ = fs::remove_file(self.root().join(left));
        }
        fs::write(db_path(self.root()), file).unwrap();
    }

    /// Takes the newest live row of [table] out of its page and leaves it in
    /// the indexes, as a drive does that lost the page's last write.
    pub fn lose_the_newest_row(&self, table: &str) {
        self.replace(&self.healthy);
        let pages = self.pages(table);
        let newest = format!("SELECT MAX(rowid) FROM {table} WHERE deleted_at IS NULL");
        self.change(&format!("DELETE FROM {table} WHERE rowid = ({newest})"));
        let without = fs::read(db_path(self.root())).unwrap();
        let page = |at: usize| at..at + self.page_size;
        let lost = |at: &usize| without[page(*at)] != self.healthy[page(*at)];
        let at = pages.into_iter().find(lost).unwrap();
        self.damage(at, &without[page(at)]);
    }

    /// Flips one bit of [text] wherever [btree] holds it, but not where it is
    /// a file's name in a path.
    pub fn flip_a_bit(&self, btree: &str, text: &str) {
        self.replace(&self.healthy);
        let mut file = self.healthy.clone();
        for at in self.pages(btree) {
            let page = &self.healthy[at..at + self.page_size];
            for (i, held) in page.windows(text.len()).enumerate() {
                if held == text.as_bytes() && page[i - 1] != b'/' {
                    file[at + i] ^= 1;
                }
            }
        }
        self.replace(&file);
    }

    /// What [sql] finds first in the library as it was closed.
    pub fn read(&self, sql: &str) -> String {
        self.found(sql).swap_remove(0)
    }

    /// The library's file as it is now.
    pub fn file(&self) -> Vec<u8> {
        fs::read(db_path(self.root())).unwrap()
    }

    /// Whether nothing is removed from it unasked.
    pub fn is_held(&self) -> bool {
        self.root().join(hold::FILE_NAME).exists()
    }

    /// Whether the audio of every take is in its place, whole.
    pub fn has_all_its_audio(&self) -> bool {
        let mut takes = self.in_use.iter().enumerate();
        takes.all(|(i, f)| fs::read(f).is_ok_and(|audio| audio == mono_wav(10 + i)))
    }

    /// The copies of it that were made, the oldest first.
    pub fn backups(&self) -> Vec<PathBuf> {
        let Ok(dir) = fs::read_dir(self.root().join("backups")) else {
            return Vec::new();
        };
        let mut copies: Vec<PathBuf> = dir.map(|e| e.unwrap().path()).collect();
        copies.sort();
        copies
    }

    /// Takes the audio out of the trash again.
    pub fn put_back(&self) {
        let trash = self.root().join("trash");
        for f in self.in_use.iter().chain([&self.deleted]) {
            let name = format!("-{}", f.file_name().unwrap().to_string_lossy());
            let Ok(entries) = fs::read_dir(&trash) else {
                continue;
            };
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().ends_with(&name) {
                    fs::rename(e.path(), f).unwrap();
                }
            }
        }
        let _ = fs::remove_dir_all(&trash);
    }

    /// Boots on the library as it is now, and tells whether it left every
    /// file where it was.
    pub fn boot_leaves_everything(&self) -> bool {
        drop(boot(self.root()));
        self.in_use
            .iter()
            .chain([&self.deleted])
            .all(|f| f.exists())
            && !self.root().join("trash").exists()
    }
}

pub fn db_path(root: &Path) -> PathBuf {
    root.join("vocara.db")
}

/// Every row of what the user made, all of it but the assets, which a sweep
/// may change.
pub fn all_rows(p: &Persistence) -> Vec<String> {
    let tables = SYNCED_TABLES.iter().filter(|t| **t != "assets");
    let mut rows = Vec::new();
    for table in tables {
        let sql = format!("SELECT * FROM {table} NOT INDEXED ORDER BY id");
        let of_table = p.db().query(&sql, [], |r| {
            let columns = 0..r.as_ref().column_count();
            let values = columns.map(|i| r.get::<_, Value>(i));
            Ok(format!(
                "{table} {:?}",
                values.collect::<Result<Vec<_>, _>>()?
            ))
        });
        rows.extend(of_table.unwrap());
    }
    rows
}

/// The live rows of what the user made.
pub fn live_rows(p: &Persistence) -> i64 {
    let tables = SYNCED_TABLES.iter().filter(|t| **t != "assets");
    let live = |t| {
        count(
            p,
            &format!("SELECT COUNT(*) FROM {t} WHERE deleted_at IS NULL"),
            &[],
        )
    };
    tables.map(live).sum()
}

/// What a repair asks about.
pub fn asked(p: &Persistence) -> Repairs {
    match p.repair_library(None).unwrap() {
        RepairOutcome::Asks { repairs, .. } => repairs,
        done => panic!("{done:?}"),
    }
}

/// The songs as Home lists them, each with its number of takes.
pub fn listed(p: &Persistence) -> Vec<(String, usize)> {
    let songs = p.song_repo().list_practice_summaries().unwrap();
    songs.into_iter().map(|s| (s.id, s.take_count)).collect()
}

/// The song with the most takes.
pub fn main_song(p: &Persistence) -> String {
    let songs = listed(p).into_iter();
    songs.max_by_key(|(_, takes)| *takes).unwrap().0
}

#[test]
fn a_healthy_library_gives_up_only_the_deleted_take() {
    let library = Library::new();
    drop(boot(library.root()));
    assert!(library.in_use.iter().all(|f| f.exists()));
    assert!(!library.deleted.exists());
}

// Counting its rows read each page's header, not the rows: with another
// page's content on one page of its clips, a library of 60 takes had the
// audio of 21 moved to the trash, which is emptied after 30 days.
#[test]
fn a_boot_on_damage_that_still_parses_moves_no_audio() {
    let library = Library::new();
    let size = library.page_size;
    let btrees = ["clips", "assets", "practices"];
    let pages = btrees.map(|btree| library.pages(btree));
    let of_tracks = *library.pages("tracks").last().unwrap();
    let of_clips = *pages[0].last().unwrap();
    let mut left = Vec::new();
    for (btree, pages) in btrees.into_iter().zip(&pages) {
        let other = if btree == "clips" {
            of_tracks
        } else {
            of_clips
        };
        for &at in pages {
            let page = library.healthy[at..at + size].to_vec();
            let mut hole = page.clone();
            hole[size - 512..].fill(0);
            let damages = [
                ("zeros", vec![0; size]),
                ("ones", vec![0xFF; size]),
                ("a hole", hole),
                (
                    "another page",
                    library.healthy[other..other + size].to_vec(),
                ),
            ];
            for (what, page) in damages {
                library.damage(at, &page);
                if !library.boot_leaves_everything() {
                    left.push(format!("{what} on {btree} at {at}"));
                    library.put_back();
                }
            }
        }
    }
    assert!(left.is_empty(), "files moved: {left:#?}");
}

// Each left a file that parses, and SQLite's quick check passes the last two.
#[test]
fn a_boot_moves_no_audio_after_a_lost_write_or_a_flipped_bit() {
    let library = Library::new();
    library.lose_the_newest_row("clips");
    assert!(library.boot_leaves_everything(), "a lost write");

    let asset = library.read("SELECT asset_id FROM clips");
    library.flip_a_bit("clips", &asset);
    assert!(library.boot_leaves_everything(), "a clip of another asset");

    // The asset of another file, but the index still tells of the right one.
    let hash = library.read("SELECT content_hash FROM assets");
    library.flip_a_bit("assets", &hash);
    assert!(library.boot_leaves_everything(), "an asset of another file");
}

#[test]
fn a_library_once_damaged_removes_nothing_until_a_repair_even_when_it_is_restored() {
    let library = Library::new();
    let root = library.root();
    let song = library.read("SELECT id FROM practices");
    // What a save left staged, the trash of 1970, and the library as it was
    // before a migration; then a take a crash left as well.
    let leftover = root.join("technique_media").join("left.m4a");
    write(&leftover, b"left");
    let trashed = root.join("trash").join("1000-old.wav");
    write(&trashed, b"old");
    let backup = root.join(SafeMigrator::BAK_NAME);
    write(&backup, &library.healthy);
    let take = root.join("audio").join(song).join("take.wav");
    write(&take, &mono_wav(4800));
    let files = [&leftover, &trashed, &backup, &take, &library.deleted];
    let stay = |when: &str| {
        for f in files {
            assert!(f.exists(), "{when}: {f:?}");
        }
        assert!(library.has_all_its_audio(), "{when}");
    };
    let recovered = "SELECT COUNT(*) FROM tracks WHERE display_name LIKE '%(recovered)'";

    let asset = library.read("SELECT asset_id FROM clips");
    library.flip_a_bit("clips", &asset);
    drop(boot(root));
    stay("damaged");
    let p = boot(root);
    stay("mended");
    assert_eq!(count(&p, recovered, &[]), 1, "the take is there as ever");
    drop(p);

    // The staged file is all that this one has of the take.
    library.restore(&library.healthy);
    for launch in ["first", "second"] {
        let p = boot(root);
        stay(&format!("the {launch} launch once restored"));
        assert_eq!(count(&p, recovered, &[]), 1);
        assert_eq!(p.take_trouble().is_some(), launch == "first", "no nagging");
        p.trouble_told();
    }
    let p = boot(root);
    let (repairs, _) = repair_answered(&p);
    assert_eq!(repairs.loose.files, [library.deleted.as_path()]);
    assert!(!library.is_held());
    drop(p);
    // As many days as ever from here on for what is in the trash.
    let p = boot(root);
    assert!(!trashed.exists() && !backup.exists() && !take.exists());
    assert!(!leftover.exists() && !library.deleted.exists());
    let trash = fs::read_dir(root.join("trash")).unwrap();
    let trash = trash.map(|e| e.unwrap().file_name().to_string_lossy().into_owned());
    let trash: Vec<String> = trash.collect();
    assert!(trash.iter().any(|entry| entry.ends_with("-old.wav")));
    assert_eq!(count(&p, recovered, &[]), 1);
    assert!(library.has_all_its_audio());
}

// Nor is a file put back that it names: it may name another's.
#[test]
fn a_library_that_can_not_be_mended_takes_nothing_out_of_the_trash() {
    let library = Library::new();
    let audio = &library.in_use[0];
    let entry = format!("2000-{}", audio.file_name().unwrap().to_string_lossy());
    let entry = library.root().join("trash").join(entry);
    write(&entry, &fs::read(audio).unwrap());
    fs::remove_file(audio).unwrap();
    let page = *library.pages("clips").last().unwrap();
    library.damage(page, &vec![0; library.page_size]);
    drop(boot(library.root()));
    assert!(entry.exists() && !audio.exists());
    library.restore(&library.healthy);
    drop(boot(library.root()));
    assert!(audio.exists() && !entry.exists());
}

// A table whose first page is another's empty one reads as empty, and its copy
// in a migration is sound: with every clip gone, all the audio went.
#[test]
fn a_library_migrated_from_a_damaged_one_moves_no_audio() {
    let library = Library::new();
    let first_page = |table: &str| {
        let sql = "SELECT CAST(rootpage AS TEXT) FROM sqlite_schema WHERE name";
        let number = library.read(&format!("{sql} = '{table}'"));
        (number.parse::<usize>().unwrap() - 1) * library.page_size
    };
    let (of_clips, empty) = (first_page("clips"), first_page("technique_markers"));
    library.damage(of_clips, &library.healthy[empty..empty + library.page_size]);
    library.as_of_version_1();
    for boot in ["first", "second"] {
        assert!(library.boot_leaves_everything(), "the {boot} boot");
        assert!(library.is_held());
        assert_eq!(library.backups().len(), 1, "the library as it was");
    }

    fs::remove_dir_all(library.root().join("backups")).unwrap();
    library.replace(&library.healthy);
    library.as_of_version_1();
    drop(boot(library.root()));
    assert!(!library.root().join(SafeMigrator::BAK_NAME).exists());
    assert!(library.has_all_its_audio());
    assert!(!library.deleted.exists() && library.backups().is_empty());
}

// With the entries of one index gone and every row there, a launch showed no
// takes, or no songs, and a repair took all 31 clips of a library for those of
// deleted takes, and deleted them.
#[test]
fn an_index_damaged_at_rest_is_made_again_at_launch() {
    let library = Library::of_everything();
    let whole = boot(library.root());
    let (rows, songs) = (all_rows(&whole), listed(&whole));
    assert!(songs.iter().any(|(_, takes)| *takes == TAKES));
    drop(whole);
    let mut wrong = Vec::new();
    for (what, at, page) in library.damaged_indexes() {
        library.damage(at, &page);
        let p = boot(library.root());
        let trouble = p.take_trouble();
        let (_, report) = repair_answered(&p);
        let same = listed(&p) == songs && all_rows(&p) == rows;
        // Told, but not that something may be missing.
        let told = matches!(&trouble, Some(LibraryTrouble::WasDamaged(m)) if !m.may_lack);
        let lost = report.mended.is_some() || report.repairs.removals() > 0;
        if !same || !library.has_all_its_audio() || !told || lost {
            wrong.push(format!("{what}: {trouble:?}, {report:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// The migration refuses damage of any kind, and the library with it.
#[test]
fn an_index_damaged_before_a_migration_is_made_again_for_it() {
    let library = Library::of_everything();
    let whole = boot(library.root());
    let (rows, songs) = (all_rows(&whole), listed(&whole));
    drop(whole);
    let of_takes = library.pages("sqlite_autoindex_tracks_1")[0];
    library.replace(&library.healthy);
    library.as_of_version_1();
    let mut old = fs::read(db_path(library.root())).unwrap();
    old[of_takes..of_takes + library.page_size].fill(0);
    library.replace(&old);
    let p = boot(library.root());
    assert_eq!((all_rows(&p), listed(&p)), (rows, songs));
    assert!(library.in_use.iter().all(|f| f.exists()));
}

#[test]
fn a_repair_with_any_index_damaged_makes_it_again_and_loses_not_one_row() {
    let library = Library::of_everything();
    let whole = boot(library.root());
    let (rows, songs) = (all_rows(&whole), listed(&whole));
    drop(whole);
    let mut wrong = Vec::new();
    for (what, at, page) in library.damaged_indexes() {
        library.replace(&library.healthy);
        let p = boot(library.root());
        library.turn_bad_while_open(&p, at, &page);
        // The launch has taken the deleted take's audio, so nothing is left
        // to ask about.
        let report = repair(&p);
        let same = listed(&p) == songs && all_rows(&p) == rows;
        let mended = report.mended.as_ref().is_some_and(|m| !m.may_lack);
        if !same || !library.has_all_its_audio() || !mended || report.repairs.removals() > 0 {
            wrong.push(format!("{what}: {report:?}"));
        }
        assert!(!library.is_held(), "{what}");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// A repair takes a clip whose track is gone for a leftover, and the audio
// after it.
#[test]
fn a_repair_of_a_damaged_library_fails_and_changes_nothing() {
    let library = Library::new();
    let page = *library.pages("tracks").last().unwrap();
    library.damage(page, &vec![0; library.page_size]);
    let p = boot(library.root());
    assert_eq!(p.take_trouble(), Some(LibraryTrouble::Damaged));
    let gone = "SELECT COUNT(*) FROM clips WHERE deleted_at IS NOT NULL";
    let before = count(&p, gone, &[]);
    assert!(matches!(p.repair_library(None), Err(Error::Damaged(_))));
    assert_eq!(count(&p, gone, &[]), before);
    assert!(library.in_use.iter().all(|f| f.exists()));
    assert!(library.deleted.exists());
}

// With its techniques damaged, the technique library couldn't load while a
// repair found everything consistent.
#[test]
fn a_repair_with_any_table_the_user_filled_damaged_says_so_and_changes_nothing() {
    let library = Library::of_everything();
    let log = tempfile::tempdir().unwrap();
    DiagnosticsLog::instance().bind_directory(log.path());
    let failures = || {
        DiagnosticsLog::instance().flush();
        let log = fs::read_to_string(log.path().join("diagnostics.log")).unwrap_or_default();
        log.matches("repairLibrary failed").count()
    };
    let tables = library.found("SELECT name FROM sqlite_schema WHERE type = 'table'");
    // The others are made again: another test's.
    let tables = tables.iter().filter(|t| SYNCED_TABLES.contains(&&t[..]));
    let mut wrong = Vec::new();
    for table in tables {
        library.replace(&library.healthy);
        let page = library.pages(table)[0];
        let p = boot(library.root());
        library.turn_bad_while_open(&p, page, &vec![0; library.page_size]);
        let (file, logged) = (fs::read(db_path(library.root())).unwrap(), failures());
        let repaired = p.repair_library(None);
        let same = fs::read(db_path(library.root())).unwrap() == file;
        let audio = library.in_use.iter().all(|f| f.exists());
        let failed = matches!(repaired, Err(Error::Damaged(_)));
        if !failed || !same || !audio || failures() == logged || !library.backups().is_empty() {
            wrong.push(format!("{table}: {repaired:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// Leftovers of a deleted take, one of them with its audio still there.
#[test]
fn a_repair_asks_before_it_removes_what_still_has_its_audio() {
    let library = Library::of_everything();
    library.change(
        "UPDATE tracks SET deleted_at = 1 WHERE id = \
         (SELECT track_id FROM clips WHERE deleted_at IS NULL LIMIT 1)",
    );
    let p = boot(library.root());
    let before = all_rows(&p);
    let live = live_rows(&p);
    let repairs = asked(&p);
    let removed = [Removed::Clip, Removed::Note, Removed::Marker].map(|what| (what, 1));
    let expected = Repairs {
        removed: removed.into(),
        with_audio: 1,
        rows: repairs.rows.clone(),
        named: repairs.named.clone(),
        ..Repairs::default()
    };
    assert_eq!(repairs, expected);
    assert_eq!(repairs.rows.len(), 3);
    // The take is named by its own name and its song's.
    let clip = "a clip of \u{201c}Take\u{201d} of \u{201c}Song\u{201d}".to_string();
    assert!(repairs.named.contains(&clip), "{:?}", repairs.named);
    // Leave to do something else is none to do this.
    let other = p.repair_library(Some(&Repairs::default())).unwrap();
    assert!(matches!(other, RepairOutcome::Asks { .. }), "{other:?}");
    assert_eq!(all_rows(&p), before);
    assert!(library.in_use.iter().all(|f| f.exists()));
    assert!(library.backups().is_empty());

    let report = repair_agreed(&p, &repairs);
    assert_eq!(report.repairs, repairs);
    assert_eq!(live_rows(&p), live - 3);
    let backup = report.backup.unwrap();
    assert_eq!(library.backups(), [backup.as_path()]);
    drop(p);
    // What was removed is in the copy.
    library.replace(&fs::read(backup).unwrap());
    let restored = boot(library.root());
    assert_eq!(all_rows(&restored), before);
}

#[test]
fn a_repair_asks_before_it_removes_more_than_a_handful() {
    let library = Library::of_everything();
    let notes_of_deleted_takes = |n: usize| {
        library.change(&format!(
            "UPDATE technique_markers SET deleted_at = updated_at; \
             UPDATE clips SET deleted_at = updated_at; \
             UPDATE tracks SET deleted_at = updated_at WHERE id IN (SELECT track_id FROM practice_notes \
             WHERE deleted_at IS NULL ORDER BY id LIMIT {n})"
        ));
        boot(library.root())
    };
    let p = notes_of_deleted_takes(6);
    assert_eq!(asked(&p).removed, [(Removed::Note, 6)].into());
    drop(p);
    let p = notes_of_deleted_takes(5);
    assert_eq!(repair(&p).repairs.removed, [(Removed::Note, 5)].into());
}

// Whatever is lost, whatever names it: each repaired, or the sweeps would
// never run again on that library.
#[test]
fn a_row_whose_parent_is_gone_stops_the_sweeps_until_a_repair_that_asks_first() {
    let library = Library::of_everything();
    let named = library.found(
        "SELECT t.name || ' ' || f.\"from\" || ' ' || f.\"table\" FROM sqlite_schema t \
         JOIN pragma_foreign_key_list(t.name) f WHERE t.type = 'table'",
    );
    assert_eq!(named.len(), 12);
    for reference in named {
        let [table, column, parent] = reference.split(' ').collect::<Vec<_>>()[..] else {
            panic!("{reference}");
        };
        library.change(&format!(
            "DELETE FROM {parent} WHERE id = \
             (SELECT MAX({column}) FROM {table} WHERE deleted_at IS NULL)"
        ));
        let lost = fs::read(db_path(library.root())).unwrap();
        assert!(library.boot_leaves_everything(), "{reference}");
        library.replace(&lost);
        let p = boot(library.root());
        let before = all_rows(&p);
        let repairs = asked(&p);
        let lost = repairs.bereft > 0 || repairs.ask_anyway;
        assert!(lost, "{reference}: {repairs:?}");
        assert_eq!(all_rows(&p), before, "{reference}");
        assert!(library.is_held(), "{reference}");
        let report = repair_agreed(&p, &repairs);
        assert!(!library.is_held(), "{reference}");
        assert!(repairs.removals() + repairs.cleared > 0, "{reference}");
        assert!(report.backup.is_some(), "{reference}");
        // It sweeps last, and the next launch does again: of all but what
        // the songs' separations name.
        assert!(!library.deleted.exists(), "{reference}");
        let none_in_use = "UPDATE clips SET deleted_at = updated_at WHERE deleted_at IS NULL; \
             UPDATE technique_media SET deleted_at = updated_at";
        p.db().execute_batch(none_in_use).unwrap();
        p.close().unwrap();
        let p = boot(library.root());
        let swept = "SELECT COUNT(*) FROM assets WHERE deleted_at IS NULL";
        assert!(count(&p, swept, &[]) <= 1, "{reference}");
        drop(p);
        library.put_back();
    }
}

// However few, and with no audio to lose: the library lost the take, and a
// backup may have it.
#[test]
fn a_repair_asks_before_it_removes_one_note_whose_take_the_library_lost() {
    let library = Library::of_everything();
    library.change(
        "UPDATE practice_notes SET track_id = 'lost' WHERE id = \
         (SELECT MIN(id) FROM practice_notes)",
    );
    let p = boot(library.root());
    let repairs = asked(&p);
    assert_eq!((repairs.removals(), repairs.bereft), (1, 1));
    assert_eq!(repairs.with_audio, 0);
    // It is of nothing that has a name: it was asked about as "a note".
    assert!(repairs.named.is_empty(), "{:?}", repairs.named);
    let report = repair_agreed(&p, &repairs);
    assert_eq!(report.repairs.removed[&Removed::Note], 1);
}

#[test]
fn a_library_that_no_copy_can_be_made_of_is_not_repaired() {
    let library = Library::of_everything();
    write(&library.root().join("backups"), b"in the way");
    library.change(
        "UPDATE tracks SET deleted_at = 1 WHERE id = \
         (SELECT track_id FROM clips WHERE deleted_at IS NULL LIMIT 1)",
    );
    let p = boot(library.root());
    let before = all_rows(&p);
    let repairs = asked(&p);
    let repaired = p.repair_library(Some(&repairs));
    assert!(
        matches!(repaired, Err(Error::NotBackedUp { .. })),
        "{repaired:?}"
    );
    assert_eq!(all_rows(&p), before);
    drop(p);

    library.put_back();
    let (_, at, page) = library.damaged_indexes().swap_remove(0);
    library.damage(at, &page);
    let file = fs::read(db_path(library.root())).unwrap();
    assert!(library.boot_leaves_everything());
    let p = boot(library.root());
    let repaired = p.repair_library(None);
    assert!(
        matches!(repaired, Err(Error::NotBackedUp { .. })),
        "{repaired:?}"
    );
    let now = fs::read(db_path(library.root())).unwrap();
    assert_eq!(
        now[at..at + library.page_size],
        file[at..at + library.page_size]
    );
}

// Told apart from what a second try could mend: it can't.
#[test]
fn a_library_cut_off_is_said_to_be_damaged_and_left_as_it_is() {
    let library = Library::of_everything();
    let refuses = |file: &[u8]| {
        library.replace(file);
        let refused = boot_with(library.root(), fake_analyze(), None).unwrap_err();
        let trouble = refused.trouble(library.root());
        assert_eq!(trouble, Some(OpenTrouble::Damaged), "{refused:?}");
        assert!(fs::read(db_path(library.root())).unwrap() == file);
    };
    for percent in [5, 60, 90] {
        refuses(&library.healthy[..library.healthy.len() * percent / 100]);
    }
    // Of an earlier version, which is migrated first: from a page that can't
    // be read, and from a song whose title is gone, which a copy takes along.
    library.replace(&library.healthy);
    let page = *library.pages("clips").last().unwrap();
    library.as_of_version_1();
    let earlier = fs::read(db_path(library.root())).unwrap();
    let mut unread = earlier.clone();
    unread[page..page + library.page_size].fill(0xFF);
    refuses(&unread);

    library.replace(&earlier);
    let change = |sql: &str| {
        let db = Connection::open(db_path(library.root())).unwrap();
        db.execute_batch(sql).unwrap();
        db.close().unwrap();
    };
    let declared = |was: &str, is: &str| {
        change(&format!(
            "PRAGMA writable_schema = ON; UPDATE sqlite_schema \
             SET sql = replace(sql, '\"title\" TEXT{was}', '\"title\" TEXT{is}')"
        ));
    };
    declared(" NOT NULL", "");
    change("UPDATE practices SET title = NULL");
    declared("", " NOT NULL");
    refuses(&fs::read(db_path(library.root())).unwrap());
}

#[test]
fn a_library_that_can_not_be_written_to_says_why() {
    let library = Library::new();
    let p = boot(library.root());
    assert_eq!(p.why_unwritable(), None);
    let files = || fs::read_dir(library.root()).unwrap().count();
    let before = files();
    p.db().execute_batch("PRAGMA query_only = ON").unwrap();
    assert_eq!(p.why_unwritable(), Some(Unwritable::ReadOnly));
    let trouble = LibraryTrouble::Unwritable(Unwritable::ReadOnly);
    assert_eq!(p.take_trouble(), Some(trouble));
    assert_eq!(p.take_trouble(), None, "told once a run");
    p.db().execute_batch("PRAGMA query_only = OFF").unwrap();
    assert_eq!(p.why_unwritable(), None);
    assert_eq!(files(), before);
    p.close().unwrap();

    // SAFETY: `geteuid` has no preconditions and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped in part: root may write what is read-only");
        return;
    }
    let allow = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let open = || boot_with(library.root(), fake_analyze(), None);
    // The folder: with no -wal file in it, the library doesn't open.
    allow(library.root(), 0o555);
    let refused = open().unwrap_err();
    let trouble = refused.trouble(library.root());
    allow(library.root(), 0o755);
    let read_only = OpenTrouble::Unwritable(Unwritable::ReadOnly);
    assert_eq!(trouble, Some(read_only), "{refused:?}");
    // The file, which leaves one there.
    allow(&db_path(library.root()), 0o444);
    let p = open().unwrap();
    assert_eq!(p.why_unwritable(), Some(Unwritable::ReadOnly));
    drop(p);
    allow(&db_path(library.root()), 0o644);
    assert!(library.root().join("vocara.db-wal").exists());
    // The folder again.
    allow(library.root(), 0o555);
    let opened = open().map(|p| p.why_unwritable());
    allow(library.root(), 0o755);
    assert_eq!(opened.unwrap(), Some(Unwritable::ReadOnly));
}

// "Everything looks consistent", of a song that nothing would open again.
#[test]
fn a_repair_asks_before_it_clears_a_setting_that_cant_be_read() {
    let library = Library::of_everything();
    let take = "the take \u{201c}Take\u{201d} of \u{201c}Song\u{201d}";
    let bus = "the bus \u{201c}Bus\u{201d} of \u{201c}Song\u{201d}";
    let song = "(SELECT practice_id FROM clips c JOIN tracks t ON t.id = c.track_id)";
    for (table, column, named) in [
        (
            "practices",
            "reverb_json",
            "the reverb of the song \u{201c}Song\u{201d}".to_string(),
        ),
        ("tracks", "fx_json", format!("the effects of {take}")),
        ("tracks", "sends_json", format!("the sends of {take}")),
        ("fx_buses", "fx_json", format!("the effects of {bus}")),
        ("fx_buses", "sends_json", format!("the sends of {bus}")),
        (
            "techniques",
            "aliases_json",
            "the aliases of the technique \u{201c}Belt\u{201d}".to_string(),
        ),
        (
            "techniques",
            "tags_json",
            "the tags of the technique \u{201c}Belt\u{201d}".to_string(),
        ),
    ] {
        let of_the_song = match table {
            "practices" => format!("id = {song}"),
            "tracks" => format!("kind = 'vocal' AND practice_id = {song}"),
            "fx_buses" => format!("practice_id = {song}"),
            _ => "true".to_string(),
        };
        let row =
            format!("(SELECT MIN(id) FROM {table} WHERE deleted_at IS NULL AND {of_the_song})");
        let id = library.read(&format!("SELECT {row}"));
        library.change(&format!(
            "UPDATE {table} SET {column} = '{{\"a\"2}}' WHERE id = '{id}'"
        ));
        let p = boot(library.root());
        let song = main_song(&p);
        let opens = || match table {
            "techniques" => p.tech_repo().get_technique(&id).is_ok(),
            _ => p.song_repo().get_practice(&song).is_ok(),
        };
        assert!(!opens(), "{table}.{column}");

        // Until it is agreed to, it changes nothing.
        let before = all_rows(&p);
        let repairs = asked(&p);
        assert_eq!(
            (repairs.unread, repairs.removals(), repairs.cleared),
            (1, 0, 0)
        );
        assert_eq!(repairs.unread_named, [named]);
        assert_eq!(all_rows(&p), before);
        assert!(!opens() && library.backups().is_empty());

        let report = repair_agreed(&p, &repairs);
        assert_eq!((report.repairs, report.unrepaired), (repairs, 0));
        assert_eq!(report.backup, library.backups().pop());
        assert!(opens(), "{table}.{column}");
        let after = all_rows(&p);
        let changed = before.iter().zip(&after).filter(|(old, new)| old != new);
        let changed: Vec<_> = changed.map(|(old, _)| old).collect();
        assert_eq!((changed.len(), after.len()), (1, before.len()));
        assert!(changed[0].starts_with(table) && changed[0].contains(&id));
        assert_eq!(repair(&p).repairs, Repairs::default());
        assert!(library.has_all_its_audio());
        drop(p);
        fs::remove_dir_all(library.root().join("backups")).unwrap();
    }
}

// It opens without them (and says so), and they are the user's to replace.
#[test]
fn a_repair_names_the_song_whose_lyrics_cant_be_read_and_leaves_them() {
    let library = Library::new();
    library.change("UPDATE practices SET lyrics_json = '[{\"text\"2}]'");
    let p = boot(library.root());
    let before = all_rows(&p);
    let report = repair(&p);
    assert_eq!(report.lyrics_unread, ["the song \u{201c}Song\u{201d}"]);
    assert_eq!((report.repairs, report.backup), (Repairs::default(), None));
    assert_eq!(all_rows(&p), before);
}

// Nothing is lost by it, and so nothing is asked.
#[test]
fn a_repair_puts_back_a_number_that_kept_a_song_from_opening() {
    let library = Library::new();
    let a_take = "id = (SELECT MIN(id) FROM tracks WHERE deleted_at IS NULL)";
    library.change(&format!("UPDATE tracks SET volume = '' WHERE {a_take}"));
    let p = boot(library.root());
    let song = main_song(&p);
    assert!(p.song_repo().get_practice(&song).is_err());
    let report = repair(&p);
    assert_eq!((report.repairs.put_back, report.unrepaired), (1, 0));
    assert_eq!(report.backup, library.backups().pop());
    assert_eq!(reload(&p, &song).vocal_tracks.len(), TAKES);
    assert_eq!(repair(&p).repairs, Repairs::default());
    drop(p);

    // Not what could have been anything.
    library.change(&format!("UPDATE tracks SET volume = '2x' WHERE {a_take}"));
    let report = repair(&boot(library.root()));
    assert_eq!((report.repairs, report.unrepaired), (Repairs::default(), 1));
}
