//! Lyrics: the panel's modes and draft, the text edits and imports, and
//! tap-to-time sync with its cursor.

use std::ops::Range;
use std::path::Path;
use std::time::Duration;

use vocara_model::models::lyric_line::LyricLine;
use vocara_model::util::dart_string;
use vocara_model::util::lyrics_format::{
    align_lines_default, is_lrc_document, looks_like_lrc, lyrics_to_plain_text, parse_lrc,
    parse_plain_lyrics,
};
use vocara_model::util::name::as_read;

use super::jobs::{self, Failure, LyricsRead, Output};
use super::persist::{Pending, SaveKind, SaveThen};
use super::{Call, Core, Effect, JobKind, LyricsMode, Reply, SongPracticeDetailViewModel, Started};

/// What a lyrics write's caller does with its answer.
pub(super) enum LyricsThen {
    /// Nothing awaits it (a stamp, a clear).
    Nothing,
    /// A call awaits whether it landed.
    Reply(Call),
}

/// A dropped lyrics file is read no further than this.
const LYRICS_FILE_CAP: u64 = 512 * 1024;

/// What a dropped file that is no lyrics file is told.
pub const DROP_A_LYRICS_FILE: &str = "Drop a .lrc or .txt lyrics file.";

/// The extensions of the files the lyrics import reads, which its open panel
/// offers.
pub const LYRICS_FILE_EXTENSIONS: [&str; 3] = [LRC, "txt", "text"];

/// The extension of a file whose lines may have times.
const LRC: &str = "lrc";

/// Which of [`LYRICS_FILE_EXTENSIONS`] `path` has, in any case.
pub fn lyrics_file_extension(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?;
    LYRICS_FILE_EXTENSIONS
        .into_iter()
        .find(|known| ext.eq_ignore_ascii_case(known))
}

fn any_timed(lines: &[LyricLine]) -> bool {
    lines.iter().any(LyricLine::is_synced)
}

/// How alike two lines must read for the new one to be the old one
/// reworded (see [`line_likeness`]).
const REWORDED_LIKENESS: f64 = 0.5;

/// How alike they must read in a long changed stretch (one of more than
/// [`LONG_STRETCH`] line pairs), which may be other lyrics pasted over these:
/// among dozens of lines many read half alike by chance.
const LONG_REWORDED_LIKENESS: f64 = 0.75;

const LONG_STRETCH: usize = 400;

/// The most characters of a line compared.
const REWORDED_CHARS_CAP: usize = 256;

/// The most character pairs one changed stretch is compared over; past it
/// its new lines are new.
const REWORDED_CELLS_CAP: usize = 400 * REWORDED_CHARS_CAP * REWORDED_CHARS_CAP;

/// The length of the longest common subsequence of `a` and `b`.
fn common_run<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    let mut row = vec![0usize; b.len() + 1];
    for x in a {
        let mut diagonal = 0;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if x == y {
                diagonal + 1
            } else {
                above.max(row[j])
            };
            diagonal = above;
        }
    }
    row[b.len()]
}

/// How alike two lines read, 0 to 1: twice what they share over what they
/// hold together, by characters (a fixed typo) or by words (a word added to
/// a short line), whichever is more.
fn line_likeness(a: &str, b: &str) -> f64 {
    let ratio = |common: usize, total: usize| {
        if total == 0 {
            0.0
        } else {
            2.0 * common as f64 / total as f64
        }
    };
    let ca: Vec<char> = a.chars().take(REWORDED_CHARS_CAP).collect();
    let cb: Vec<char> = b.chars().take(REWORDED_CHARS_CAP).collect();
    let wa: Vec<&str> = a.split_whitespace().collect();
    let wb: Vec<&str> = b.split_whitespace().collect();
    ratio(common_run(&ca, &cb), ca.len() + cb.len())
        .max(ratio(common_run(&wa, &wb), wa.len() + wb.len()))
}

/// Hands `pair` each changed stretch between the lines `from` (index of the
/// new line → index of the old one, of `old` lines) keeps, which run in
/// order: the old lines it dropped and the new ones it took there.
fn in_each_stretch(
    old: usize,
    from: &mut [Option<usize>],
    pair: impl Fn(Range<usize>, Range<usize>, &mut [Option<usize>]),
) {
    let (mut p, mut n) = (0, 0);
    for j in 0..from.len() {
        if let Some(i) = from[j] {
            pair(p..i, n..j, from);
            p = i + 1;
            n = j + 1;
        }
    }
    pair(p..old, n..from.len(), from);
}

/// For each line of `next`, an edit of the lines `prev`, the line of `prev`
/// it continues (its index), in order; none for a new line. A line with words
/// continues the one of the same words ([`as_read`]), of two such the one
/// written the same; else the one it rewords ([`pair_reworded`]). The blank
/// lines go by the lines around them, not these by the blank ones: one gap
/// between two verses more or less put each verse beside another.
fn continued_lines(prev: &[&str], next: &[&str]) -> Vec<Option<usize>> {
    let worded = |lines: &[&str]| -> Vec<usize> {
        (0..lines.len()).filter(|&i| !lines[i].is_empty()).collect()
    };
    let (old, new) = (worded(prev), worded(next));
    let old_text: Vec<&str> = old.iter().map(|&i| prev[i]).collect();
    let new_text: Vec<&str> = new.iter().map(|&j| next[j]).collect();
    let old_read: Vec<String> = old_text.iter().map(|l| as_read(l)).collect();
    let new_read: Vec<String> = new_text.iter().map(|l| as_read(l)).collect();
    let mut kept = align_lines_default(&old_text, &new_text);
    in_each_stretch(old.len(), &mut kept, |p, n, kept| {
        let first = p.start;
        let same = align_lines_default(&old_read[p], &new_read[n.clone()]);
        for (j, i) in n.zip(same) {
            kept[j] = i.map(|i| first + i);
        }
    });
    in_each_stretch(old.len(), &mut kept, |p, n, kept| {
        pair_reworded(&old_read, &new_read, p, n, kept);
    });
    let mut from = vec![None; next.len()];
    for (&j, i) in new.iter().zip(kept) {
        from[j] = i.map(|i| old[i]);
    }
    in_each_stretch(prev.len(), &mut from, |p, n, from| {
        let gaps = n.filter(|&j| next[j].is_empty());
        for (i, j) in p.filter(|&i| prev[i].is_empty()).zip(gaps) {
            from[j] = Some(i);
        }
    });
    from
}

/// Pairs the lines an edit reworded where they stood, in one changed stretch
/// (the old lines `p`, the new lines `n`): each new line takes the old line
/// it most reads like, in order, when they read alike enough
/// ([`REWORDED_LIKENESS`]). A new line like none of them is an insert, and an
/// old one nothing took a delete.
fn pair_reworded(
    prev: &[String],
    next: &[String],
    p: Range<usize>,
    n: Range<usize>,
    from: &mut [Option<usize>],
) {
    let chars = |lines: &[String]| -> usize {
        let len = |l: &String| l.chars().take(REWORDED_CHARS_CAP).count();
        lines.iter().map(len).sum()
    };
    let cells = chars(&prev[p.clone()]).saturating_mul(chars(&next[n.clone()]));
    if cells == 0 || cells > REWORDED_CELLS_CAP {
        return;
    }
    let (old, new): (Vec<usize>, Vec<usize>) = (p.collect(), n.collect());
    let enough = if old.len() * new.len() > LONG_STRETCH {
        LONG_REWORDED_LIKENESS
    } else {
        REWORDED_LIKENESS
    };
    let like: Vec<Vec<f64>> = old
        .iter()
        .map(|&i| {
            new.iter()
                .map(|&j| line_likeness(&prev[i], &next[j]))
                .collect()
        })
        .collect();
    // The best total likeness of the pairs from (a, b) on, in order.
    let (n_old, n_new) = (old.len(), new.len());
    let mut best = vec![vec![0.0f64; n_new + 1]; n_old + 1];
    for a in (0..n_old).rev() {
        for b in (0..n_new).rev() {
            let mut v = best[a + 1][b].max(best[a][b + 1]);
            if like[a][b] >= enough {
                v = v.max(best[a + 1][b + 1] + like[a][b]);
            }
            best[a][b] = v;
        }
    }
    let (mut a, mut b) = (0, 0);
    while a < n_old && b < n_new {
        if like[a][b] >= enough && best[a][b] == best[a + 1][b + 1] + like[a][b] {
            from[new[b]] = Some(old[a]);
            a += 1;
            b += 1;
        } else if best[a][b] == best[a + 1][b] {
            a += 1;
        } else {
            b += 1;
        }
    }
}

fn same_words(a: Option<&[LyricLine]>, b: &[LyricLine]) -> bool {
    let Some(a) = a else {
        return false;
    };
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.text == y.text)
}

impl Core {
    pub(super) fn lyrics(&self) -> &[LyricLine] {
        self.practice
            .as_deref()
            .map_or(&[], |p| p.lyrics.as_slice())
    }

    // Tap-to-time sync. The cursor indexes `sync_words`, the lyrics it was
    // placed on, and is read through `cursor`, which re-seeds it whenever the
    // words under it changed — however they changed (a peer's merged lines
    // left it at 5 of 2). Two rules keep it honest through failed writes,
    // with no per-path bookkeeping (each such patch opened the next
    // interleaving):
    //  * it rests on a line with words and no time, or past the last line
    //    when every line has one: a tap never takes a line's time. Sync
    //    opened on lines all timed (an import's) stood on the first, and the
    //    Space meant to pause the song took that line's time, the next Space
    //    the next line's. A line's own click re-times it, and Clear, which
    //    asks, takes them all;
    //  * a failed write that reverts the lyrics to the disk's re-seeds the
    //    cursor on them, from the earliest line stamped since they were last
    //    saved (see `revert_to`): the stamps, the cleared or imported text it
    //    was placed on, are gone, and a cursor left there skipped a lost
    //    one.
    pub(super) fn cursor(&self) -> usize {
        let now = self.lyrics();
        let changed = self.sync_words.borrow().as_deref() != Some(now);
        if changed {
            let was = self.sync_words.borrow().clone();
            if !same_words(was.as_deref(), now)
                || was.as_deref().is_some_and(any_timed) && !any_timed(now)
            {
                // Other words; or every time gone from the same ones (a
                // peer's clear): start over from the first, as a clear here
                // does. Other new times (a stamp, a peer's) leave it on the
                // line it is on, or take it on from there.
                self.sync_index.set(0);
            }
            *self.sync_words.borrow_mut() = Some(now.to_vec());
        }
        // The next line to time from where it was left, else one passed over.
        let next = self
            .first_untimed_from(self.sync_index.get())
            .or_else(|| self.first_untimed_from(0))
            .unwrap_or(now.len());
        self.sync_index.set(next);
        next
    }

    pub(super) fn place_cursor(&self, index: usize) {
        self.sync_index.set(index);
        *self.sync_words.borrow_mut() = Some(self.lyrics().to_vec());
    }

    /// The first line from `from` on that carries words and no time; `None`
    /// when none does.
    pub(super) fn first_untimed_from(&self, from: usize) -> Option<usize> {
        let lyrics = self.lyrics();
        (from..lyrics.len()).find(|&i| !lyrics[i].is_blank() && !lyrics[i].is_synced())
    }
}

impl SongPracticeDetailViewModel {
    pub fn lyrics(&self) -> &[LyricLine] {
        self.c.lyrics()
    }

    pub fn has_lyrics(&self) -> bool {
        !self.c.lyrics().is_empty()
    }

    pub fn lyrics_mode(&self) -> LyricsMode {
        self.c.lyrics_mode
    }

    /// Bumped each time the lyrics editor opens, so a Save whose write lands
    /// late closes only the editing session it was tapped in — not one the
    /// user opened again in the meantime.
    pub fn lyrics_edit_session(&self) -> u64 {
        self.c.lyrics_edit_session
    }

    pub fn set_lyrics_mode(&mut self, mode: LyricsMode) {
        if self.c.lyrics_mode == mode {
            return;
        }
        self.c.lyrics_mode = mode;
        if mode == LyricsMode::Edit {
            self.c.lyrics_edit_session += 1;
        }
        if mode != LyricsMode::Edit {
            self.c.lyrics_draft = None;
        }
        if mode == LyricsMode::Sync {
            self.c.place_cursor(0);
        }
        self.c.notify();
    }

    /// The open lyrics editor's unsaved text. Held here, not in the editor:
    /// a switch to another right-panel tab or a collapse of the panel
    /// disposes the editor, which then reopened on the saved lyrics and the
    /// edit was gone. Memory only — the editor's Save is the one thing that
    /// applies it — and dropped when the editor closes (Save, Cancel) or the
    /// screen does.
    pub fn lyrics_draft(&self) -> Option<&str> {
        self.c.lyrics_draft.as_deref()
    }

    pub fn set_lyrics_draft(&mut self, draft: Option<String>) {
        self.c.lyrics_draft = draft;
    }

    pub fn lyrics_focus(&self) -> bool {
        self.c.lyrics_focus
    }

    pub fn set_lyrics_focus(&mut self, on: bool) {
        if self.c.lyrics_focus == on {
            return;
        }
        self.c.lyrics_focus = on;
        self.c.notify();
    }

    /// Index of the line highlighted at `position_ms` (the synced line with
    /// the LATEST time at or before the playhead), or `None`. Picking by max
    /// time rather than highest index keeps the karaoke highlight correct
    /// even if the user stamped lines out of time order (the times need not
    /// be monotonic with the line order).
    pub fn current_lyric_index(&self, position_ms: i64) -> Option<usize> {
        lyric_index_at(self.c.lyrics(), position_ms)
    }

    pub fn seek_to_lyric(&mut self, line: &LyricLine) {
        if let Some(t) = line.time_ms {
            self.seek(Duration::from_millis(u64::try_from(t).unwrap_or(0)));
        }
    }

    pub fn lyrics_as_text(&self) -> String {
        lyrics_to_plain_text(self.c.lyrics())
    }

    /// The tap-to-time cursor: the line the next tap times, or the line count
    /// when every line has its time.
    pub fn sync_index(&self) -> usize {
        self.c.cursor()
    }

    /// Replaces lyrics from edited plain text, keeping existing line times
    /// on the lines they belong to: an unchanged line keeps its own, matched
    /// in order, and a line reworded where it stood (a fixed typo, a word
    /// added) keeps the time of the line it replaced when the two still
    /// read alike (see [`pair_edited_lines`]). An inserted line starts
    /// untimed and a deleted line's time goes with it: inserting, deleting,
    /// or reordering a line in the editor must not pin an old timestamp
    /// onto different words — or onto a blank line. Answers whether the
    /// write landed (the editor keeps the draft if not).
    pub fn set_lyrics_text(&mut self, text: &str) -> Started {
        let call = self.next_call();
        self.set_lyrics_text_inner(text, LyricsThen::Reply(call));
        self.started(call)
    }

    fn set_lyrics_text_inner(&mut self, text: &str, then: LyricsThen) {
        let prev = self.c.lyrics().to_vec();
        // Saved unchanged: nothing to write. The plain text cannot carry a
        // time on a blank line (an LRC end-of-line or instrumental marker),
        // and the round trip dropped every one, leaving the line before it
        // lit through the gap. Only with nothing pending, though: unchanged
        // from a write still queued (a second Save) said "saved" at once, the
        // editor closed, and that write then failed and reverted the text
        // with the draft gone.
        if self.c.unsaved_from.is_none() && text == lyrics_to_plain_text(&prev) {
            return self.lyrics_saved(then, Ok(true));
        }
        self.replace_lyrics(keep_times(&prev, &parse_plain_lyrics(text)), then);
    }

    /// Imports pasted/dropped lyrics — `.lrc` if it has time tags, else
    /// plain. Answers whether the write landed.
    pub fn import_lyrics(&mut self, content: &str) -> Started {
        let call = self.next_call();
        self.import_lyrics_inner(content, LyricsThen::Reply(call));
        self.started(call)
    }

    fn import_lyrics_inner(&mut self, content: &str, then: LyricsThen) {
        match self.lyric_lines(content) {
            Some(lines) => self.replace_lyrics(lines, then),
            None => self.lyrics_saved(then, Ok(false)),
        }
    }

    /// The lines of `content`: `.lrc` if it has time tags, else plain. `None`
    /// where it holds no lyrics, which is said.
    fn lyric_lines(&mut self, content: &str) -> Option<Vec<LyricLine>> {
        let lines = if looks_like_lrc(content) {
            match parse_lrc(content) {
                Ok(lines) => lines,
                Err(e) => {
                    let message = match e {
                        vocara_model::Error::Format { message, .. } => message,
                        other => other.to_string(),
                    };
                    self.c.toast(&message);
                    return None;
                }
            }
        } else {
            parse_plain_lyrics(content)
        };
        self.with_words(lines)
    }

    /// `lines`, or `None`, said, where none of them has a word.
    fn with_words(&mut self, lines: Vec<LyricLine>) -> Option<Vec<LyricLine>> {
        if lines.iter().all(LyricLine::is_blank) {
            self.c.toast("That file didn\u{2019}t contain any lyrics.");
            return None;
        }
        Some(lines)
    }

    /// Persists a NEW text (an import, an edit), shown at once, and re-seeds
    /// the sync cursor on it. Forced, not left to the cursor's words check:
    /// the same words re-imported without their times are a new text too,
    /// and the cursor left at line d stamped it while a–c had lost theirs.
    /// (Should the write fail, the revert re-seeds on the disk's text: see
    /// `revert_to`.)
    fn replace_lyrics(&mut self, lines: Vec<LyricLine>, then: LyricsThen) {
        let reach = self.timeline_reach();
        let enqueued = self.set_lyrics(lines, then);
        // Lines past the audio dropped (or their times): a delete there.
        self.fit_timeline_after_mark_delete(reach);
        *self.c.sync_words.borrow_mut() = None;
        self.c.unsaved_from = Some(0);
        self.c.notify();
        if let Some(then) = enqueued {
            self.lyrics_saved(then, Ok(false));
        }
    }

    /// Reads the lyrics of a dropped (or chosen) file: validates the type +
    /// size and reads its lines, for the page to hand to
    /// [`Self::import_lyric_lines`] — with feedback on every failure path so
    /// the drop never silently does nothing, OOMs on a huge file, or
    /// overwrites the lyrics with the contents of an unrelated file. (Read
    /// before the page asks to replace the lyrics: a file that turned out to
    /// hold none had asked first. The page turns a file of another type away
    /// by itself, in the words of how the file came:
    /// [`lyrics_file_extension`].)
    pub fn read_lyrics_file(&mut self, path: &str) -> Started {
        let call = self.next_call();
        let Some(ext) = lyrics_file_extension(Path::new(path)) else {
            self.c.toast(DROP_A_LYRICS_FILE);
            self.c.reply(Reply::LyricsRead { call, lines: None });
            return self.started(call);
        };
        let path = path.to_string();
        self.c.job(
            JobKind::ReadLyrics,
            Pending::LyricsFile {
                call,
                lrc: ext == LRC,
            },
            move || Output::Lyrics(jobs::read_lyrics_file(&path, LYRICS_FILE_CAP)),
        );
        self.started(call)
    }

    pub(super) fn lyrics_file_read(&mut self, call: Call, lrc: bool, output: Output) {
        let lines = match output {
            Output::Lyrics(LyricsRead::Text(text)) => {
                // A .lrc file is LRC wherever its time tags are; a text file
                // only when every line is timed (see is_lrc_document):
                // parse_lrc drops untimed lines, so one "Guitar solo [2:30]"
                // kept that line of a .txt alone.
                if lrc || is_lrc_document(&text) {
                    self.lyric_lines(&text)
                } else {
                    self.with_words(parse_plain_lyrics(&text))
                }
            }
            Output::Lyrics(LyricsRead::TooLarge) => {
                self.c.toast("That file is too large to be lyrics.");
                None
            }
            _ => {
                self.c.toast("Couldn\u{2019}t read that file as lyrics.");
                None
            }
        };
        self.c.reply(Reply::LyricsRead { call, lines });
    }

    /// Replaces the lyrics with a file's `lines`
    /// ([`Self::read_lyrics_file`]). Answers whether the write landed.
    pub fn import_lyric_lines(&mut self, lines: Vec<LyricLine>) -> Started {
        // No take or edit guard, as for pasted lyrics: the text goes onto the
        // live model and its write queues behind any other. Refused, the same
        // lines dropped mid-take were turned away while pasted ones were
        // taken.
        let call = self.next_call();
        self.replace_lyrics(lines, LyricsThen::Reply(call));
        self.started(call)
    }

    /// Applies text saved from the editor: parsed as `.lrc` when the WHOLE
    /// text reads as an LRC document (so pasting LRC just works), otherwise
    /// as plain text (keeping times). The whole-document test matters here
    /// and not on the import path: `parse_lrc` drops untimed lines by
    /// design, so routing on a single stray `[04:33]` would delete every
    /// other line the user typed. Answers whether it persisted — a failed
    /// write reverts the model to what's on disk, so the editor must stay
    /// open on false or the draft is lost.
    pub fn apply_edited_lyrics(&mut self, text: &str) -> Started {
        let call = self.next_call();
        if is_lrc_document(text) {
            self.import_lyrics_inner(text, LyricsThen::Reply(call));
        } else {
            self.set_lyrics_text_inner(text, LyricsThen::Reply(call));
        }
        self.started(call)
    }

    /// Whether a tap or a click times a line now: only where the playhead
    /// marks a place in the song (`PlaybackController::marks_the_song`). In
    /// a song with nothing to play, each tap put 0:00 over the time an
    /// imported line came with.
    pub fn times_lyrics(&self) -> bool {
        self.with_playback(|p, host| p.marks_the_song(host))
    }

    /// Stamps the next line without a time at the playhead (see
    /// [`Self::times_lyrics`]), then goes on to the one after it.
    #[must_use]
    pub fn stamp_next_lyric(&mut self) -> Vec<Effect> {
        let index = self.c.cursor();
        self.stamp_and_advance(index);
        self.finish()
    }

    /// Stamps a specific line at the current playhead (a re-time, or a line
    /// the taps passed), then carries on after it, as a tap would: parked on
    /// the clicked line, the next Space re-stamped it with the following
    /// line's time.
    #[must_use]
    pub fn stamp_lyric_at(&mut self, index: usize) -> Vec<Effect> {
        self.stamp_and_advance(index);
        self.finish()
    }

    fn stamp_and_advance(&mut self, index: usize) {
        if index >= self.c.lyrics().len() || !self.times_lyrics() {
            return;
        }
        // Advance the cursor BEFORE awaiting the write. Two taps land faster
        // than one save round-trip, and computing the advance afterwards
        // reads a cursor the other tap already moved: both would stamp this
        // line and the cursor would jump a line past them, leaving it
        // unstamped. A write that fails reverts the lyrics and re-seeds the
        // cursor (see revert_to): back on this line, or on the earliest stamp
        // of a run that write took with it.
        self.c.unsaved_from = Some(self.c.unsaved_from.unwrap_or(index).min(index));
        self.c.place_cursor(index + 1);
        self.c.notify();
        self.stamp_at(index);
    }

    /// Writes the playhead onto `index` WITHOUT touching the sync cursor —
    /// its callers own the cursor.
    fn stamp_at(&mut self, index: usize) {
        let at = i64::try_from(self.playback.position().as_millis()).unwrap_or(i64::MAX);
        let lines: Vec<LyricLine> = self
            .c
            .lyrics()
            .iter()
            .enumerate()
            .map(|(i, l)| {
                if i == index {
                    LyricLine {
                        time_ms: Some(at),
                        ..l.clone()
                    }
                } else {
                    l.clone()
                }
            })
            .collect();
        if let Some(then) = self.set_lyrics(lines, LyricsThen::Nothing) {
            self.lyrics_saved(then, Ok(false));
        }
    }

    #[must_use]
    pub fn clear_lyric_times(&mut self) -> Vec<Effect> {
        // Every line is untimed now: the cursor starts over.
        self.c.place_cursor(0);
        self.c.unsaved_from = Some(0);
        let lines: Vec<LyricLine> = self
            .c
            .lyrics()
            .iter()
            .map(|l| LyricLine {
                time_ms: None,
                ..l.clone()
            })
            .collect();
        let reach = self.timeline_reach();
        if let Some(then) = self.set_lyrics(lines, LyricsThen::Nothing) {
            self.lyrics_saved(then, Ok(false));
        }
        self.fit_timeline_after_mark_delete(reach);
        self.finish()
    }

    /// Persists a lyrics change without re-syncing the audio engine (lyrics
    /// don't affect playback), so tap-to-time while playing doesn't glitch
    /// the audio — unless the save merged a concurrent change. Runs on the
    /// same save chain as every save. Hands `then` back when there is no
    /// practice to write to (the caller answers it: not landed).
    fn set_lyrics(&mut self, lines: Vec<LyricLine>, then: LyricsThen) -> Option<LyricsThen> {
        let Some(practice) = self.c.practice.as_deref() else {
            return Some(then);
        };
        let next = vocara_model::models::song_practice::SongPractice {
            lyrics: lines,
            ..practice.clone()
        };
        self.c.set_practice(next);
        // Landed only if no revert came first. A queued write sends the model
        // as it is when it runs, so a save failing ahead of it sent these
        // lines too, and its revert threw them away: the write then saved the
        // reverted model and said it landed, and the editor closed with its
        // draft gone. (A false "not landed" only keeps the editor open: an
        // unchanged Save closes it.)
        let reverts = self.c.reverts;
        self.enqueue_save(SaveKind::Lyrics { reverts }, SaveThen::Lyrics(then));
        None
    }

    pub(super) fn lyrics_saved(&mut self, then: LyricsThen, result: Result<bool, Failure>) {
        let landed = result.unwrap_or(false);
        match then {
            LyricsThen::Nothing => {}
            LyricsThen::Reply(call) => self.c.reply(Reply::LyricsSaved { call, landed }),
        }
    }
}

/// `parsed`, the lines of edited plain text, each keeping the time of the
/// line of `prev` it continues ([`continued_lines`]), as a Save keeps them.
fn keep_times(prev: &[LyricLine], parsed: &[LyricLine]) -> Vec<LyricLine> {
    // A line keeps its time only from the line it continues, in order:
    // matched on text alone and handed out first come first served, a
    // fixed typo in the first chorus gave the second chorus the first
    // one's time. Matched on equal text alone, fixing a typo in a synced line
    // lost its time, and so did every line of a song put in sentence case.
    let prev_texts: Vec<&str> = prev.iter().map(|l| dart_string::trim(&l.text)).collect();
    let next_texts: Vec<&str> = parsed.iter().map(|l| dart_string::trim(&l.text)).collect();
    let from = continued_lines(&prev_texts, &next_texts);
    let mut next: Vec<LyricLine> = parsed
        .iter()
        .enumerate()
        .map(|(i, line)| match from.get(i).copied().flatten() {
            Some(j) if prev[j].time_ms.is_some() => LyricLine {
                time_ms: prev[j].time_ms,
                ..line.clone()
            },
            _ => line.clone(), // a new line carries no time
        })
        .collect();
    // The timed blank lines that closed the old last line (its end
    // marker) still close it, when it is still the last.
    if !parsed.is_empty() {
        if let Some(last) = from.get(parsed.len() - 1).copied().flatten() {
            let tail = &prev[last + 1..];
            if tail.iter().all(LyricLine::is_blank) {
                next.extend(tail.iter().filter(|l| l.is_synced()).cloned());
            }
        }
    }
    next
}

/// The lines the lyrics editor's `text` would save as over the saved
/// `prev` ([`SongPracticeDetailViewModel::apply_edited_lyrics`]): an LRC
/// document's own, else the plain lines with the times they keep. For the
/// Focus view opened from the editor, which showed the saved lyrics, not
/// the text being edited.
pub fn lines_after_edit(prev: &[LyricLine], text: &str) -> Vec<LyricLine> {
    if text == lyrics_to_plain_text(prev) {
        return prev.to_vec();
    }
    if is_lrc_document(text) && looks_like_lrc(text) {
        if let Ok(lines) = parse_lrc(text) {
            return lines;
        }
    }
    keep_times(prev, &parse_plain_lyrics(text))
}

/// Index of the line of `lines` highlighted at `position_ms`: the synced
/// line with the latest time at or before it, or `None`. Picking by time
/// rather than by index keeps the karaoke highlight right even with lines
/// stamped out of time order.
pub fn lyric_index_at(lines: &[LyricLine], position_ms: i64) -> Option<usize> {
    let mut idx = None;
    let mut best = -1;
    for (i, line) in lines.iter().enumerate() {
        if let Some(t) = line.time_ms {
            if t <= position_ms && t >= best {
                best = t;
                idx = Some(i);
            }
        }
    }
    idx
}
