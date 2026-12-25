//! Settings' "Repair library".

use std::collections::BTreeMap;
use std::path::PathBuf;

use vocara_store::db::library_check::LibraryCheck;
use vocara_store::db::rows::{AssetRow, ClipRow, TechniqueMediaRow, TrackRow};
use vocara_store::db::AssetStore;
use vocara_store::sync::integrity_checker::{IntegrityChecker, IntegrityViolation, Repaired};
use vocara_store::sync::sync_engine::RemoteApplied;
use vocara_store::Error;

use super::{log, store_error_kind, Persistence};

/// What a repair takes out of the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Removed {
    Take,
    BackingTrack,
    Reference,
    Clip,
    Note,
    Marker,
    Interpretation,
    Bus,
    Example,
}

/// What a repair does about rows that belong to one that was deleted, or that
/// the library lost.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Repairs {
    /// How many of each it takes out.
    pub removed: BTreeMap<Removed, usize>,
    /// How many of those clips and examples still have their audio.
    pub with_audio: usize,
    /// How many of those belong to something the library lost, not to
    /// something deleted.
    pub bereft: usize,
    /// How many choices of something gone (a take's bus, say) it clears.
    pub cleared: usize,
}

impl Repairs {
    /// How many rows a repair takes out unasked.
    const HANDFUL: usize = 5;

    /// How many rows it takes out.
    pub fn removals(&self) -> usize {
        self.removed.values().sum()
    }

    /// Whether the user is asked first.
    fn to_ask_about(&self) -> bool {
        self.removals() > Self::HANDFUL || self.with_audio > 0 || self.bereft > 0
    }
}

/// What one [`Persistence::repair_library`] pass found and did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RepairReport {
    /// Whether the library's indexes were damaged, and made again from its
    /// tables, which hold everything the user made.
    pub indexes_mended: bool,
    pub repairs: Repairs,
    /// What it found and could not repair.
    pub unrepaired: usize,
    /// Unreferenced assets tombstoned plus orphaned pool files reclaimed.
    pub assets_swept: usize,
    /// Pooled files whose bytes no longer hash to the address they are
    /// stored under (see [`AssetStore::verify_pool_integrity`]). Reported,
    /// never touched: the file is still the user's recording.
    pub corrupt_pool_files: usize,
    /// The copy of the library from before the pass changed it, if it did.
    pub backup: Option<PathBuf>,
}

/// How a [`Persistence::repair_library`] pass ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairOutcome {
    /// It is done.
    Finished(RepairReport),
    /// It would do this, and does nothing until it is run again with leave
    /// to.
    Asks {
        repairs: Repairs,
        /// Whether the library's indexes were made again before it asked.
        indexes_mended: bool,
    },
}

/// Ends the transaction a repair is tried in, undoing it.
enum Undone {
    Tried(Repaired),
    Failed(Error),
}

impl From<Error> for Undone {
    fn from(e: Error) -> Self {
        Undone::Failed(e)
    }
}

impl Persistence {
    /// One user-invoked "repair library" pass: mends the library's indexes
    /// when those are damaged, runs the cross-row integrity repair to a
    /// fixpoint, then reclaims unreferenced assets and orphaned pool files.
    /// Repairs journal through the normal write chokepoint like any edit.
    /// Safe on a live store because the whole pass holds the write gate
    /// exclusively: an in-flight save (import committed, clip/media rows not
    /// yet) finishes first, and no new save starts mid-pass — so the GC can
    /// never tombstone an asset a save just imported, or trash its in-flight
    /// pool file. Meant for a diagnostics/settings action, never the boot path
    /// (boot has its own gated sweeps in [`Persistence::open`]).
    ///
    /// It changes nothing in a library with a damaged table, or before there
    /// is a copy of it. And it asks before it removes more than a handful of
    /// rows, any that still has its audio, or any whose parent is lost, unless
    /// [agreed] is what it would do: what is wrong may be the library, not the
    /// rows.
    ///
    /// With sync attached, the pass also runs in the engine's serial
    /// section: between two pages of a pull run the store can hold a
    /// half-delivered aggregate (a live child whose parent's revive is on the
    /// next page), and a repair judged against it would journal derived
    /// intent that reaches every device. That section is taken FIRST and the
    /// gate inside it: held the other way round, the gate's exclusive side
    /// stayed held for as long as the pull run took to finish, and every
    /// save, import and take stalled behind it. Neither order deadlocks —
    /// the engine never takes the write gate, and nothing holding the gate
    /// waits on a pump.
    ///
    /// The pool's content check ([`AssetStore::verify_pool_integrity`]) runs
    /// after both, outside them: it only reads, and inside the gate a
    /// re-hash of the whole pool held every save — the one that arms REC
    /// included — for as long as it took, minutes for a large library.
    pub fn repair_library(&self, agreed: Option<&Repairs>) -> Result<RepairOutcome, Error> {
        let outcome = self.repair_and_verify(agreed);
        match &outcome {
            Ok(RepairOutcome::Finished(r)) => log(&format!(
                "repairLibrary: indexes mended: {}, {:?}, unrepaired: {}, assetsSwept: {}, \
                 corruptPoolFiles: {}",
                r.indexes_mended, r.repairs, r.unrepaired, r.assets_swept, r.corrupt_pool_files
            )),
            Ok(RepairOutcome::Asks { repairs, .. }) => {
                log(&format!("repairLibrary: asks first, {repairs:?}"))
            }
            Err(e) => log(&format!(
                "repairLibrary failed ({}): {e}",
                store_error_kind(e)
            )),
        }
        outcome
    }

    fn repair_and_verify(&self, agreed: Option<&Repairs>) -> Result<RepairOutcome, Error> {
        let repaired = match self.sync() {
            None => self.repair_pass(agreed)?,
            Some(sync) => sync.run_exclusive(|| self.repair_pass(agreed))?,
        };
        let RepairOutcome::Finished(mut report) = repaired else {
            return Ok(repaired);
        };
        // After the sweeps, so files on their way out are not re-hashed; one
        // a later sweep takes mid-pass reads as unreadable, not corrupt.
        // Reports only — see AssetStore::verify_pool_integrity for why
        // nothing is touched.
        let corrupt = self.assets.verify_pool_integrity()?;
        for path in &corrupt {
            log(&format!(
                "pooled file does not match its content address: {path}"
            ));
        }
        report.corrupt_pool_files = corrupt.len();
        Ok(RepairOutcome::Finished(report))
    }

    fn repair_pass(&self, agreed: Option<&Repairs>) -> Result<RepairOutcome, Error> {
        self.write_gate().exclusive(|| {
            // The rows a damaged library has lost, or can't find, would make
            // violations of those that name them, and leftovers of their
            // files. Rows that name one that is gone are here to be repaired,
            // and what is unused is told only after that.
            let check = LibraryCheck::with_a_copy_in(&self.db, self.assets.root());
            check.undamaged()?;
            let checker = IntegrityChecker::new(self.db.clone(), self.writer.clone());
            // Done and undone, to know all that it does: a repair makes
            // violations of its own, as a take removed leaves its clips.
            let tried = self
                .db
                .transaction(|| Err::<(), _>(Undone::Tried(checker.repair_telling()?)));
            let would = match tried {
                Err(Undone::Tried(would)) => would.done,
                Err(Undone::Failed(e)) => return Err(e),
                Ok(()) => Vec::new(),
            };
            let repairs = self.repairs(&would)?;
            if repairs.to_ask_about() && agreed != Some(&repairs) {
                if check.mended() {
                    self.show_again()?;
                }
                return Ok(RepairOutcome::Asks {
                    repairs,
                    indexes_mended: check.mended(),
                });
            }
            let mut unrepaired = Vec::new();
            if !would.is_empty() {
                check.before_a_change()?;
                // One transaction around the whole repair fixpoint, exactly
                // like the sync engine's end-of-pull repair: each individual
                // repair is a row UPDATE plus its oplog entry, and the
                // invariant "a row mutation and its journal entry commit in
                // the SAME transaction" must hold here too — two autocommit
                // statements would let a crash between them tombstone/heal a
                // synced row with no journal entry, so the change would never
                // propagate.
                unrepaired = self.db.transaction(|| checker.repair())?;
            }
            if check.mended() || !would.is_empty() {
                self.show_again()?;
            }
            // Reclaiming needs the library to this process alone, asked NOW,
            // not at boot: another instance's in-flight import is an
            // unreferenced asset, a pool file with no row or a `.part` in the
            // pool's staging until its save commits. Without exclusive,
            // reclaim nothing.
            let reclaim = self.guard.try_exclusive();
            let swept = if reclaim {
                let swept = self
                    .assets
                    .sweep_unreferenced_in(&check, AssetStore::DEFAULT_SWEEP_MIN_AGE, None)
                    .and_then(|tombstoned| {
                        Ok(tombstoned + self.assets.sweep_orphan_pool_files_in(&check)?)
                    });
                self.guard.release_exclusive();
                swept?
            } else {
                0
            };
            Ok(RepairOutcome::Finished(RepairReport {
                indexes_mended: check.mended(),
                repairs,
                unrepaired: unrepaired.len(),
                assets_swept: swept,
                corrupt_pool_files: 0,
                backup: check.backup(),
            }))
        })
    }

    /// What repairing [violations] does.
    fn repairs(&self, violations: &[IntegrityViolation]) -> Result<Repairs, Error> {
        let mut repairs = Repairs::default();
        for v in violations {
            if !v.deletes {
                repairs.cleared += 1;
                continue;
            }
            let mut asset = None;
            let what = match v.table.as_str() {
                "tracks" => match self.db.find::<TrackRow>(&v.id)?.map(|t| t.kind).as_deref() {
                    Some("accompaniment") => Removed::BackingTrack,
                    Some("reference") => Removed::Reference,
                    _ => Removed::Take,
                },
                "clips" => {
                    asset = self.db.find::<ClipRow>(&v.id)?.map(|c| c.asset_id);
                    Removed::Clip
                }
                "technique_media" => {
                    asset = self
                        .db
                        .find::<TechniqueMediaRow>(&v.id)?
                        .map(|m| m.asset_id);
                    Removed::Example
                }
                "practice_notes" => Removed::Note,
                "technique_markers" => Removed::Marker,
                "interpretations" => Removed::Interpretation,
                _ => Removed::Bus,
            };
            *repairs.removed.entry(what).or_default() += 1;
            repairs.bereft += usize::from(v.bereft);
            let asset = match asset {
                Some(id) => self.db.find::<AssetRow>(&id)?,
                None => None,
            };
            let audio = asset.and_then(|a| self.assets.resolve_row(&a));
            repairs.with_audio += usize::from(audio.is_some());
        }
        Ok(repairs)
    }

    /// Has the pages read their lists again: what they show was read before
    /// the repair.
    fn show_again(&self) -> Result<(), Error> {
        let ids = |table| {
            let sql = format!("SELECT id FROM {table} WHERE deleted_at IS NULL");
            self.db.query(&sql, [], |r| r.get::<_, String>(0))
        };
        let (practices, techniques) = (ids("practices")?, ids("techniques")?);
        self.remote_applied.add(&RemoteApplied {
            rows: Vec::new(),
            practice_ids: practices.into_iter().collect(),
            technique_ids: techniques.into_iter().collect(),
        });
        Ok(())
    }
}
