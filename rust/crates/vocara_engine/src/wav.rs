//! Minimal WAV writers: a streaming [`WavStream`] (32-bit IEEE float — the recording format)
//! for live takes, plus one-shot f32/i16 writers for punch-in splices and the offline render
//! harness. The streaming header sizes are patched in place periodically while recording and
//! stamped exactly on finalize.
//!
//! # Why recordings are 32-bit float
//!
//! Industry practice for capture is "nothing baked in": with float samples the record gain is a
//! pure scale factor and levels past 0 dBFS are stored losslessly instead of being clipped or
//! soft-limited into the file (a tanh ceiling used to live in the capture path — irreversible
//! harmonic distortion on every loud note). Playback is protected by the master bus's safety
//! limiter, so an over-unity take tames at the speaker, not in the stored audio. The analyses
//! also read the undistorted waveform. Legacy 16-bit takes keep decoding everywhere (symphonia
//! and the Dart readers accept both).

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use crate::sample::ENGINE_SR;

/// WAVE format tags.
const FMT_PCM: u16 = 1;
const FMT_IEEE_FLOAT: u16 = 3;

/// Bytes per stored sample in the streaming (f32) format.
pub const F32_BYTES: u64 = 4;

/// The canonical header's length (see [`write_header`]).
pub const HEADER_BYTES: u64 = 44;

/// The most samples of `bytes_per_sample` bytes a canonical RIFF/WAVE header can
/// ADDRESS: the `data` size and the 36-byte-larger RIFF size are both u32, and a
/// sample must not straddle that boundary. Appending past it does not fail — it
/// produces a file whose header stops covering its own tail, invisible to every
/// reader — so the writers here refuse instead.
///
/// RF64 is the format's own answer and is deliberately not taken: the 44-byte
/// canonical layout is a READ-side contract (`feed::WavTrackReader::open` and
/// the Dart `probeWav` both require a 16-byte `fmt ` immediately followed by
/// `data`), so a `ds64`/`JUNK` chunk would drop every take out of the
/// disk-streaming path to fix a case no singer reaches.
const fn max_addressable_samples(bytes_per_sample: u64) -> u64 {
    (u32::MAX as u64 - 36) / bytes_per_sample
}

/// Sample ceiling for the 32-bit float take format: 1_073_741_814 samples, i.e.
/// about 6 h 12 min of the mono 48 kHz recording format (a 4.0 GiB file).
pub const MAX_F32_SAMPLES: u64 = max_addressable_samples(F32_BYTES);

/// Sample ceiling for the 16-bit PCM writer (the offline render harness).
const MAX_I16_SAMPLES: u64 = max_addressable_samples(2);

/// Write a canonical 44-byte WAV header (16-byte `fmt ` immediately followed by `data`).
/// `data_bytes` may be a placeholder (patched on finalize). The same canonical layout is used
/// for both PCM16 and float32 — readers that require a `fact` chunk for non-PCM are not among
/// our consumers (symphonia, CoreAudio, ffmpeg and the in-app Dart parsers all accept this).
fn write_header<W: Write>(
    w: &mut W,
    format: u16,
    bits: u16,
    channels: u16,
    sample_rate: u32,
    data_bytes: u32,
) -> io::Result<()> {
    let block_align = channels * bits / 8;
    let byte_rate = sample_rate * block_align as u32;
    w.write_all(b"RIFF")?;
    w.write_all(&(36 + data_bytes).to_le_bytes())?;
    w.write_all(b"WAVE")?;
    w.write_all(b"fmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&format.to_le_bytes())?;
    w.write_all(&channels.to_le_bytes())?;
    w.write_all(&sample_rate.to_le_bytes())?;
    w.write_all(&byte_rate.to_le_bytes())?;
    w.write_all(&block_align.to_le_bytes())?;
    w.write_all(&bits.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_bytes.to_le_bytes())?;
    Ok(())
}

/// The header of a file the recorder wrote, once it covers the `samples` in it: the recorder
/// has the one layout (mono 32-bit float at [`ENGINE_SR`], in every release that names or places
/// its files as this one does), so its sizes are all that a take's header can have wrong. `None`
/// past what a header can address, which the recorder never writes.
pub fn recording_header(samples: u64) -> Option<[u8; HEADER_BYTES as usize]> {
    let data_bytes = u32::try_from(samples.checked_mul(F32_BYTES)?).ok()?;
    let mut header = [0; HEADER_BYTES as usize];
    let mut at = &mut header[..];
    let rate = ENGINE_SR as u32;
    (samples <= MAX_F32_SAMPLES).then_some(())?;
    write_header(&mut at, FMT_IEEE_FLOAT, 32, 1, rate, data_bytes).ok()?;
    Some(header)
}

/// A streaming 32-bit float WAV writer: writes a placeholder header on `create`, appends
/// samples incrementally, patches the RIFF + data sizes IN PLACE about once per second of audio
/// (see [`WavStream::sync_header_if_due`]), and stamps the exact final sizes on `finalize`.
/// Used by the recording writer thread (never the audio thread).
///
/// The periodic patch is what makes a TRUE hard kill (force quit / crash / `kill -9`, where no
/// finalize ever runs) survivable: the file on disk is a valid WAV covering everything written
/// up to the last patch, so the boot-time staging sweep can recover the take instead of finding
/// a header that still claims zero data bytes.
/// Test-only deterministic disk-fault injection: a [`create`](WavStream::create) path whose
/// file name contains this marker opens normally, fails its FIRST data write with an IO error,
/// and succeeds afterwards — standing in for a disk that fills mid-take, which a hermetic test
/// cannot produce through real IO. Keyed by path (not a global) so parallel tests writing
/// ordinary WAVs are untouched.
#[cfg(test)]
pub(crate) const TEST_FAIL_FIRST_WRITE: &str = "vocara-fail-first-write";

pub struct WavStream {
    w: BufWriter<File>,
    /// Mono sample count. u64 so a multi-hour recording never overflows (a u32 wrapped at
    /// ~12.4 h of float samples, corrupting the patched header sizes).
    samples: u64,
    /// Samples per second, kept to derive the ~1 s periodic header-patch cadence.
    sample_rate: u32,
    /// Value of [`samples`] at the last in-place header patch (0 = header still says empty).
    patched_at: u64,
    /// A header patch failed and the append cursor could not be put back after the data (see
    /// [`sync_header`](Self::sync_header)): no sample is written until it is.
    cursor_lost: bool,
    /// See [`TEST_FAIL_FIRST_WRITE`].
    #[cfg(test)]
    fail_next_write: bool,
    /// Test-only: fail the next header patch between its two size writes.
    #[cfg(test)]
    fail_header_patch: bool,
    /// Test-only: the disk takes no more samples.
    #[cfg(test)]
    disk_full: bool,
}

impl WavStream {
    pub fn create<P: AsRef<Path>>(path: P, channels: u16, sample_rate: u32) -> io::Result<Self> {
        #[cfg(test)]
        let inject = path
            .as_ref()
            .to_string_lossy()
            .contains(TEST_FAIL_FIRST_WRITE);
        #[cfg_attr(not(test), allow(unused_mut))]
        let mut s = Self::from_file(File::create(path)?, channels, sample_rate)?;
        #[cfg(test)]
        {
            s.fail_next_write = inject;
        }
        Ok(s)
    }

    /// Like [`create`], but O_EXCL: fails when the path already exists and
    /// never follows a pre-placed symlink. The transactional temp-file writers
    /// use this — a symlink planted at a predictable temp name once redirected
    /// the create onto the splice's own INPUT, truncating it to a 44-byte
    /// header before it was read.
    pub fn create_new<P: AsRef<Path>>(
        path: P,
        channels: u16,
        sample_rate: u32,
    ) -> io::Result<Self> {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        Self::from_file(f, channels, sample_rate)
    }

    fn from_file(f: File, channels: u16, sample_rate: u32) -> io::Result<Self> {
        let mut w = BufWriter::new(f);
        write_header(&mut w, FMT_IEEE_FLOAT, 32, channels, sample_rate, 0)?;
        // Hand the placeholder header to the OS right away: from creation on, the file
        // parses as a (so far empty) WAV even if the process is hard-killed before the
        // first periodic patch — never a 0-byte or headerless file.
        w.flush()?;
        Ok(WavStream {
            w,
            samples: 0,
            sample_rate,
            patched_at: 0,
            cursor_lost: false,
            #[cfg(test)]
            fail_next_write: false,
            #[cfg(test)]
            fail_header_patch: false,
            #[cfg(test)]
            disk_full: false,
        })
    }

    /// Append one f32 sample as 32-bit float. NOT clamped: float storage keeps levels past
    /// 0 dBFS losslessly (the whole point of the format). Non-finite values are stored as 0 so
    /// one bad sample can never poison downstream decoders/analyses.
    ///
    /// `Ok(false)` means the stream already holds every sample a canonical header can address
    /// ([`MAX_F32_SAMPLES`]) and the sample was NOT stored: a payload the RIFF/`data` sizes
    /// cannot describe is unreachable for every reader, so a short honest file beats a long
    /// unreadable one. Distinct from `Err`, which means the DISK failed — a refusal leaves the
    /// file valid and complete, and callers must not treat it as damage.
    #[inline]
    pub fn write_sample(&mut self, s: f32) -> io::Result<bool> {
        #[cfg(test)]
        if self.fail_next_write {
            self.fail_next_write = false;
            return Err(io::Error::other("injected disk-full write failure"));
        }
        if self.cursor_lost {
            return Err(io::Error::other("the WAV append position was lost"));
        }
        if self.samples >= MAX_F32_SAMPLES {
            return Ok(false);
        }
        let v = if s.is_finite() { s } else { 0.0 };
        self.w.write_all(&v.to_le_bytes())?;
        self.samples += 1;
        Ok(true)
    }

    /// The (riff_size, data_size) header fields covering `samples` float samples.
    /// 4 bytes per sample. [`write_sample`](Self::write_sample) refuses past
    /// [`MAX_F32_SAMPLES`], so both fields describe the payload EXACTLY on every reachable
    /// input; the `min` is a last-resort backstop that keeps a field inside its type instead
    /// of letting an `as u32` truncation publish a size describing neither the payload nor a
    /// whole number of samples.
    fn header_sizes(samples: u64) -> (u32, u32) {
        let data_bytes = samples.saturating_mul(F32_BYTES);
        let data_size = data_bytes.min(u32::MAX as u64) as u32;
        let riff_size = (36u64 + data_bytes).min(u32::MAX as u64) as u32;
        (riff_size, data_size)
    }

    /// Patch the RIFF + data chunk sizes in place to cover every sample written so far, then
    /// return the write cursor to the end of the data chunk. `BufWriter`'s `Seek` impl flushes
    /// the buffered samples before moving the cursor, so the patched sizes never claim bytes
    /// that were not actually handed to the OS. No fsync: the target failure is a killed
    /// PROCESS (the page cache survives it), not power loss, so an fsync per patch would cost
    /// latency for nothing.
    ///
    /// The cursor goes back after a FAILED patch too. One that failed between its seeks (a
    /// transient EIO, or ENOSPC on a copy-on-write overwrite) left it inside the header, and the
    /// next drain flushed its samples over "WAVEfmt " and the format fields: the take no longer
    /// parsed, while every later patch and the finalize reported success. Patch bytes still
    /// buffered land where they belong on the way (`BufWriter` flushes before it seeks); if
    /// even that fails, [`write_sample`](Self::write_sample) refuses until a later patch puts
    /// the cursor back.
    fn sync_header(&mut self) -> io::Result<()> {
        let patched = self.patch_sizes();
        // Back to the end of the 44-byte header + data payload for the next append.
        let end = 44 + self.samples.saturating_mul(F32_BYTES);
        if let Err(e) = self.w.seek(SeekFrom::Start(end)) {
            self.cursor_lost = true;
            return Err(e);
        }
        self.cursor_lost = false;
        patched?;
        self.patched_at = self.samples;
        Ok(())
    }

    /// Writes the RIFF and data sizes for [`samples`](Self::samples), leaving the cursor
    /// wherever the last step left it.
    fn patch_sizes(&mut self) -> io::Result<()> {
        let (riff_size, data_size) = Self::header_sizes(self.samples);
        self.w.seek(SeekFrom::Start(4))?;
        self.w.write_all(&riff_size.to_le_bytes())?;
        #[cfg(test)]
        if std::mem::take(&mut self.fail_header_patch) {
            return Err(io::Error::other("injected header-patch failure"));
        }
        self.w.seek(SeekFrom::Start(40))?;
        self.w.write_all(&data_size.to_le_bytes())
    }

    /// Patch the header in place (see [`sync_header`](Self::sync_header)) once at least ~1 s of
    /// audio accumulated since the last patch; a cheap counter compare otherwise. Called by the
    /// recording writer thread after each drain batch — never the RT callback — so a TRUE hard
    /// kill (force quit / crash / `kill -9`, where `finalize` never runs) still leaves a valid
    /// WAV covering the take up to the last patch (boot recovery covers the rest, see
    /// [`recording_header`]). `finalize` keeps stamping the exact final sizes on every graceful
    /// path.
    pub fn sync_header_if_due(&mut self) -> io::Result<()> {
        if self.cursor_lost || self.samples - self.patched_at >= u64::from(self.sample_rate.max(1))
        {
            self.sync_header()?;
        }
        Ok(())
    }

    /// Flush + patch the exact final header sizes and close the file.
    ///
    /// Samples the disk did not take (it is full) fail this, but the sizes then still cover
    /// every sample it did take: the periodic patch flushes first too, so none succeeded since
    /// the disk filled, and the take ended up to a second before its audio does.
    pub fn finalize(mut self) -> io::Result<()> {
        let flushed = self.flush_samples();
        let (mut f, _) = self.w.into_parts();
        let mut samples = self.samples;
        if flushed.is_err() {
            samples = samples.min(f.metadata()?.len().saturating_sub(44) / F32_BYTES);
        }
        let (riff_size, data_size) = Self::header_sizes(samples);
        f.seek(SeekFrom::Start(4))?;
        f.write_all(&riff_size.to_le_bytes())?;
        f.seek(SeekFrom::Start(40))?;
        f.write_all(&data_size.to_le_bytes())?;
        flushed
    }

    /// Hands the buffered samples to the OS.
    fn flush_samples(&mut self) -> io::Result<()> {
        #[cfg(test)]
        if self.disk_full {
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.w.flush()
    }
}

/// Write interleaved f32 `samples` as a 32-bit float WAV (the recording/take format).
/// Non-finite samples are stored as 0; everything else verbatim (no clamp).
pub fn write_wav_f32<P: AsRef<Path>>(
    path: P,
    samples: &[f32],
    channels: u16,
    sample_rate: u32,
) -> io::Result<()> {
    if samples.len() as u64 > MAX_F32_SAMPLES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "payload exceeds what a canonical RIFF header can address",
        ));
    }
    let mut w = BufWriter::new(File::create(path)?);
    // Exact: the guard above already refused anything a u32 could not hold.
    let data_bytes = (samples.len() as u64) * F32_BYTES;
    write_header(
        &mut w,
        FMT_IEEE_FLOAT,
        32,
        channels,
        sample_rate,
        data_bytes as u32,
    )?;
    for &s in samples {
        let v = if s.is_finite() { s } else { 0.0 };
        w.write_all(&v.to_le_bytes())?;
    }
    w.flush()
}

/// Write interleaved f32 `samples` (range ~[-1, 1]) as a 16-bit PCM WAV. Kept for the offline
/// render harness / golden fixtures, where a compact universally-readable file is the point.
pub fn write_wav_i16<P: AsRef<Path>>(
    path: P,
    samples: &[f32],
    channels: u16,
    sample_rate: u32,
) -> io::Result<()> {
    if samples.len() as u64 > MAX_I16_SAMPLES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "payload exceeds what a canonical RIFF header can address",
        ));
    }
    let mut w = BufWriter::new(File::create(path)?);
    let data_bytes = ((samples.len() as u64) * 2) as u32;
    write_header(&mut w, FMT_PCM, 16, channels, sample_rate, data_bytes)?;
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        w.write_all(&v.to_le_bytes())?;
    }
    w.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_new_refuses_a_pre_placed_symlink_and_leaves_its_target_intact() {
        // The transactional temp writers rely on this: a symlink planted at a
        // predictable temp name once redirected the create onto the splice's
        // own input, truncating a real take to a 44-byte header before it was
        // read. O_EXCL fails on ANY existing entry, symlink included, without
        // following it.
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let target = dir.join(format!("vocara_wav_symlink_target_{pid}.wav"));
        let link = dir.join(format!("vocara_wav_symlink_link_{pid}.tmp"));
        let _ = std::fs::remove_file(&target);
        let _ = std::fs::remove_file(&link);
        write_wav_f32(&target, &[0.1; 96], 2, 48_000).unwrap();
        let before = std::fs::metadata(&target).unwrap().len();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(
            WavStream::create_new(&link, 2, 48_000).is_err(),
            "create_new must refuse a pre-existing (symlink) entry"
        );
        assert_eq!(
            std::fs::metadata(&target).unwrap().len(),
            before,
            "the symlink's target must be byte-identical after the refusal"
        );

        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_file(&target);
    }

    #[test]
    fn a_failed_header_patch_does_not_let_samples_overwrite_the_header() {
        // The patch failed after its RIFF size was buffered and before its next seek: the
        // cursor stayed at offset 4, and the next drain wrote the size plus its samples over
        // the header. The take no longer parsed, though the next patch and the finalize both
        // returned Ok.
        let path = std::env::temp_dir().join(format!(
            "vocara_wav_failed_patch_{}.wav",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut w = WavStream::create(&path, 1, 48_000).unwrap();
        for i in 0..48_000 {
            w.write_sample(0.25 + i as f32 * 1e-6).unwrap();
        }
        w.fail_header_patch = true;
        assert!(w.sync_header_if_due().is_err());
        // The writer thread marks the take damaged and keeps draining (~5 ms batches).
        for i in 0..240 {
            w.write_sample(-0.5 - i as f32 * 1e-6).unwrap();
        }
        w.sync_header_if_due().unwrap();
        for i in 0..48_000 {
            w.write_sample(-0.75 - i as f32 * 1e-6).unwrap();
        }
        w.finalize().unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        let n = 48_000 + 240 + 48_000;
        assert_eq!(bytes.len(), 44 + n * 4);
        let sample =
            |i: usize| f32::from_le_bytes(bytes[44 + i * 4..48 + i * 4].try_into().unwrap());
        assert_eq!(sample(0), 0.25);
        assert_eq!(sample(48_000), -0.5);
        assert_eq!(sample(n - 1), -0.75 - 47_999.0 * 1e-6);
        let data_size = u32::from_le_bytes(bytes[40..44].try_into().unwrap());
        assert_eq!(data_size as usize, n * 4);
    }

    #[test]
    fn a_take_the_disk_filled_up_under_keeps_all_that_reached_it() {
        // The last patch covered one second; the finalize gave up on the header with the
        // samples it could not flush, so the half second written since was cut off.
        let path =
            std::env::temp_dir().join(format!("vocara_wav_disk_full_{}.wav", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut w = WavStream::create(&path, 1, 48_000).unwrap();
        for i in 0..72_000 {
            w.write_sample(i as f32).unwrap();
            w.sync_header_if_due().unwrap();
        }
        w.disk_full = true;
        assert!(w.finalize().is_err(), "the take is damaged all the same");

        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let u32_at = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap()) as usize;
        let on_disk = (bytes.len() - 44) / 4;
        assert!((60_000..72_000).contains(&on_disk), "{on_disk} samples");
        assert_eq!(u32_at(40), on_disk * 4);
        assert_eq!(u32_at(4), 36 + on_disk * 4);
        let last = f32::from_le_bytes(bytes[40 + on_disk * 4..].try_into().unwrap());
        assert_eq!(last, (on_disk - 1) as f32);
    }
}
