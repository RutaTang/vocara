//! A library whose file is damaged but still opens. Every pass that moves or
//! deletes files goes by what the library names, and rows can be missing from
//! a damaged one, or name something else, with every query answered.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::Connection;
use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::models::song_practice::SongPractice;
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::id::new_id;
use vocara_store::db::safe_migrator::SafeMigrator;
use vocara_store::repositories::SongPracticeRepository;
use vocara_store::Error;

use crate::support::*;

const TAKES: usize = 60;

/// A closed library of [`TAKES`] takes, and one the user deleted, whose audio
/// a boot on it would move to the trash.
struct Library {
    root: tempfile::TempDir,
    /// The database file as it was closed.
    healthy: Vec<u8>,
    page_size: usize,
    /// The takes' audio in the pool.
    in_use: Vec<PathBuf>,
    deleted: PathBuf,
}

impl Library {
    fn new() -> Library {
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

    fn root(&self) -> &Path {
        self.root.path()
    }

    /// Where in the file each page of [btree], a table or an index, starts.
    fn pages(&self, btree: &str) -> Vec<usize> {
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
    fn damage(&self, at: usize, page: &[u8]) {
        let mut file = self.healthy.clone();
        file[at..at + page.len()].copy_from_slice(page);
        self.replace(&file);
    }

    fn replace(&self, file: &[u8]) {
        for left in ["vocara.db-wal", "vocara.db-shm"] {
            let _ = fs::remove_file(self.root().join(left));
        }
        fs::write(db_path(self.root()), file).unwrap();
    }

    /// Takes the newest live row of [table] out of its page and leaves it in
    /// the indexes, as a drive does that lost the page's last write.
    fn lose_the_newest_row(&self, table: &str) {
        self.replace(&self.healthy);
        let pages = self.pages(table);
        let db = Connection::open(db_path(self.root())).unwrap();
        db.pragma_update(None, "foreign_keys", false).unwrap();
        let newest = format!("SELECT MAX(rowid) FROM {table} WHERE deleted_at IS NULL");
        db.execute(&format!("DELETE FROM {table} WHERE rowid = ({newest})"), [])
            .unwrap();
        db.close().unwrap();
        let without = fs::read(db_path(self.root())).unwrap();
        let page = |at: usize| at..at + self.page_size;
        let lost = |at: &usize| without[page(*at)] != self.healthy[page(*at)];
        let at = pages.into_iter().find(lost).unwrap();
        self.damage(at, &without[page(at)]);
    }

    /// Flips one bit of [text] wherever [btree] holds it.
    fn flip_a_bit(&self, btree: &str, text: &str) {
        let mut file = self.healthy.clone();
        for at in self.pages(btree) {
            let page = &self.healthy[at..at + self.page_size];
            for (i, held) in page.windows(text.len()).enumerate() {
                if held == text.as_bytes() {
                    file[at + i] ^= 1;
                }
            }
        }
        self.replace(&file);
    }

    /// What [sql] finds first in the library as it was closed.
    fn read(&self, sql: &str) -> String {
        self.replace(&self.healthy);
        let db = Connection::open(db_path(self.root())).unwrap();
        db.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// Boots on the library as it is now, and tells whether it left every
    /// file where it was.
    fn boot_leaves_everything(&self) -> bool {
        drop(boot(self.root()));
        self.in_use
            .iter()
            .chain([&self.deleted])
            .all(|f| f.exists())
            && !self.root().join("trash").exists()
    }
}

fn db_path(root: &Path) -> PathBuf {
    root.join("vocara.db")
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
    let btrees = [
        "clips",
        "assets",
        "practices",
        "ix_clips_track",
        "ix_assets_hash",
        "sqlite_autoindex_assets_1",
    ];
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
                    // As it was, for the next.
                    let trash = library.root().join("trash");
                    for f in library.in_use.iter().chain([&library.deleted]) {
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

    let hash = library.read("SELECT content_hash FROM assets");
    library.flip_a_bit("ix_assets_hash", &hash);
    assert!(library.boot_leaves_everything(), "an asset of another file");
}

#[test]
fn a_damaged_library_empties_no_trash_and_keeps_what_is_staged_until_it_is_restored() {
    let library = Library::new();
    let root = library.root();
    let song = library.read("SELECT id FROM practices");
    // What a save left staged, the trash of 1970, and the library as it was
    // before a migration; then a take a crash left as well.
    let leftover = root.join("technique_media").join("left.m4a");
    write(&leftover, b"left");
    let trashed = root.join("trash").join("1000-old.wav");
    write(&trashed, b"old");
    let thrown_away = &library.in_use[0];
    let name = thrown_away.file_name().unwrap().to_string_lossy();
    let named_again = root.join("trash").join(format!("2000-{name}"));
    fs::rename(thrown_away, &named_again).unwrap();
    let backup = root.join(SafeMigrator::BAK_NAME);
    write(&backup, &library.healthy);
    let take = root.join("audio").join(song).join("take.wav");
    let deleted = library.deleted.clone();
    let mut files = vec![leftover, trashed, named_again, backup, deleted];

    let asset = library.read("SELECT asset_id FROM clips");
    library.flip_a_bit("clips", &asset);
    drop(boot(root));
    assert!(files.iter().all(|f| f.exists()));
    write(&take, &mono_wav(4800));
    files.push(take);
    drop(boot(root));
    assert!(files.iter().all(|f| f.exists()), "with a take to recover");
    assert!(library.in_use[1..].iter().all(|f| f.exists()));

    library.replace(&library.healthy);
    let p = boot(root);
    let recovered = "SELECT COUNT(*) FROM tracks WHERE display_name LIKE '%(recovered)'";
    assert_eq!(count(&p, recovered, &[]), 1);
    assert!(files.iter().all(|f| !f.exists()));
    assert!(library.in_use.iter().all(|f| f.exists()));
}

// Nor is a file put back that it names: it may name another's.
#[test]
fn a_damaged_library_takes_nothing_out_of_the_trash() {
    let library = Library::new();
    let audio = &library.in_use[0];
    let entry = format!("2000-{}", audio.file_name().unwrap().to_string_lossy());
    let entry = library.root().join("trash").join(entry);
    write(&entry, &fs::read(audio).unwrap());
    fs::remove_file(audio).unwrap();
    fs::remove_file(&library.deleted).unwrap();
    library.lose_the_newest_row("clips");
    drop(boot(library.root()));
    assert!(entry.exists() && !audio.exists());
    library.replace(&library.healthy);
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
    let as_of_version_1 = || {
        let db = Connection::open(db_path(library.root())).unwrap();
        db.execute_batch(
            "DROP TABLE sync_state; DROP TABLE sync_quarantine; DROP TABLE asset_sync; \
             PRAGMA user_version = 1",
        )
        .unwrap();
    };
    library.damage(of_clips, &library.healthy[empty..empty + library.page_size]);
    as_of_version_1();
    let backup = library.root().join(SafeMigrator::BAK_NAME);
    for boot in ["first", "second"] {
        assert!(library.boot_leaves_everything(), "the {boot} boot");
        assert!(backup.exists());
    }

    fs::remove_file(&backup).unwrap();
    library.replace(&library.healthy);
    as_of_version_1();
    drop(boot(library.root()));
    assert!(!backup.exists());
    assert!(library.in_use.iter().all(|f| f.exists()));
    assert!(!library.deleted.exists());
}

// A repair takes a clip whose track is gone for a leftover, and the audio
// after it.
#[test]
fn a_repair_of_a_damaged_library_fails_and_changes_nothing() {
    let library = Library::new();
    library.lose_the_newest_row("tracks");
    let p = boot(library.root());
    let gone = "SELECT COUNT(*) FROM clips WHERE deleted_at IS NOT NULL";
    let before = count(&p, gone, &[]);
    assert!(matches!(p.repair_library(), Err(Error::Damaged(_))));
    assert_eq!(count(&p, gone, &[]), before);
    assert!(library.in_use.iter().all(|f| f.exists()));
    assert!(library.deleted.exists());
}
