//! The offline windowed-sinc converter, fed in blocks: for a file on its way to another file,
//! whose length need not fit in memory. The same kernel as the decode's `resample_sinc` (the
//! device module's), which takes a whole decoded track.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Indexing, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

/// rubato's reference offline-quality parameters (SincFixedInput in its examples):
/// 128-tap sinc, 256x oversampled table, quadratic table interpolation, Blackman2
/// window, cutoff derived from the window/taps by the library.
pub(crate) fn offline_params() -> SincInterpolationParameters {
    SincInterpolationParameters::new(128, WindowFunction::Blackman2)
        .oversampling_factor(256)
        .interpolation(SincInterpolationType::Quadratic)
}

/// How many frames `frames` at `from` become at `to`.
pub fn frames_after(frames: u64, from: u32, to: u32) -> u64 {
    ((frames as f64) * (f64::from(to) / f64::from(from))).round() as u64
}

/// The frames the kernel takes at a time.
const CHUNK: usize = 1024;

/// Converts a stream of interleaved samples from one rate to another. Frame `k` comes out at
/// `round(k * ratio)`, and the whole is [`frames_after`] long: the kernel's delay is cut off
/// the head, and its tail rendered with silence.
pub struct BlockResampler {
    kernel: Async<f64>,
    channels: usize,
    /// Samples not enough for a chunk yet.
    pending: Vec<f64>,
    /// Frames of the kernel's delay still to be dropped.
    skip: usize,
    /// Frames still to come out.
    left: u64,
    chunk_out: Vec<f64>,
}

impl BlockResampler {
    /// A converter for `frames` frames of `channels` channels at `from`, into `to`.
    pub fn new(from: u32, to: u32, channels: usize, frames: u64) -> Result<Self, String> {
        let ratio = f64::from(to) / f64::from(from);
        let kernel = Async::<f64>::new_sinc(
            ratio,
            1.0,
            &offline_params(),
            CHUNK,
            channels,
            FixedAsync::Input,
        )
        .map_err(|e| format!("resampler construction: {e}"))?;
        Ok(BlockResampler {
            skip: kernel.output_delay(),
            chunk_out: vec![0.0; kernel.output_frames_max() * channels],
            kernel,
            channels,
            pending: Vec::new(),
            left: frames_after(frames, from, to),
        })
    }

    /// Takes the next interleaved samples (whole frames) and appends what they complete to
    /// `out`.
    pub fn push(&mut self, samples: &[f64], out: &mut Vec<f64>) -> Result<(), String> {
        self.pending.extend_from_slice(samples);
        let mut taken = 0;
        loop {
            let need = self.kernel.input_frames_next() * self.channels;
            if self.pending.len() - taken < need {
                break;
            }
            self.chunk(taken..taken + need, None, out)?;
            taken += need;
        }
        self.pending.drain(..taken);
        Ok(())
    }

    /// The stream has ended: appends the rest of it to `out`.
    pub fn finish(mut self, out: &mut Vec<f64>) -> Result<(), String> {
        let mut partial = self.pending.len() / self.channels;
        while self.left > 0 {
            let before = (self.skip, self.left);
            self.chunk(0..partial * self.channels, Some(partial), out)?;
            if (self.skip, self.left) == before {
                return Err("resample flush made no progress".to_string());
            }
            // Silence from here on, until the tail has come out.
            partial = 0;
        }
        Ok(())
    }

    /// Runs one chunk of `pending` through the kernel, `partial` of whose frames are there.
    fn chunk(
        &mut self,
        range: std::ops::Range<usize>,
        partial: Option<usize>,
        out: &mut Vec<f64>,
    ) -> Result<(), String> {
        let channels = self.channels;
        let samples = &self.pending[range];
        let input = InterleavedSlice::new(samples, channels, samples.len() / channels)
            .map_err(|e| format!("resample input adapter: {e}"))?;
        let room = self.chunk_out.len() / channels;
        let mut sink = InterleavedSlice::new_mut(&mut self.chunk_out, channels, room)
            .map_err(|e| format!("resample output adapter: {e}"))?;
        let indexing = Indexing {
            input_offset: 0,
            output_offset: 0,
            partial_len: partial,
            active_channels_mask: None,
        };
        let (_, made) = self
            .kernel
            .process_into_buffer(&input, &mut sink, Some(&indexing))
            .map_err(|e| format!("resample: {e}"))?;
        let from = self.skip.min(made);
        self.skip -= from;
        let given = usize::try_from(self.left).map_or(made - from, |left| left.min(made - from));
        self.left -= given as u64;
        out.extend(
            self.chunk_out[from * channels..(from + given) * channels]
                .iter()
                // As `resample_sinc`: samples of a corrupt file overflow in the kernel.
                .map(|v| if v.is_finite() { *v } else { 0.0 }),
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `samples` (of `channels`) from `from` to `to`, handed over `block` samples at a time.
    fn convert(samples: &[f64], channels: usize, from: u32, to: u32, block: usize) -> Vec<f64> {
        let frames = (samples.len() / channels) as u64;
        let mut converter = BlockResampler::new(from, to, channels, frames).expect("a converter");
        let mut out = Vec::new();
        for part in samples.chunks(block) {
            converter.push(part, &mut out).expect("a block");
        }
        converter.finish(&mut out).expect("the tail");
        out
    }

    #[test]
    fn every_length_comes_out_as_long_as_the_ratio_makes_it() {
        for (from, to) in [(44_100, 48_000), (48_000, 44_100), (8_000, 96_000)] {
            for frames in [1usize, 500, 1024, 1025, 5_000] {
                let out = convert(&vec![0.25; frames], 1, from, to, 700);
                let expected = (frames as f64 * f64::from(to) / f64::from(from)).round() as usize;
                assert_eq!(out.len(), expected, "{frames} frames, {from} to {to}");
            }
        }
    }

    #[test]
    fn a_frame_comes_out_where_the_ratio_puts_it_on_its_own_channel() {
        let ratio = 48_000.0 / 44_100.0;
        for frame in [0usize, 1_000, 4_999] {
            let mut samples = vec![0.0; 5_000 * 2];
            samples[frame * 2 + 1] = 1.0;
            let out = convert(&samples, 2, 44_100, 48_000, 2 * 333);
            let peak = (0..out.len() / 2)
                .max_by(|a, b| out[a * 2 + 1].abs().total_cmp(&out[b * 2 + 1].abs()))
                .expect("frames");
            let expected = (frame as f64 * ratio).round();
            assert!((peak as f64 - expected).abs() <= 1.0, "{frame} at {peak}");
            assert!(
                out.iter().step_by(2).all(|v| *v == 0.0),
                "the other channel"
            );
        }
    }

    #[test]
    fn the_blocks_it_comes_in_change_nothing() {
        let samples: Vec<f64> = (0..10_000)
            .map(|i| (std::f64::consts::TAU * 1_000.0 * f64::from(i) / 44_100.0).sin())
            .collect();
        let whole = convert(&samples, 1, 44_100, 48_000, samples.len());
        assert_eq!(whole, convert(&samples, 1, 44_100, 48_000, 7));
        // Past the ends, where the tone starts and stops at once.
        let inside = &whole[500..whole.len() - 500];
        let peak = inside.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        assert!((peak - 1.0).abs() < 0.02, "at its level: {peak}");
    }
}
