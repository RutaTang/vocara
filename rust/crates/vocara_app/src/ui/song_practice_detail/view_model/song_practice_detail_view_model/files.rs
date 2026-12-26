//! The audio files of the open song, looked at again: one put in another's
//! place, one gone and one put back, with nobody to say so.
//!
//! What the page shows of a file was read as the song opened: whether it is
//! there (a clip without its file holds the asset's reference for a path),
//! its waveform, its analyses. A file replaced, moved away or put back while
//! the song stayed open changed none of it until the song was opened again.
//!
//! Nothing watches the files. They are looked at (their lengths and times,
//! off the UI thread) when something may have happened to them, or when it is
//! about to matter: as the window gets its focus back, a page on top of this
//! one is left, playback or a take starts, where an analysis found its file
//! changed under it, and as a take is shown whose file couldn't be read. Such
//! a file is read again with each look: that it can be shows in neither its
//! length nor its time.
//!
//! The store keeps a waveform by what was imported, for every song that has
//! the same audio and for Home: that of a file with something else in it is
//! drawn on this page ([`Core::drawn`]) and never kept, or it stood there
//! still once the right file was back. So such a file is told as the song is
//! opened, by its length and time, and measured again.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use vocara_model::models::audio_track::{AudioClip, AudioTrack};
use vocara_model::models::song_practice::SongPractice;
use vocara_services::waveform_service::{WaveformResult, DEFAULT_TARGET_BUCKETS};
use vocara_store::db::AssetStore;

use super::super::analysis_cache::{file_at, FileStamp, STILL_WRITTEN};
use super::jobs::{self, Output};
use super::persist::{Pending, ReloadThen, ResyncThen};
use super::{take_in_flight, Core, Effect, JobKind, SongPracticeDetailViewModel};

/// What is known of the song's files, by path.
#[derive(Default)]
pub(in super::super) struct SongFiles {
    /// Each as it was last there; `None` for one that never was.
    seen: HashMap<String, FileStamp>,
    /// Those the last look found gone, while the song still names them.
    gone: HashSet<String>,
    /// Those that are gone, and that reading the song again made nothing
    /// else of: not read again for.
    given_up: HashSet<String>,
    /// A look is on its way.
    looking: bool,
    /// Another look is due: one was asked for during the last, or that one
    /// found a change while the song could not take it in.
    due: bool,
    /// The waveforms of the files that changed, until the song can take them
    /// in.
    waveforms: HashMap<String, WaveformResult>,
}

impl SongFiles {
    /// Whether there is no file at a clip's `path`: the store had none to
    /// name, or it is gone since.
    pub(super) fn is_missing(&self, path: &str) -> bool {
        AssetStore::asset_id_of(path).is_some() || self.gone.contains(path)
    }

    /// Has the files looked at again once the song is at rest.
    pub(super) fn look_again(&mut self) {
        self.due = true;
    }

    /// Those `gone` are not read for again until they were back.
    pub(super) fn give_up(&mut self, gone: Vec<String>) {
        self.given_up.extend(gone);
    }
}

/// What a look found: each file by its path, those first looked at that may
/// hold something else than was imported or are gone already, those that
/// couldn't be analyzed as they couldn't be read and can be now, and whether
/// one that was missing is back.
pub(super) struct FilesLook {
    files: Vec<(String, FileStamp)>,
    perhaps_altered: Vec<String>,
    readable: Vec<String>,
    back: bool,
}

/// The waveform of a file, made to be drawn.
pub(super) struct FileWaveform {
    pub path: String,
    /// The file as the look found it that has it measured.
    pub file: FileStamp,
    /// `None` if it can't be read, or turned out to hold what was imported.
    pub waveform: Option<WaveformResult>,
    /// Whether it was written to by the time it was measured, which is then
    /// of a part of it, or of two.
    pub written_to: bool,
}

/// A file's waveform, and whether the file holds what was imported.
pub(super) struct Measured {
    pub waveform: WaveformResult,
    pub own: bool,
}

/// The paths `p`'s clips play, each once.
fn paths_of(p: &SongPractice) -> BTreeSet<&str> {
    let backings = p.accompaniment.iter().chain(p.reference.iter());
    let tracks = backings.chain(p.vocal_tracks.iter());
    tracks
        .flat_map(|t| t.clips.iter().map(|c| c.audio_file_path.as_str()))
        .filter(|path| !path.is_empty())
        .collect()
}

/// `w`'s peaks as a clip `clip_ms` long draws them, across its length: a file
/// put in a longer one's place ends early in it, and of a longer one its
/// start shows. The clip keeps its length, which the other devices share:
/// they play the file that belongs there.
fn peaks_over(w: &WaveformResult, clip_ms: i64) -> Vec<f64> {
    let (had, wants) = (w.duration_ms, clip_ms);
    // Older clips were measured on the waveform's 10 ms grid.
    if had <= 0 || wants <= 0 || (had - wants).abs() <= 20 || w.peaks.is_empty() {
        return w.peaks.clone();
    }
    let per_ms = w.peaks.len() as f64 / had as f64;
    let step = wants as f64 / DEFAULT_TARGET_BUCKETS as f64 * per_ms;
    (0..DEFAULT_TARGET_BUCKETS)
        .map(|i| {
            let from = (i as f64 * step) as usize;
            let until = ((((i + 1) as f64) * step).ceil() as usize).min(w.peaks.len());
            let under = w.peaks.get(from..until).unwrap_or_default();
            under.iter().copied().fold(0.0, f64::max)
        })
        .collect()
}

/// `p` with the waveforms `peaks_of` its clips where it gives any; `None` if
/// that changes nothing.
fn with_waveforms(
    p: &SongPractice,
    peaks_of: impl Fn(&AudioClip) -> Option<Vec<f64>>,
) -> Option<SongPractice> {
    let mut changed = false;
    let mut draw = |t: &Arc<AudioTrack>| {
        let mut clips = Vec::new();
        for (i, c) in t.clips.iter().enumerate() {
            let Some(peaks) = peaks_of(c).filter(|peaks| *peaks != c.waveform_peaks) else {
                continue;
            };
            if clips.is_empty() {
                clips.clone_from(&t.clips);
            }
            clips[i].waveform_peaks = peaks;
        }
        if clips.is_empty() {
            return Arc::clone(t);
        }
        changed = true;
        Arc::new(AudioTrack {
            clips,
            ..(**t).clone()
        })
    };
    let next = SongPractice {
        accompaniment: p.accompaniment.as_ref().map(&mut draw),
        reference: p.reference.as_ref().map(&mut draw),
        vocal_tracks: p.vocal_tracks.iter().map(&mut draw).collect(),
        ..p.clone()
    };
    changed.then_some(next)
}

impl Core {
    /// `p`, as the store has it, with the waveforms of the files that hold
    /// something else than was imported ([`Core::drawn`]).
    pub(super) fn as_drawn(&self, p: SongPractice) -> SongPractice {
        let drawn = with_waveforms(&p, |c| {
            let of = self.drawn.get(&c.audio_file_path)?;
            Some(peaks_over(of, c.duration_ms))
        });
        drawn.unwrap_or(p)
    }

    /// `p` without them, as a save sends it, which keeps no waveform for a
    /// clip that has none; `None` if it has none of them.
    pub(super) fn without_drawn(&self, p: &SongPractice) -> Option<SongPractice> {
        with_waveforms(p, |c| {
            let drawn = self.drawn.contains_key(&c.audio_file_path);
            drawn.then(Vec::new)
        })
    }
}

impl SongPracticeDetailViewModel {
    /// Whether `clip`'s audio file is missing, as far as is known: its lane
    /// says so on it.
    pub fn is_missing(&self, clip: &AudioClip) -> bool {
        self.files.is_missing(&clip.audio_file_path)
    }

    /// Looks at the song's audio files again: what is shown is to be of the
    /// files that are there. To be called when they may have changed (see the
    /// module docs); one look runs at a time.
    #[must_use]
    pub fn look_at_files(&mut self) -> Vec<Effect> {
        self.look();
        self.finish()
    }

    pub(super) fn look(&mut self) {
        let Some(p) = self.c.practice.as_deref().filter(|_| !self.c.disposed) else {
            return;
        };
        if self.files.looking {
            self.files.due = true;
            return;
        }
        self.files.looking = true;
        self.files.due = false;
        let mut files = Vec::new();
        let mut new = Vec::new();
        let mut missing = Vec::new();
        for path in paths_of(p) {
            match AssetStore::asset_id_of(path) {
                Some(id) => missing.push(id.to_string()),
                None => {
                    files.push(path.to_string());
                    if !self.files.seen.contains_key(path) {
                        new.push(path.to_string());
                    }
                }
            }
        }
        let repo = Arc::clone(&self.c.repository);
        let readable_again = self.analysis.readable_again();
        self.c.job(JobKind::Files, Pending::Files, move || {
            let files = files.into_iter().map(|path| {
                let file = file_at(&path);
                (path, file)
            });
            Output::Files(FilesLook {
                files: files.collect(),
                perhaps_altered: repo.perhaps_altered(&new).unwrap_or_default(),
                readable: readable_again(),
                back: !missing.is_empty() && repo.any_audio_here(&missing).unwrap_or(false),
            })
        });
    }

    /// Whether a look landed and is owed again (tests).
    #[cfg(test)]
    pub(super) fn files_were_looked_at(&self) -> bool {
        self.files.due && !self.files.looking
    }

    /// A look landed.
    pub(super) fn looked(&mut self, output: Output) {
        self.files.looking = false;
        // Asked for since this one began, which can have been too early to see
        // why.
        let again = std::mem::take(&mut self.files.due);
        if let Output::Files(found) = output {
            self.take_in(found);
        }
        if again {
            self.look();
        }
    }

    fn take_in(&mut self, found: FilesLook) {
        let FilesLook {
            files,
            perhaps_altered,
            readable,
            back,
        } = found;
        let known = &mut self.files;
        let mut gone = Vec::new();
        let mut changed = Vec::new();
        let mut to_check = Vec::new();
        let mut analyzed_before = false;
        for (path, file) in files {
            let seen = known.seen.get(&path).copied();
            if seen.is_none() {
                // What is kept of it can be from before the song was opened.
                analyzed_before |= self.analysis.file_is_now(&path, file);
            }
            let doubted = seen.is_none() && perhaps_altered.contains(&path);
            if file.is_none() {
                // One first looked at was there as the song was read, if it
                // is one of the store's.
                if doubted || matches!(seen, Some(Some(_))) {
                    known.gone.insert(path.clone());
                    if !known.given_up.contains(&path) {
                        gone.push(path);
                    }
                } else {
                    known.seen.insert(path, None);
                }
                continue;
            }
            known.gone.remove(&path);
            let another = seen.is_some_and(|was| was != file);
            if known.given_up.contains(&path) || another || readable.contains(&path) {
                changed.push((path, file));
            } else if seen.is_none() {
                if doubted {
                    to_check.push((path.clone(), file));
                }
                known.seen.insert(path, file);
            }
        }
        self.forget_told();
        if analyzed_before {
            self.show_files_as_they_are();
        }
        if !to_check.is_empty() {
            self.measure(to_check, true);
        }
        if gone.is_empty() && changed.is_empty() && !back {
            return;
        }
        // Nothing of it is taken in while the song is being edited, saved or
        // recorded into: looked at again then. What can't be heard is said
        // now, and what a take is sung to by the take
        // ([`SongPracticeDetailViewModel::device_watch_tick`]).
        if !self.is_at_rest() {
            self.files.due = true;
            if !take_in_flight(&self.recording) {
                self.tell_missing_as_it_plays();
            }
            return;
        }
        if !changed.is_empty() {
            self.files_changed(changed);
        }
        if !gone.is_empty() || back {
            // The store says what a clip without its file has for a path, as
            // it does when the song is opened.
            self.reload_if_unchanged(ReloadThen::Files(gone));
        }
    }

    /// The song's files at `changed` are others now.
    fn files_changed(&mut self, changed: Vec<(String, FileStamp)>) {
        for (path, file) in &changed {
            self.files.seen.insert(path.clone(), *file);
            self.files.given_up.remove(path);
            self.analysis.file_is_now(path, *file);
            self.analysis.file_is_back(path);
        }
        self.show_files_as_they_are();
        // Played from the file as it was opened.
        self.c.engine.restage();
        self.resync(ResyncThen::Reload(ReloadThen::Nothing));
        self.measure(changed, false);
    }

    /// Has the waveforms of `files` made, to be drawn: with `if_altered`, only
    /// of those that turn out to hold something else than was imported.
    fn measure(&mut self, files: Vec<(String, FileStamp)>, if_altered: bool) {
        let analyze = Arc::clone(&self.c.analyze);
        let repo = Arc::clone(&self.c.repository);
        let page_left = self.analysis.left();
        self.c
            .job(JobKind::Analyze, Pending::FileWaveforms, move || {
                // Each is read as a whole, for a page that shows it.
                let files = files.into_iter();
                let files = files.take_while(|_| !page_left.load(Ordering::SeqCst));
                let measured = files.map(|(path, file)| {
                    let of_another = !if_altered || repo.is_altered(&path).unwrap_or(false);
                    // One that can't be read keeps the waveform it had: its
                    // analysis says why there is none.
                    let made = || jobs::analyze_said(&*analyze, &path).ok();
                    let waveform = of_another.then(made).flatten();
                    FileWaveform {
                        written_to: file_at(&path) != file,
                        path,
                        file,
                        waveform,
                    }
                });
                Output::FileWaveforms(measured.collect())
            });
    }

    /// Asks for the analyses on screen again, of what is there now.
    fn show_files_as_they_are(&mut self) {
        if self.shows_selected_analysis() {
            self.ensure_selected_spectrogram();
        }
        self.analysis_call(|a, h| a.refresh_expanded_lanes(h));
    }

    /// The song was read again for its files, of which `gone` were gone.
    pub(super) fn files_read_again(&mut self, gone: Vec<String>) {
        let Some(p) = self.c.practice.clone() else {
            return;
        };
        for path in paths_of(&p) {
            self.analysis.file_is_back(path);
            if gone.iter().any(|g| g == path) {
                self.files.given_up.insert(path.to_string());
            }
        }
        self.show_files_as_they_are();
        self.tell_missing_as_it_plays();
        // One put back can be another than was there.
        self.look();
    }

    /// The song was read from the store, for whatever reason, which names the
    /// files that are there. One that was gone and is named is back, or went
    /// since: that is looked at.
    pub(super) fn files_named(&mut self) {
        let Some(p) = self.c.practice.clone() else {
            return;
        };
        let named = paths_of(&p);
        self.files.gone.retain(|path| named.contains(path.as_str()));
        self.forget_told();
        if !self.files.gone.is_empty() {
            self.look();
        }
    }

    /// A lane whose files are all there is said to miss one again when it
    /// does.
    fn forget_told(&mut self) {
        let missing = |t: &Arc<AudioTrack>| {
            let mut paths = t.clips.iter().map(|c| c.audio_file_path.as_str());
            paths.any(|path| self.files.is_missing(path))
        };
        self.missing_told
            .retain(|id| self.c.track_by_id(id).as_ref().is_some_and(missing));
    }

    /// The song was read or saved: files it did not play before are looked
    /// at, so that a change of them shows.
    pub(super) fn look_at_new_files(&mut self) {
        let new = |p: &SongPractice| {
            paths_of(p).into_iter().any(|path| {
                AssetStore::asset_id_of(path).is_none() && !self.files.seen.contains_key(path)
            })
        };
        if self.c.practice.as_deref().is_some_and(new) {
            self.look();
        }
    }

    /// The waveforms of files that changed were made.
    pub(super) fn file_waveforms_made(&mut self, output: Output) {
        let Output::FileWaveforms(made) = output else {
            return;
        };
        let known = &mut self.files;
        let mut again = false;
        for of in made {
            // A look found another file there since, and has that measured.
            if known.seen.get(&of.path) != Some(&of.file) {
                continue;
            }
            again |= of.written_to;
            if let Some(waveform) = of.waveform.filter(|_| !of.written_to) {
                known.waveforms.insert(of.path, waveform);
            }
        }
        if again {
            let after = STILL_WRITTEN;
            self.c.out.push(Effect::LookAtFiles { after });
        }
    }

    /// Does what waited for the song to be at rest: another look, and the new
    /// waveforms.
    pub(super) fn catch_up_on_files(&mut self) {
        let look = self.files.due && !self.files.looking;
        if (!look && self.files.waveforms.is_empty()) || !self.is_at_rest() {
            return;
        }
        if look {
            self.look();
        }
        let made = std::mem::take(&mut self.files.waveforms);
        self.draw_waveforms(made);
    }

    /// Puts the waveforms `made` in the clips that play their files. The song
    /// is at rest and stays so: nothing of it is there to be saved.
    fn draw_waveforms(&mut self, made: HashMap<String, WaveformResult>) {
        if made.is_empty() {
            return;
        }
        self.c.drawn.extend(made);
        let Some(p) = self.c.practice.as_deref() else {
            return;
        };
        let next = self.c.as_drawn(p.clone());
        self.c.set_practice(next);
        self.c.persisted = self.c.practice.clone();
        self.c.notify();
    }

    /// Puts the waveforms `measured` of files, by path, in the clips that play
    /// them, for the save that follows: it keeps those of the files that hold
    /// what was imported.
    pub(super) fn redraw_waveforms(&mut self, measured: HashMap<String, Measured>) {
        let Some(p) = self.c.practice.clone() else {
            return;
        };
        let own = |c: &AudioClip| {
            let of = measured.get(&c.audio_file_path).filter(|of| of.own)?;
            Some(of.waveform.peaks.clone())
        };
        let next = with_waveforms(&p, own).unwrap_or_else(|| (*p).clone());
        for (path, of) in measured {
            if of.own {
                self.c.drawn.remove(&path);
            } else {
                self.c.drawn.insert(path, of.waveform);
            }
        }
        self.c.set_practice(self.c.as_drawn(next));
    }

    /// Whether the song holds nothing unsaved and nothing is changing it: it
    /// can be read again, and what else is known of its files taken in. While
    /// it is being read again it is not: what was read is dropped if the page
    /// shows another practice by then.
    fn is_at_rest(&self) -> bool {
        let c = &self.c;
        let mut waited_for = c.pending.values();
        let read_again = waited_for.any(|p| matches!(p, Pending::Reload { .. }));
        let unchanged = match (&c.practice, &c.persisted) {
            (Some(current), Some(persisted)) => Arc::ptr_eq(current, persisted),
            _ => false,
        };
        unchanged
            && !read_again
            && !c.disposed
            && !c.load_running
            && !c.saving
            && !c.save_kick
            && c.save_queue.is_empty()
            && !self.busy()
            && !take_in_flight(&self.recording)
            && !self.is_separating()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waveform(peaks: &[f64], duration_ms: i64) -> WaveformResult {
        WaveformResult {
            peaks: peaks.to_vec(),
            duration_ms,
        }
    }

    #[test]
    fn a_file_of_another_length_is_drawn_at_its_own_pace() {
        // As long as the clip: as measured.
        let same = waveform(&[0.1, 0.9], 1000);
        assert_eq!(peaks_over(&same, 1010), [0.1, 0.9]);
        // Half as long: silence follows it.
        let short = peaks_over(&waveform(&[0.5; 100], 1000), 2000);
        assert_eq!(short.len(), DEFAULT_TARGET_BUCKETS);
        assert!(short[..DEFAULT_TARGET_BUCKETS / 2]
            .iter()
            .all(|p| *p == 0.5));
        assert!(short[DEFAULT_TARGET_BUCKETS / 2..]
            .iter()
            .all(|p| *p == 0.0));
        // Twice as long: its first half.
        let mut halves = vec![0.25; 500];
        halves.extend([1.0; 500]);
        let long = peaks_over(&waveform(&halves, 4000), 2000);
        assert!(long.iter().all(|p| *p == 0.25), "nothing of its end");
        // Nothing measured, nothing drawn.
        assert!(peaks_over(&waveform(&[], 1000), 3000).is_empty());
    }
}
