//! Port of the repository-level cases of
//! `client/test/integrity_checker_test.dart`: the checker over what the
//! song repository writes.
//!
//! The Dart suite seeded every case through the repository; the checker's
//! own tests (`sync::integrity_checker`) seed the same rows by hand. These
//! keep the cases whose input is the repository's output — a practice, a
//! take and its clip, FX buses — so a change in what a save writes that the
//! checker would misread surfaces here.

use std::sync::Arc;

use rusqlite::types::Value;
use vocara_model::models::audio_fx::TrackFx;
use vocara_model::models::audio_track::{AudioClip, AudioTrack};
use vocara_model::models::fx_bus::FxBus;
use vocara_model::models::song_practice::SongPractice;
use vocara_model::models::technique::Technique;
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::id::new_id;
use vocara_store::repositories::{SongPracticeRepository, TechniqueRepository};
use vocara_store::sync::hlc::Hlc;
use vocara_store::sync::integrity_checker::IntegrityChecker;
use vocara_store::Error;

use super::{arcs, pad_id, take, with_takes, Fixture};

fn checker(f: &Fixture) -> IntegrityChecker {
    IntegrityChecker::new(f.db.clone(), f.writer.clone())
}

/// Seeds a practice with one vocal take (one clip) and returns it.
fn seed(f: &Fixture) -> SongPractice {
    let base = f.create("S");
    let vocal = AudioTrack {
        clips: vec![AudioClip::new(
            new_id(),
            f.file("take.wav", &[1, 2, 3]),
            1000,
        )],
        ..take("Take", Some(&base.versions[0].id))
    };
    f.save(&with_takes(&base, vec![vocal]))
}

fn raw_tombstone(f: &Fixture, table: &str, id: &str) {
    f.raw(
        &format!("UPDATE {table} SET deleted_at = 999 WHERE id = ?"),
        [id],
    );
}

fn first_id(f: &Fixture, table: &str) -> String {
    f.db.query_row(
        &format!("SELECT id FROM {table} WHERE deleted_at IS NULL LIMIT 1"),
        [],
        |r| r.get(0),
    )
    .unwrap()
}

fn invariants(c: &IntegrityChecker) -> Vec<String> {
    c.check()
        .unwrap()
        .into_iter()
        .map(|v| v.invariant)
        .collect()
}

#[test]
fn a_well_formed_practice_has_no_violations() {
    let f = Fixture::new();
    seed(&f);
    assert!(checker(&f).check().unwrap().is_empty());
}

#[test]
fn a_live_clip_under_a_tombstoned_track_is_detected_and_cascade_repaired() {
    let f = Fixture::new();
    seed(&f);
    raw_tombstone(&f, "tracks", &first_id(&f, "tracks"));

    let c = checker(&f);
    assert!(invariants(&c).contains(&"clip-track".to_string()));

    assert!(c.repair().unwrap().is_empty());
    // The orphaned clip is now tombstoned too.
    assert_eq!(f.live_count("clips"), 0);
}

#[test]
fn a_dangling_active_interpretation_id_is_nulled() {
    let f = Fixture::new();
    let pr = seed(&f);
    raw_tombstone(&f, "interpretations", &pr.versions[0].id);

    let c = checker(&f);
    assert!(invariants(&c).contains(&"active-interp".to_string()));

    c.repair().unwrap();
    assert_eq!(
        f.column::<Option<String>>("practices", "active_interpretation_id", &pr.id),
        None
    );
    assert!(c.check().unwrap().is_empty());
}

#[test]
fn a_bus_route_is_nulled_when_its_target_is_tombstoned_or_foreign_and_left_while_absent() {
    let f = Fixture::new();
    let base = seed(&f);
    let a = FxBus::new(new_id(), "A", TrackFx::flat());
    let b = FxBus::new(new_id(), "B", TrackFx::flat());
    f.save(&SongPractice {
        fx_buses: arcs(vec![a.clone(), b.clone()]),
        ..base.clone()
    });
    let route_of_a = || f.column::<Option<String>>("fx_buses", "output_bus_id", &a.id);
    let route_a = |to: &str| {
        f.raw(
            "UPDATE fx_buses SET output_bus_id = ? WHERE id = ?",
            [to, a.id.as_str()],
        )
    };
    let c = checker(&f);

    // Absent: pending.
    let absent = new_id();
    route_a(&absent);
    assert!(c.check().unwrap().is_empty());
    c.repair().unwrap();
    assert_eq!(route_of_a(), Some(absent));

    // Tombstoned: dangling.
    route_a(&b.id);
    raw_tombstone(&f, "fx_buses", &b.id);
    assert!(invariants(&c).contains(&"bus-output".to_string()));
    assert!(c.repair().unwrap().is_empty());
    assert_eq!(route_of_a(), None);

    // Live, but another practice's bus: dangling.
    let other = f.create("Other");
    let foreign = FxBus::new(new_id(), "F", TrackFx::flat());
    f.save(&SongPractice {
        fx_buses: vec![Arc::new(foreign.clone())],
        ..other
    });
    route_a(&foreign.id);
    assert!(invariants(&c).contains(&"bus-output".to_string()));
    assert!(c.repair().unwrap().is_empty());
    assert_eq!(route_of_a(), None);
}

#[test]
fn a_bus_routing_cycle_synthesised_by_a_merge_is_broken_at_its_oldest_edge() {
    // Neither edit is illegal on its own — every device refuses to create a
    // cycle locally — but A→B applied offline on one device and B→A on
    // another merge into a ring. The raw UPDATEs stand in for that merge.
    let f = Fixture::new();
    let base = seed(&f);
    let a = FxBus::new(new_id(), "A", TrackFx::flat());
    let b = FxBus::new(new_id(), "B", TrackFx::flat());
    f.save(&SongPractice {
        fx_buses: arcs(vec![a.clone(), b.clone()]),
        ..base
    });

    // A is the older edit (lower HLC), so it is the one that must lose its
    // route: the newer B→A survives, matching the LWW rule everywhere else.
    let stamp = |wall: i64| Hlc::new(wall, 0, pad_id("PEER")).packed();
    f.raw(
        "UPDATE fx_buses SET output_bus_id = ?, hlc_packed = ? WHERE id = ?",
        [b.id.as_str(), &stamp(1000), a.id.as_str()],
    );
    f.raw(
        "UPDATE fx_buses SET output_bus_id = ?, hlc_packed = ? WHERE id = ?",
        [a.id.as_str(), &stamp(2000), b.id.as_str()],
    );

    let c = checker(&f);
    let found = c.check().unwrap();
    assert!(found.iter().all(|v| v.invariant == "bus-cycle"));
    let mut ids: Vec<String> = found.into_iter().map(|v| v.id).collect();
    ids.sort();
    ids.dedup();
    let mut want = vec![a.id.clone(), b.id.clone()];
    want.sort();
    assert_eq!(ids, want);

    assert!(c.repair().unwrap().is_empty());
    assert_eq!(
        f.column::<Option<String>>("fx_buses", "output_bus_id", &a.id),
        None,
        "the older edge is dropped"
    );
    assert_eq!(
        f.column::<Option<String>>("fx_buses", "output_bus_id", &b.id),
        Some(a.id.clone()),
        "the newer edge survives"
    );
}

/// The live row [id] of [table], but for its [column] and its stamp.
fn the_rest(f: &Fixture, table: &str, column: &str, id: &str) -> Vec<Value> {
    let sql = format!("SELECT * FROM {table} WHERE id = ?");
    let rest = f.db.query_row(&sql, [id], |r| {
        let names = r.as_ref().column_names();
        let kept = |name: &str| name != column && !name.starts_with("hlc_");
        let kept = names.into_iter().filter(|name| kept(name));
        kept.map(|name| r.get(name)).collect()
    });
    rest.unwrap()
}

// The song or the technique could not be opened again.
#[test]
fn only_a_repair_for_the_user_clears_a_setting_that_cant_be_read() {
    for (table, column) in [
        ("practices", "reverb_json"),
        ("tracks", "fx_json"),
        ("tracks", "sends_json"),
        ("fx_buses", "fx_json"),
        ("fx_buses", "sends_json"),
        ("techniques", "aliases_json"),
        ("techniques", "tags_json"),
    ] {
        let f = Fixture::new();
        let song = seed(&f);
        let bus = FxBus::new(new_id(), "Hall", TrackFx::flat());
        let song = f.save(&SongPractice {
            fx_buses: arcs(vec![bus.clone()]),
            ..song
        });
        let now = DateTime::now();
        let technique = Technique::new(new_id(), "Belt", now, now);
        f.techs.save_technique(&technique).unwrap();
        let id = match table {
            "practices" => &song.id,
            "tracks" => &song.vocal_tracks[0].id,
            "fx_buses" => &bus.id,
            _ => &technique.id,
        };
        let c = checker(&f);
        let stored = || f.column::<Option<String>>(table, column, id);
        let store = |json: &str| {
            let sql = format!("UPDATE {table} SET {column} = ? WHERE id = ?");
            f.raw(&sql, [json, id]);
        };
        let opens = || match table {
            "techniques" => f.techs.load_technique(id).map(|_| ()),
            _ => f.songs.load_practice(&song.id).map(|_| ()),
        };
        // What was never set.
        let new = stored();
        let read = match column {
            "reverb_json" | "fx_json" => r#"{"ofANewerVersion":1}"#,
            _ => "[ ]",
        };
        store(read);
        assert!(opens().is_ok(), "{table}.{column}");
        assert!(c.repair_telling().unwrap().done.is_empty());
        assert_eq!(stored().as_deref(), Some(read));

        // One bit off, and JSON that is no such setting.
        for damaged in ["[{\"a\"2}]", "7"] {
            store(damaged);
            assert!(matches!(opens(), Err(Error::Format(_))), "{damaged}");
            let rest = the_rest(&f, table, column, id);
            assert!(c.check().unwrap().is_empty() && c.repair().unwrap().is_empty());
            assert_eq!(stored().as_deref(), Some(damaged));

            let ops = f.ops_for(table, id);
            let done = c.repair_telling().unwrap().done;
            let done: Vec<_> = done.iter().map(|v| (&v.invariant[..], &v.id)).collect();
            assert_eq!(done, [(&format!("unread-{column}")[..], id)]);
            assert_eq!(stored(), new, "{table}.{column}");
            assert_eq!(the_rest(&f, table, column, id), rest);
            assert_eq!(f.ops_for(table, id), ops + 1);
            assert!(opens().is_ok(), "{table}.{column}");
        }
    }
}

// SQLite keeps a 0 and a 1 in a value's kind alone, one bit off from empty
// bytes and an empty text, and neither is read as a number.
#[test]
fn only_a_repair_for_the_user_puts_back_a_number_that_is_none_any_more() {
    for (table, column) in [
        ("practices", "timeline_duration_ms"),
        ("practices", "schema_v"),
        ("interpretations", "order_index"),
        ("tracks", "volume"),
        ("tracks", "pan"),
        ("clips", "start_ms"),
        ("clips", "hlc_ctr"),
        ("assets", "byte_size"),
    ] {
        let f = Fixture::new();
        let song = seed(&f);
        let id = &first_id(&f, table);
        let c = checker(&f);
        let store = |value: &str| {
            let sql = format!("UPDATE {table} SET {column} = {value} WHERE id = ?");
            f.raw(&sql, [id]);
        };
        let opens = || f.songs.load_practice(&song.id).is_ok();
        for (found, was) in [("x''", 0), ("''", 1)] {
            store(found);
            let failed = f.songs.load_practice(&song.id);
            assert!(failed.is_err_and(|e| e.unread()), "{table}.{column}");
            let rest = the_rest(&f, table, column, id);
            assert!(c.check().unwrap().is_empty() && c.repair().unwrap().is_empty());
            assert!(!opens());

            let ops = f.ops_for(table, id);
            let repaired = c.repair_telling().unwrap();
            assert_eq!((repaired.done.len(), repaired.left.len()), (1, 0));
            assert_eq!(repaired.done[0].invariant, format!("misread-{column}"));
            if column != "hlc_ctr" {
                // The stamp has it from the row's own.
                assert_eq!(f.column::<f64>(table, column, id), f64::from(was));
            }
            assert_eq!(the_rest(&f, table, column, id), rest);
            assert_eq!(f.ops_for(table, id), ops + 1);
            assert!(opens(), "{table}.{column}");
        }
        // What nothing tells is left as it is, and said.
        store("'2x'");
        let repaired = c.repair_telling().unwrap();
        assert_eq!((repaired.done.len(), repaired.left.len()), (0, 1));
        assert_eq!(f.column::<String>(table, column, id), "2x");
    }
}
