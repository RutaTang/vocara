//! Settings' "Repair library".

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use vocara_store::db::backup;
use vocara_store::db::disagreement::{describe, describe_apart, Changed};
use vocara_store::db::hold::Mended;
use vocara_store::db::library_check::LibraryCheck;
use vocara_store::db::rows::{AssetRow, ClipRow, PracticeRow, TechniqueMediaRow, TrackRow};
use vocara_store::db::{AssetStore, LooseFiles, PoolCheck};
use vocara_store::sync::integrity_checker::{
    IntegrityChecker, IntegrityViolation, Repaired, MISREAD, UNREAD,
};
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
/// the library lost, and about audio files that nothing uses.
#[derive(Debug, Clone, PartialEq, Default)]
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
    /// How many of those are takes' interpretations: what they are filed
    /// under.
    pub unfiled: usize,
    /// Whether some of this is never done unasked, however little it is: a
    /// take's interpretation, or what the library lost, is cleared, or a clip
    /// goes whose take is there.
    pub ask_anyway: bool,
    /// What some of the rows are that it takes out, or takes the
    /// interpretation of, for the user: those with a name, or of something
    /// with one.
    pub named: Vec<String>,
    /// How many settings it clears that can't be read, whose songs and
    /// techniques don't open. Never unasked.
    pub unread: usize,
    /// What the first few of those are, for the user.
    pub unread_named: Vec<String>,
    /// How many numbers it puts back that damage made something else, whose
    /// songs and techniques don't open either.
    pub put_back: usize,
    /// The rows that damage changed, for it to put back what their indexes
    /// still have. It asks about these alone first.
    pub changed: Vec<Changed>,
    /// The audio files it moves to the trash that no song, take or technique
    /// is known to be done with.
    pub loose: LooseFiles,
    /// Which rows all of this is about: what is agreed to is these, not as
    /// many others.
    pub rows: Vec<String>,
}

impl Repairs {
    /// How many rows a repair takes out unasked, and how many choices it
    /// clears.
    const HANDFUL: usize = 5;

    /// How many rows it names, and how many settings that can't be read.
    const NAMED: usize = 3;

    /// How many rows it takes out.
    pub fn removals(&self) -> usize {
        self.removed.values().sum()
    }

    /// Whether the user is asked first.
    fn to_ask_about(&self) -> bool {
        self.removals() + self.cleared > Self::HANDFUL
            || self.with_audio > 0
            || self.bereft > 0
            || self.unread > 0
            || self.ask_anyway
            || !self.loose.files.is_empty()
    }
}

/// Audio files that something is wrong with, by the takes, backing tracks and
/// technique examples they are of.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FilesOf {
    /// How many files that is.
    pub files: usize,
    /// What each of those is of, by song and technique.
    pub of: Vec<FilesIn>,
    /// Whether one of them is a video.
    pub video: bool,
}

/// What of one song or technique has its audio file among [`FilesOf`], for the
/// user.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FilesIn {
    /// The song, "“Song”", or "the technique “Twang”".
    pub owner: String,
    /// "the take “Take 1”", "2 examples".
    pub named: Vec<String>,
}

/// What one [`Persistence::repair_library`] pass found and did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RepairReport {
    /// What mending the library came to, if it was damaged.
    pub mended: Option<Mended>,
    pub repairs: Repairs,
    /// What it found and could not repair.
    pub unrepaired: usize,
    /// The songs whose lyrics can't be read, for the user, who alone can
    /// replace them.
    pub lyrics_unread: Vec<String>,
    /// How many unused audio files it moved to the trash.
    pub assets_swept: usize,
    /// Whether unused audio files are left that could not be reclaimed.
    pub unreclaimed: bool,
    /// Whether the library is still held (see [`vocara_store::db::hold`]), as
    /// not all of the repair could be done.
    pub still_held: bool,
    /// Pooled files whose bytes no longer hash to the address they are
    /// stored under (see [`AssetStore::verify_pool_integrity`]). Reported,
    /// never touched: the file is still the user's recording.
    pub corrupt_pool_files: usize,
    /// What those are of, as far as they are in use.
    pub corrupt: FilesOf,
    /// The files that aren't there, of what is in use: taken away, or not
    /// here yet. Reported, and nothing is done about them: they can come
    /// back.
    pub missing: FilesOf,
    /// Whether the folder of them all isn't there, though some of what is in
    /// use has its file in it (see [`PoolCheck::folder_missing`]): said for
    /// all of them.
    pub folder_missing: bool,
    /// The files, of what is in use, that can't be read, so nobody knows
    /// whether they are damaged, or there at all.
    pub unreadable: FilesOf,
    /// Whether some other file could not be read to tell, or all of this
    /// could not be looked at.
    pub unverified: bool,
    /// The copy of the library from before the pass changed it, if it did.
    pub backup: Option<PathBuf>,
}

/// How a [`Persistence::repair_library`] pass ended.
// Large either way, and there is one per repair.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum RepairOutcome {
    /// It is done.
    Finished(RepairReport),
    /// It would do this, and does nothing until it is run again with leave
    /// to.
    Asks {
        repairs: Repairs,
        /// What mending the library came to before it asked, if it was
        /// damaged.
        mended: Option<Mended>,
    },
}

/// [repairs] for the log, in numbers.
fn in_short(repairs: &Repairs) -> String {
    format!(
        "{:?} (with audio: {}, bereft: {}), cleared: {} (unfiled: {}), unread: {}, \
         put back: {}, loose files: {}, changed: {}",
        repairs.removed,
        repairs.with_audio,
        repairs.bereft,
        repairs.cleared,
        repairs.unfiled,
        repairs.unread,
        repairs.put_back,
        repairs.loose.files.len(),
        repairs.changed.len()
    )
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
    /// rows, any that still has its audio, or any whose parent is lost, before
    /// it clears a setting that can't be read, and before it reclaims an audio
    /// file that the library can't tell to be of no use, unless [agreed] is
    /// what it would do: what is wrong may be the
    /// library, not the rows. Once it is done, with whatever it had to ask
    /// about agreed to, it ends the hold on a library that was damaged (see
    /// [`vocara_store::db::hold`]).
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
    /// The check of the pool's files ([`AssetStore::verify_pool_integrity`])
    /// runs after both, outside them: it only reads, and inside the gate a
    /// re-hash of the whole pool held every save — the one that arms REC
    /// included — for as long as it took, minutes for a large library.
    pub fn repair_library(&self, agreed: Option<&Repairs>) -> Result<RepairOutcome, Error> {
        let outcome = self.repair_and_verify(agreed);
        match &outcome {
            Ok(RepairOutcome::Finished(r)) => log(&format!(
                "repairLibrary: mended: {}, {}, unrepaired: {}, lyrics unread: {}, \
                 assetsSwept: {}, corruptPoolFiles: {}, missingFiles: {}, \
                 folderMissing: {}, unreadableFiles: {}",
                r.mended.is_some(),
                in_short(&r.repairs),
                r.unrepaired,
                r.lyrics_unread.len(),
                r.assets_swept,
                r.corrupt_pool_files,
                r.missing.files,
                r.folder_missing,
                r.unreadable.files
            )),
            Ok(RepairOutcome::Asks { repairs, .. }) => {
                log(&format!("repairLibrary: asks first, {}", in_short(repairs)))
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
        // a later sweep takes mid-pass reads as gone, not corrupt.
        // Reports only — see AssetStore::verify_pool_integrity for why
        // nothing is touched.
        if let Err(e) = self.verify(&mut report) {
            // The repair is done all the same.
            log(&format!("the audio files could not be checked ({e})"));
            report.unverified = true;
        }
        Ok(RepairOutcome::Finished(report))
    }

    /// Has the report say what is wrong with the audio files.
    fn verify(&self, report: &mut RepairReport) -> Result<(), Error> {
        let PoolCheck {
            corrupt,
            damaged,
            missing,
            folder_missing,
            unreadable,
            unread,
            unnamed,
        } = self.assets.verify_pool_integrity()?;
        for path in &corrupt {
            log(&format!(
                "pooled file does not match its content address: {path}"
            ));
        }
        if let Some(why) = &unread {
            log(&format!("the pool could not all be read ({why})"));
        }
        report.corrupt_pool_files = corrupt.len();
        report.corrupt = self.files_of(&damaged)?;
        report.missing = self.files_of(&missing)?;
        report.folder_missing = folder_missing;
        report.unreadable = self.files_of(&unreadable)?;
        // Said of what is not named.
        report.unverified = unnamed || (unread.is_some() && report.unreadable.files == 0);
        Ok(())
    }

    /// What the files of [assets] are of: the takes and backing tracks of the
    /// songs there are, the last changed first, then the originals that a
    /// backing was extracted from and the techniques' examples. An original
    /// has a track of its own as long as the song offers it, and is told as
    /// that, not twice.
    fn files_of(&self, assets: &HashSet<String>) -> Result<FilesOf, Error> {
        /// A take or a backing track, the song whose backing was extracted, or
        /// `n` examples of one technique.
        struct Of {
            table: &'static str,
            /// The song or the technique.
            page: String,
            owner: String,
            row: String,
            n: usize,
        }
        let mut of = FilesOf::default();
        if assets.is_empty() {
            return Ok(of);
        }
        let tracks = "SELECT t.practice_id AS page, t.id AS owner, t.id AS id, a.id AS asset, a.content_hash AS hash, \
                      0 AS video FROM clips c \
                      JOIN tracks t ON t.id = c.track_id AND t.deleted_at IS NULL \
                      JOIN practices p ON p.id = t.practice_id AND p.deleted_at IS NULL \
                      JOIN assets a ON a.id = c.asset_id WHERE c.deleted_at IS NULL \
                      ORDER BY p.updated_at DESC, p.id, t.kind = 'vocal', t.order_index, t.id";
        let examples = "SELECT t.id AS page, t.id AS owner, m.id AS id, a.id AS asset, a.content_hash AS hash, \
                        m.kind = 'video' AS video FROM technique_media m \
                        JOIN techniques t ON t.id = m.technique_id AND t.deleted_at IS NULL \
                        JOIN assets a ON a.id = m.asset_id WHERE m.deleted_at IS NULL \
                        ORDER BY t.name, t.id, m.order_index, m.id";
        let extracted = "SELECT p.id AS page, p.id AS owner, p.id AS id, a.id AS asset, a.content_hash AS hash, \
                         0 AS video FROM practices p \
                         JOIN assets a ON a.id = p.separation_asset_id \
                         WHERE p.deleted_at IS NULL AND NOT EXISTS (SELECT 1 FROM clips c \
                         JOIN tracks t ON t.id = c.track_id AND t.deleted_at IS NULL \
                         JOIN assets o ON o.id = c.asset_id WHERE c.deleted_at IS NULL \
                         AND t.practice_id = p.id AND o.content_hash = a.content_hash) \
                         ORDER BY p.updated_at DESC, p.id";
        let (mut files, mut all) = (HashSet::new(), Vec::<Of>::new());
        for (table, sql) in [
            ("tracks", tracks),
            ("practices", extracted),
            ("technique_media", examples),
        ] {
            let rows = self.db.query(sql, [], |r| {
                Ok((
                    r.get::<_, String>("page")?,
                    r.get::<_, String>("owner")?,
                    r.get::<_, String>("id")?,
                    r.get::<_, String>("asset")?,
                    r.get::<_, String>("hash")?,
                    r.get::<_, bool>("video")?,
                ))
            })?;
            for (page, owner, row, asset, hash, video) in rows {
                if !assets.contains(&asset) {
                    continue;
                }
                files.insert(hash);
                of.video |= video;
                match all.last_mut() {
                    // Another clip of the take, or example of the technique.
                    Some(last) if last.table == table && last.owner == owner => {
                        last.n += usize::from(last.row != row);
                    }
                    _ => all.push(Of {
                        table,
                        page,
                        owner,
                        row,
                        n: 1,
                    }),
                }
            }
        }
        of.files = files.len();
        let mut pages: Vec<&str> = Vec::new();
        for one in &all {
            let (what, owner) = self
                .db
                .with_conn(|c| describe_apart(c, one.table, &one.row))?;
            let owner = owner.unwrap_or_default();
            let (what, owner) = match one.table {
                "practices" => {
                    let song = what.strip_prefix("the song ").unwrap_or(&what);
                    let original = "the original of the backing track";
                    (original.to_string(), song.to_string())
                }
                "technique_media" => {
                    let what = match one.n {
                        1 => what,
                        n => format!("{n} examples"),
                    };
                    (what, format!("the technique {owner}"))
                }
                _ => (what, owner),
            };
            match pages.iter().rposition(|page| *page == one.page) {
                Some(at) => of.of[at].named.push(what),
                None => {
                    pages.push(&one.page);
                    let named = vec![what];
                    of.of.push(FilesIn { owner, named });
                }
            }
        }
        Ok(of)
    }

    fn repair_pass(&self, agreed: Option<&Repairs>) -> Result<RepairOutcome, Error> {
        self.write_gate().exclusive(|| {
            // Reclaiming needs the library to this process alone, asked NOW,
            // not at boot: another instance's in-flight import is an
            // unreferenced asset, a pool file with no row or a `.part` in the
            // pool's staging until its save commits. Without exclusive,
            // reclaim nothing.
            let alone = self.guard.try_exclusive();
            let repaired = self.repair_alone(agreed, alone);
            if alone {
                self.guard.release_exclusive();
            }
            repaired
        })
    }

    /// [`Persistence::repair_pass`] in a library that this process has to
    /// itself, if [alone].
    fn repair_alone(
        &self,
        agreed: Option<&Repairs>,
        mut alone: bool,
    ) -> Result<RepairOutcome, Error> {
        let folder = self.assets.root();
        // The rows a damaged library has lost, or can't find, would make
        // violations of those that name them, and leftovers of their files.
        // Rows that name one that is gone are here to be repaired, and what
        // is unused is told only after that.
        let mut check = LibraryCheck::for_a_repair(&self.db, folder);
        if let Err(Error::Disagrees(changed)) = check.undamaged() {
            let repairs = Repairs {
                changed,
                ..Repairs::default()
            };
            if agreed != Some(&repairs) {
                let mended = None;
                return Ok(RepairOutcome::Asks { repairs, mended });
            }
            check.mend_as_agreed()?;
        }
        check.hold_if_bereft()?;
        let held = check.held();
        // Counted before a row is removed, whose audio is asked about with it.
        let min_age = AssetStore::DEFAULT_SWEEP_MIN_AGE;
        let loose = match alone {
            true => match self.assets.loose_files(&check, min_age) {
                // The rows can be repaired all the same, but nothing goes that
                // the user could not be asked about.
                Err(Error::Io(e)) => {
                    log(&format!(
                        "no audio is reclaimed: the pool can't be read ({e})"
                    ));
                    alone = false;
                    LooseFiles::default()
                }
                loose => loose?,
            },
            false => LooseFiles::default(),
        };
        let checker = IntegrityChecker::new(self.db.clone(), self.writer.clone());
        // Done and undone, to know all that it does: a repair makes
        // violations of its own, as a take removed leaves its clips.
        let tried = self
            .db
            .transaction(|| Err::<(), _>(Undone::Tried(checker.repair_telling()?)));
        let would = match tried {
            Err(Undone::Tried(would)) => would,
            Err(Undone::Failed(e)) => return Err(e),
            Ok(()) => Repaired::default(),
        };
        let (would, mut unrepaired) = (would.done, would.left);
        let repairs = Repairs {
            loose,
            ..self.repairs(&would)?
        };
        if repairs.to_ask_about() && agreed != Some(&repairs) {
            let mended = check.mended();
            if mended.is_some() {
                self.show_again()?;
            }
            if mended.is_some() || repairs.bereft > 0 {
                // By what it asks.
                self.trouble_told();
            }
            return Ok(RepairOutcome::Asks { repairs, mended });
        }
        let lyrics_unread = checker.unread_lyrics()?;
        let lyrics_unread = lyrics_unread.iter().map(|id| self.said("practices", id));
        let lyrics_unread = lyrics_unread.collect::<Result<_, _>>()?;
        if !would.is_empty() {
            check.before_a_change()?;
            // One transaction around the whole repair fixpoint, exactly like
            // the sync engine's end-of-pull repair: each individual repair is
            // a row UPDATE plus its oplog entry, and the invariant "a row
            // mutation and its journal entry commit in the SAME transaction"
            // must hold here too — two autocommit statements would let a
            // crash between them tombstone/heal a synced row with no journal
            // entry, so the change would never propagate.
            unrepaired = self.db.transaction(|| checker.repair_telling())?.left;
        }
        // The rows are repaired: what fails from here on is said, and is no
        // failure of the repair.
        if check.mended().is_some() || !would.is_empty() {
            if let Err(e) = self.show_again() {
                log(&format!("the pages show the library as it was ({e})"));
            }
        }
        let (mut assets_swept, mut unreclaimed, mut still_held) = (0, false, held);
        if alone {
            match self.reclaim(&check) {
                Ok(reclaimed) => {
                    (assets_swept, unreclaimed) = reclaimed;
                    let ended = if held { self.end_hold(&check) } else { Ok(()) };
                    still_held = ended.is_err();
                    if let Err(e) = ended {
                        log(&format!("the library is still held ({e})"));
                    }
                }
                Err(e) => {
                    log(&format!("the unused audio was not all reclaimed ({e})"));
                    unreclaimed = true;
                }
            }
        }
        Ok(RepairOutcome::Finished(RepairReport {
            mended: check.mended(),
            repairs,
            unrepaired: unrepaired.len(),
            lyrics_unread,
            assets_swept,
            unreclaimed,
            still_held,
            corrupt_pool_files: 0,
            corrupt: FilesOf::default(),
            missing: FilesOf::default(),
            folder_missing: false,
            unreadable: FilesOf::default(),
            unverified: false,
            backup: check.backup().or_else(|| {
                let copy = check.mended()?.copy?;
                Some(folder.join(backup::DIR_NAME).join(copy))
            }),
        }))
    }

    /// Reclaims what the user agreed to, and what is known to be of no use.
    /// How many files that was, and whether some are left.
    fn reclaim(&self, check: &LibraryCheck<'_>) -> Result<(usize, bool), Error> {
        let min_age = AssetStore::DEFAULT_SWEEP_MIN_AGE;
        let (before, _) = self.assets.count_files()?;
        self.assets.sweep_unreferenced_in(check, min_age, None)?;
        self.assets.sweep_orphan_pool_files_in(check)?;
        let (after, unused) = self.assets.count_files()?;
        Ok((before.saturating_sub(after), unused > 0))
    }

    /// Ends the hold on the library, whose user has answered this repair.
    fn end_hold(&self, check: &LibraryCheck<'_>) -> Result<(), Error> {
        check.passed()?;
        self.assets.keep_trash_longer()?;
        check.lift()
    }

    /// What repairing [violations] does.
    fn repairs(&self, violations: &[IntegrityViolation]) -> Result<Repairs, Error> {
        let mut repairs = Repairs::default();
        for v in violations {
            repairs.rows.push(format!("{} {}", v.invariant, v.id));
            if let Some(column) = v.invariant.strip_prefix(UNREAD) {
                repairs.unread += 1;
                if repairs.unread_named.len() < Repairs::NAMED {
                    let setting = match column {
                        "reverb_json" => "reverb",
                        "fx_json" => "effects",
                        "sends_json" => "sends",
                        "aliases_json" => "aliases",
                        _ => "tags",
                    };
                    let of = self.said(&v.table, &v.id)?;
                    repairs.unread_named.push(format!("the {setting} of {of}"));
                }
                continue;
            }
            if v.invariant.starts_with(MISREAD) {
                repairs.put_back += 1;
                continue;
            }
            if !v.deletes {
                let unfiled = v.invariant == "vocal-interp";
                repairs.cleared += 1;
                repairs.unfiled += usize::from(unfiled);
                repairs.ask_anyway |= v.bereft || unfiled || v.invariant == "active-interp";
                if v.invariant == "separation-asset" {
                    let song = self.db.find::<PracticeRow>(&v.id)?;
                    let mix = song.and_then(|song| song.separation_asset_id);
                    repairs.ask_anyway |= self.has_audio(mix)?;
                }
                if unfiled {
                    self.name(v, &mut repairs)?;
                }
                continue;
            }
            self.name(v, &mut repairs)?;
            // Whatever its asset says of itself, the clip is in use.
            repairs.ask_anyway |= matches!(&v.invariant[..], "clip-asset" | "media-asset");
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
            repairs.with_audio += usize::from(self.has_audio(asset)?);
        }
        Ok(repairs)
    }

    /// Has [repairs] name the row that [v] is about, among the first few.
    fn name(&self, v: &IntegrityViolation, repairs: &mut Repairs) -> Result<(), Error> {
        // Many clips of one take are named alike, and each is looked for.
        const LOOKED_AT: usize = 20;
        if repairs.named.len() < Repairs::NAMED && repairs.rows.len() <= LOOKED_AT {
            let named = self.said(&v.table, &v.id)?;
            // "A clip" alone says no more than how many of each there are.
            let tells = named.contains('\u{201c}');
            if tells && !repairs.named.contains(&named) {
                repairs.named.push(named);
            }
        }
        Ok(())
    }

    /// What the row [id] of [table] is, for the user.
    fn said(&self, table: &str, id: &str) -> Result<String, Error> {
        self.db.with_conn(|c| describe(c, table, id))
    }

    /// Whether there is an audio file for [asset].
    fn has_audio(&self, asset: Option<String>) -> Result<bool, Error> {
        let row = match asset {
            Some(id) => self.db.find::<AssetRow>(&id)?,
            None => None,
        };
        Ok(row.is_some_and(|row| self.assets.resolve_row(&row).is_some()))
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
