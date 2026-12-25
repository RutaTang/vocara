//! One WAV of what a lane of several clips plays: from the first clip's start
//! to the last one's end, the clip on top where clips overlap, silence where
//! there is none, by the rule playback stages the lane by ([`lane_pieces`]).
//! Of the lane's mixer settings and effects it has nothing, as a single
//! clip's file has none.
//!
//! A clip's samples are copied as they are. What changes them:
//! - a cut, where a clip stacked above takes over or lets go, fades over the
//!   3 ms playback fades it, for it would click;
//! - clips of several sample formats are written as float samples, wide
//!   enough to hold each of them exactly;
//! - where the clips' sample rates differ, those below the highest are
//!   converted to it, and mono plays on both of a stereo file's channels;
//! - a sample that is no number is silent, as it is in playback.
//!
//! The clips are read, converted and written in blocks, so a lane of any
//! length takes little memory. Compressed audio alone is decoded whole, as
//! its import does.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use vocara_engine::declick::fade_shape;
use vocara_engine::resample::{frames_after, BlockResampler};
use vocara_engine::source::CUT_FADE_FRAMES;
use vocara_model::models::audio_track::{lane_pieces, LanePiece};
use vocara_model::util::export_copy::exports;
use vocara_model::util::id::new_id;

use crate::audio_edit_service::{
    compatible_for_merge, eff_fmt, fmt_u16, frames_at, open_for_read, parse_wav_at_path,
    wav_header, WavLayout,
};
use crate::engine::ENGINE_RATE;

/// One of a lane's clips: its audio file, where it starts on the timeline,
/// and its length as the song stores it, which is what it covers of the
/// clips below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneClip {
    pub path: String,
    pub start_ms: i64,
    pub duration_ms: i64,
}

/// What of `clips` is heard, in timeline order. Those with no file play
/// nothing.
fn pieces(clips: &[LaneClip]) -> Vec<LanePiece> {
    let there: Vec<usize> = (0..clips.len())
        .filter(|i| !clips[*i].path.is_empty())
        .collect();
    let lengths: Vec<(i64, i64)> = there
        .iter()
        .map(|i| (clips[*i].start_ms, clips[*i].duration_ms))
        .collect();
    let mut pieces = lane_pieces(&lengths);
    for p in &mut pieces {
        p.clip = there[p.clip];
    }
    pieces.sort_by_key(|p| p.start_ms);
    pieces
}

/// The files of those of `clips` that are heard at all. One that others
/// cover whole is no part of an export: gone or damaged, it does not stop it.
pub(crate) fn heard_files(clips: &[LaneClip]) -> Vec<&str> {
    let mut heard: Vec<usize> = pieces(clips).iter().map(|p| p.clip).collect();
    heard.sort_unstable();
    heard.dedup();
    heard.into_iter().map(|i| clips[i].path.as_str()).collect()
}

/// Decodes the audio file of its first path into a WAV at its second (what
/// the engine does; a test seam).
pub(crate) type Transcode = dyn Fn(&str, &str) -> io::Result<()> + Send + Sync;

/// The frames read and written at a time.
const BLOCK: i64 = 1 << 14;

/// How one sample is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Coding {
    U8,
    I16,
    I24,
    I32,
    F32,
    F64,
}

impl Coding {
    fn of(fmt: &[u8]) -> Option<Coding> {
        match (eff_fmt(fmt), fmt_u16(fmt, 14)) {
            (1, 1..=8) => Some(Coding::U8),
            (1, 9..=16) => Some(Coding::I16),
            (1, 17..=24) => Some(Coding::I24),
            (1, 25..=32) => Some(Coding::I32),
            (3, 32) => Some(Coding::F32),
            (3, 64) => Some(Coding::F64),
            _ => None,
        }
    }

    fn bytes(self) -> usize {
        match self {
            Coding::U8 => 1,
            Coding::I16 => 2,
            Coding::I24 => 3,
            Coding::I32 | Coding::F32 => 4,
            Coding::F64 => 8,
        }
    }

    /// Whether every sample of `block` is a number.
    fn sound(self, block: &[u8]) -> bool {
        let none = |b: &[u8]| !self.read_raw(b).is_finite();
        !matches!(self, Coding::F32 | Coding::F64) || !block.chunks_exact(self.bytes()).any(none)
    }

    /// The sample in `b`, full scale at 1.
    fn read(self, b: &[u8]) -> f64 {
        let v = self.read_raw(b);
        if v.is_finite() {
            v
        } else {
            0.0
        }
    }

    fn read_raw(self, b: &[u8]) -> f64 {
        match self {
            Coding::U8 => (f64::from(b[0]) - 128.0) / 128.0,
            Coding::I16 => f64::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0,
            Coding::I24 => f64::from(i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) / 8_388_608.0,
            Coding::I32 => {
                f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])) / 2_147_483_648.0
            }
            Coding::F32 => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            Coding::F64 => f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
        }
    }

    /// Appends the sample `v` to `out`: what [`Coding::read`] read comes back
    /// byte for byte.
    fn write(self, v: f64, out: &mut Vec<u8>) {
        // A cast saturates at both ends of the integer.
        match self {
            Coding::U8 => out.push((v * 128.0 + 128.0).round() as u8),
            Coding::I16 => out.extend(((v * 32_768.0).round() as i16).to_le_bytes()),
            Coding::I24 => {
                let whole = (v * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
                out.extend(&whole.to_le_bytes()[..3]);
            }
            Coding::I32 => out.extend(((v * 2_147_483_648.0).round() as i32).to_le_bytes()),
            Coding::F32 => out.extend((v as f32).to_le_bytes()),
            Coding::F64 => out.extend(v.to_le_bytes()),
        }
    }
}

/// A clip's audio, in a WAV.
struct Source {
    path: String,
    wav: WavLayout,
    coding: Coding,
    channels: usize,
    rate: u32,
    frames: i64,
}

impl Source {
    fn open(path: &str) -> io::Result<Source> {
        let source = parse_wav_at_path(path)?.and_then(|wav| {
            Some(Source {
                path: path.to_string(),
                coding: Coding::of(&wav.fmt)?,
                channels: usize::try_from(fmt_u16(&wav.fmt, 2)).ok()?,
                rate: u32::try_from(wav.sample_rate).ok()?,
                frames: wav.data_len / wav.block_align,
                wav,
            })
        });
        source.ok_or_else(unreadable)
    }

    /// Its file, at frame `at`.
    fn at(&self, at: i64) -> io::Result<File> {
        let mut file = open_for_read(&self.path)?;
        file.seek(SeekFrom::Start(
            (self.wav.data_start + at * self.wav.block_align) as u64,
        ))?;
        Ok(file)
    }

    /// Reads the next `frames` frames of `file` into `block`.
    fn read(&self, file: &mut File, frames: i64, block: &mut Vec<u8>) -> io::Result<()> {
        block.resize((frames * self.wav.block_align) as usize, 0);
        file.read_exact(block)
    }

    /// Itself at `rate`, in a file of `folder`.
    fn at_rate(self, rate: u32, folder: &Folder) -> io::Result<Source> {
        let fail = |e: String| io::Error::other(e);
        let path = folder.file();
        // Counted as the export's progress, which a quit waits on.
        exports().copy_with(&path, |path| {
            let frames = self.frames as u64;
            let mut resampler =
                BlockResampler::new(self.rate, rate, self.channels, frames).map_err(fail)?;
            let len = frames_after(frames, self.rate, rate) as i64;
            let fmt = float_fmt(self.channels, rate, Coding::F32);
            let mut out = BufWriter::new(File::create(path)?);
            out.write_all(&header(&fmt, len)?)?;
            let mut file = self.at(0)?;
            let (mut block, mut samples, mut made) = (Vec::new(), Vec::new(), Vec::new());
            let mut write = |made: &mut Vec<f64>, bytes: &mut Vec<u8>| {
                bytes.clear();
                for v in made.drain(..) {
                    Coding::F32.write(v, bytes);
                }
                out.write_all(bytes)
            };
            let mut at = 0;
            while at < self.frames {
                let n = BLOCK.min(self.frames - at);
                self.read(&mut file, n, &mut block)?;
                samples.clear();
                samples.extend(
                    block
                        .chunks_exact(self.coding.bytes())
                        .map(|b| self.coding.read(b)),
                );
                resampler.push(&samples, &mut made).map_err(fail)?;
                write(&mut made, &mut block)?;
                at += n;
            }
            resampler.finish(&mut made).map_err(fail)?;
            write(&mut made, &mut block)?;
            out.flush()
        })?;
        Source::open(&path)
    }
}

/// A file that is no audio the app can read (any more).
fn unreadable() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// The `fmt ` chunk of float samples.
fn float_fmt(channels: usize, rate: u32, coding: Coding) -> Vec<u8> {
    let frame = channels * coding.bytes();
    let mut fmt = Vec::with_capacity(16);
    fmt.extend(3u16.to_le_bytes());
    fmt.extend((channels as u16).to_le_bytes());
    fmt.extend(rate.to_le_bytes());
    fmt.extend((rate * frame as u32).to_le_bytes());
    fmt.extend((frame as u16).to_le_bytes());
    fmt.extend((coding.bytes() as u16 * 8).to_le_bytes());
    fmt
}

/// The header of a WAV of `frames` frames. A WAV's sizes are 32 bits: a
/// longer file would have a header that does not cover it.
fn header(fmt: &[u8], frames: i64) -> io::Result<Vec<u8>> {
    let len = frames * fmt_u16(fmt, 12);
    let around = 20 + fmt.len() as i64 + 2;
    if len > i64::from(u32::MAX) - around {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(wav_header(fmt, len))
}

/// The disk of the files made on the way is full, which is not the one the
/// export goes to.
#[derive(Debug, thiserror::Error)]
#[error("no space for the converted audio")]
pub(crate) struct NoRoomToConvert;

/// A folder for the files made on the way, gone with them once dropped.
struct Folder(PathBuf);

impl Folder {
    fn new() -> io::Result<Folder> {
        let path = std::env::temp_dir().join(format!("vocara-export-{}", new_id()));
        Folder::made(fs::create_dir(&path))?;
        Ok(Folder(path))
    }

    /// The outcome of making a file in it, a full disk told from the
    /// export's own.
    fn made<T>(outcome: io::Result<T>) -> io::Result<T> {
        outcome.map_err(|e| match e.kind() {
            kind @ (io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded) => {
                io::Error::new(kind, NoRoomToConvert)
            }
            _ => e,
        })
    }

    fn file(&self) -> String {
        let path = self.0.join(format!("{}.wav", new_id()));
        path.to_string_lossy().into_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The engine's decode of `path` into a WAV at `out`, as an import makes one.
pub(crate) fn transcode(path: &str, out: &str) -> io::Result<()> {
    match crate::engine::punch_wav(path, path, 0, ENGINE_RATE, out) {
        Ok(frames) if frames > 0 => Ok(()),
        _ => Err(unreadable()),
    }
}

/// Writes what a lane of `clips` (in the lane's order, each stacked over the
/// ones before it) plays to `dest`: at the engine's rate, frame for frame
/// what playback stages.
///
/// Fails with [`io::ErrorKind::InvalidData`] where the file of a clip that is
/// heard is no audio it can read, and with [`io::ErrorKind::FileTooLarge`]
/// where the lane is longer than one WAV holds.
pub(crate) fn write_lane(clips: &[LaneClip], dest: &Path, decode: &Transcode) -> io::Result<()> {
    let pieces = pieces(clips);
    let folder = Folder::new()?;
    let mut sources = BTreeMap::new();
    for clip in pieces.iter().map(|p| p.clip) {
        if sources.contains_key(&clip) {
            continue;
        }
        let path = &clips[clip].path;
        let source = match Source::open(path) {
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let wav = folder.file();
                Folder::made(decode(path, &wav))?;
                Source::open(&wav)?
            }
            opened => opened?,
        };
        sources.insert(clip, source);
    }
    let rate = sources
        .values()
        .map(|s| s.rate)
        .max()
        .ok_or_else(unreadable)?;
    let whole = |s: &Source| s.rate != rate || !matches!(s.coding, Coding::I32 | Coding::F64);
    let single = sources.values().all(whole);
    let sources: BTreeMap<usize, Source> = sources
        .into_iter()
        .map(|(clip, s)| match s.rate == rate {
            true => Ok((clip, s)),
            false => Folder::made(s.at_rate(rate, &folder)).map(|s| (clip, s)),
        })
        .collect::<io::Result<_>>()?;

    let first = sources.values().next().ok_or_else(unreadable)?;
    let alike = sources
        .values()
        .all(|s| compatible_for_merge(&first.wav, &s.wav));
    let (fmt, coding, channels) = if alike {
        (first.wav.fmt.clone(), first.coding, first.channels)
    } else {
        // A float holds every integer sample of 24 bits, and of fewer.
        let coding = if single { Coding::F32 } else { Coding::F64 };
        let channels = sources.values().map(|s| s.channels).max().unwrap_or(1);
        (float_fmt(channels, rate, coding), coding, channels)
    };

    let placed = place(&pieces, clips, &sources, i64::from(rate));
    let mut edges: Vec<i64> = placed.iter().flat_map(|p| [p.start, p.end()]).collect();
    edges.sort_unstable();
    edges.dedup();
    let total = edges.last().unwrap_or(&0) - edges.first().unwrap_or(&0);

    let mut out = BufWriter::new(File::create(dest)?);
    out.write_all(&header(&fmt, total)?)?;
    let mut writer = Writer {
        coding,
        channels,
        raw: alike,
        fade: CUT_FADE_FRAMES * i64::from(rate) / i64::from(ENGINE_RATE),
        out: &mut out,
    };
    for edge in edges.windows(2) {
        let heard: Vec<&Placed> = placed
            .iter()
            .filter(|p| (p.start..p.end()).contains(&edge[0]))
            .collect();
        writer.stretch(edge[0], edge[1], &heard)?;
    }
    if total * (coding.bytes() * channels) as i64 % 2 == 1 {
        out.write_all(&[0])?;
    }
    out.flush()
}

/// Lays `pieces` out in frames at `rate`, counted from the first one that
/// has audio. As the engine does: a cut is at the frame of its millisecond, a
/// piece with its clip's own end runs to the end of the file, which can be a
/// part of a millisecond into the next piece or short of it, and one whose
/// file is shorter than the song has it ends with the file.
fn place<'a>(
    pieces: &[LanePiece],
    clips: &[LaneClip],
    sources: &'a BTreeMap<usize, Source>,
    rate: i64,
) -> Vec<Placed<'a>> {
    /// How far apart rounding puts the ends of two halves, each some whole
    /// milliseconds into a file cut more than once.
    const ROUNDED: i64 = 2;
    let has_audio = |p: &&LanePiece| sources[&p.clip].frames > 0;
    let origin = pieces.iter().find(has_audio).map_or(0, |p| p.start_ms);
    let at = |ms: i64| frames_at(ms - origin, rate);
    // The frame each clip's file starts at.
    let mut starts: BTreeMap<usize, i64> = BTreeMap::new();
    // Where the piece before ended, if its clip did: the time and the frame.
    let mut ended = None;
    let mut placed = Vec::new();
    for p in pieces.iter().filter(has_audio) {
        let source = &sources[&p.clip];
        let mut file = at(clips[p.clip].start_ms);
        // At a rate with no whole number of frames in a millisecond, halves
        // that touch are a frame apart or one over by rounding alone.
        if let Some((ms, frame)) = ended.filter(|_| !p.fade_in && rate % 1000 != 0) {
            let by: i64 = frame - file;
            if ms == p.start_ms && by.abs() <= ROUNDED {
                file = frame;
            }
        }
        let file = *starts.entry(p.clip).or_insert(file);
        let start = if p.fade_in { at(p.start_ms) } else { file };
        let end_ms = p.start_ms + p.duration_ms;
        let from = (start - file).clamp(0, source.frames);
        let left = source.frames - from;
        let len = match p.fade_out {
            true => (at(end_ms) - start).clamp(0, left),
            false => left,
        };
        ended = (!p.fade_out).then_some((end_ms, start + len));
        if len > 0 {
            let piece = Piece {
                from,
                len,
                fade_in: p.fade_in,
                fade_out: p.fade_out,
            };
            placed.push(Placed {
                source,
                start,
                piece,
            });
        }
    }
    placed
}

/// A stretch of a clip, from the lane's frame `start`.
struct Placed<'a> {
    source: &'a Source,
    start: i64,
    piece: Piece,
}

impl Placed<'_> {
    fn end(&self) -> i64 {
        self.start + self.piece.len
    }
}

/// A stretch of a clip: `len` frames from its frame `from`, and which of its
/// ends are cuts, which fade.
#[derive(Clone, Copy)]
struct Piece {
    from: i64,
    len: i64,
    fade_in: bool,
    fade_out: bool,
}

impl Piece {
    /// Whether any of its `n` frames from `at` is in a fade of `fade` frames.
    fn fades(self, at: i64, n: i64, fade: i64) -> bool {
        (self.fade_in && at < fade) || (self.fade_out && at + n > self.len - fade)
    }

    /// The gain at its frame `at`, as [`vocara_engine::source::Cut`] has it,
    /// for a fade of `fade` frames.
    fn gain(self, at: i64, fade: i64) -> f64 {
        let fade = fade.min(self.len / 2).max(1) as f32;
        let mut gain = 1.0;
        if self.fade_in {
            gain *= fade_shape((at as f32 + 0.5) / fade);
        }
        if self.fade_out {
            gain *= fade_shape(((self.len - at) as f32 - 0.5) / fade);
        }
        f64::from(gain)
    }
}

/// The lane's samples on their way to the file.
struct Writer<'a> {
    coding: Coding,
    channels: usize,
    /// Whether the clips' samples are stored as the file's are.
    raw: bool,
    /// A cut's fade, in frames.
    fade: i64,
    out: &'a mut BufWriter<File>,
}

impl Writer<'_> {
    /// Writes the lane's frames `from..to`, in which each of `heard` plays all
    /// along: one piece, or none, or the end of one a part of a millisecond
    /// into the next, which add up as they do in playback.
    fn stretch(&mut self, from: i64, to: i64, heard: &[&Placed]) -> io::Result<()> {
        let mut files = heard
            .iter()
            .map(|p| p.source.at(p.piece.from + from - p.start))
            .collect::<io::Result<Vec<File>>>()?;
        let (mut block, mut mixed) = (Vec::new(), Vec::new());
        let mut at = from;
        while at < to {
            let n = BLOCK.min(to - at);
            mixed.clear();
            mixed.resize(n as usize * self.channels, 0.0);
            let mut as_it_is = false;
            for (p, file) in heard.iter().zip(&mut files) {
                p.source.read(file, n, &mut block)?;
                let local = at - p.start;
                let fades = p.piece.fades(local, n, self.fade);
                as_it_is = self.raw && heard.len() == 1 && !fades && p.source.coding.sound(&block);
                if !as_it_is {
                    self.mix(p, local, &block, &mut mixed);
                }
            }
            if !as_it_is {
                block.clear();
                for v in &mixed {
                    self.coding.write(*v, &mut block);
                }
            }
            self.out.write_all(&block)?;
            at += n;
        }
        Ok(())
    }

    /// Adds `block`, the frames of `p` from its frame `local`, to `mixed`, on
    /// the file's channels: a mono one on the first two, any other on as many
    /// as it has.
    fn mix(&self, p: &Placed, local: i64, block: &[u8], mixed: &mut [f64]) {
        let bytes = p.source.coding.bytes();
        let frames = block.chunks_exact(p.source.channels * bytes);
        for (i, (frame, out)) in frames
            .zip(mixed.chunks_exact_mut(self.channels))
            .enumerate()
        {
            let gain = p.piece.gain(local + i as i64, self.fade);
            for (channel, out) in out.iter_mut().enumerate() {
                let from = if p.source.channels == 1 && channel < 2 {
                    0
                } else {
                    channel
                };
                if let Some(b) = frame.get(from * bytes..(from + 1) * bytes) {
                    *out += p.source.coding.read(b) * gain;
                }
            }
        }
    }
}
