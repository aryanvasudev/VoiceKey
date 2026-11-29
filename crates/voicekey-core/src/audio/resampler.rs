//! High-quality audio resampling using `rubato`.

use crate::error::CoreError;
use rubato::{FftFixedInOut, Resampler};

/// Audio resampler converting variable sample rate mono audio into standard 16,000 Hz PCM for Whisper.
pub struct AudioResampler {
    source_rate: u32,
    target_rate: u32,
    chunk_size: usize,
}

impl AudioResampler {
    /// Create a new resampler from `source_rate` to `target_rate`.
    ///
    /// Whisper strictly requires 16,000 Hz.
    pub fn new(source_rate: u32, target_rate: u32) -> Result<Self, CoreError> {
        if source_rate == 0 || target_rate == 0 {
            return Err(CoreError::Resample("Sample rates must be positive".into()));
        }

        // Standard chunk size of 1024 frames for FFT resampler
        let chunk_size = 1024;
        Ok(Self {
            source_rate,
            target_rate,
            chunk_size,
        })
    }

    /// Resample mono audio samples from `source_rate` to `target_rate`.
    ///
    /// If `source_rate == target_rate`, returns a copy of `input`.
    pub fn resample(&self, input: &[f32]) -> Result<Vec<f32>, CoreError> {
        if input.is_empty() {
            return Ok(Vec::new());
        }

        if self.source_rate == self.target_rate {
            return Ok(input.to_vec());
        }

        let ratio = self.target_rate as f64 / self.source_rate as f64;
        let expected_out = ((input.len() as f64) * ratio).round() as usize;
        if expected_out == 0 {
            return Ok(Vec::new());
        }

        let mut resampler = FftFixedInOut::<f32>::new(
            self.source_rate as usize,
            self.target_rate as usize,
            self.chunk_size,
            1, // mono
        )
        .map_err(|e| {
            CoreError::Resample(format!("Failed to initialize rubato FFT resampler: {e}"))
        })?;

        let delay = resampler.output_delay();
        let needed_raw_out = delay.saturating_add(expected_out);
        let mut raw_out = Vec::with_capacity(needed_raw_out + self.chunk_size);
        let chunk_in_len = resampler.input_frames_next();

        // Process chunk by chunk without extra per-chunk Vec allocation.
        let mut pos = 0;
        while pos + chunk_in_len <= input.len() {
            let chunk = [&input[pos..pos + chunk_in_len]];
            let out_chunks = resampler
                .process(&chunk, None)
                .map_err(|e| CoreError::Resample(format!("Rubato resampling error: {e}")))?;
            if let Some(first_channel) = out_chunks.first() {
                raw_out.extend_from_slice(first_channel);
            }
            pos += chunk_in_len;
        }

        // Process remaining tail samples with zero-padding.
        if pos < input.len() {
            let remaining = &input[pos..];
            let mut padded = vec![0.0f32; chunk_in_len];
            padded[..remaining.len()].copy_from_slice(remaining);
            let chunk = [padded.as_slice()];
            let out_chunks = resampler
                .process(&chunk, None)
                .map_err(|e| CoreError::Resample(format!("Rubato tail error: {e}")))?;
            if let Some(first_channel) = out_chunks.first() {
                raw_out.extend_from_slice(first_channel);
            }
        }

        // Flush filter latency and tail frames with zero chunks.
        let zeros = vec![0.0f32; chunk_in_len];
        let mut flush_iters = 0usize;
        while raw_out.len() < needed_raw_out && flush_iters < 32 {
            let chunk = [zeros.as_slice()];
            let out_chunks = resampler
                .process(&chunk, None)
                .map_err(|e| CoreError::Resample(format!("Rubato flush error: {e}")))?;
            if let Some(first_channel) = out_chunks.first() {
                if first_channel.is_empty() {
                    break;
                }
                raw_out.extend_from_slice(first_channel);
            } else {
                break;
            }
            flush_iters += 1;
        }

        let start = delay.min(raw_out.len());
        let end = delay.saturating_add(expected_out).min(raw_out.len());
        Ok(raw_out[start..end].to_vec())
    }

    pub fn source_rate(&self) -> u32 {
        self.source_rate
    }

    pub fn target_rate(&self) -> u32 {
        self.target_rate
    }
}

/// Stateful incremental resampler for real-time audio streaming chunks.
pub struct StreamingResampler {
    source_rate: u32,
    target_rate: u32,
    resampler: Option<FftFixedInOut<f32>>,
    pending_in: Vec<f32>,
    chunk_in_len: usize,
    delay_remaining: usize,
    total_in_samples: usize,
    total_emitted_out: usize,
}

impl StreamingResampler {
    /// Create a stateful streaming resampler from `source_rate` to `target_rate`.
    pub fn new(source_rate: u32, target_rate: u32) -> Result<Self, CoreError> {
        if source_rate == 0 || target_rate == 0 {
            return Err(CoreError::Resample("Sample rates must be positive".into()));
        }

        if source_rate == target_rate {
            return Ok(Self {
                source_rate,
                target_rate,
                resampler: None,
                pending_in: Vec::new(),
                chunk_in_len: 0,
                delay_remaining: 0,
                total_in_samples: 0,
                total_emitted_out: 0,
            });
        }

        let resampler = FftFixedInOut::<f32>::new(
            source_rate as usize,
            target_rate as usize,
            1024,
            1, // mono
        )
        .map_err(|e| CoreError::Resample(format!("Failed to create streaming resampler: {e}")))?;

        let chunk_in_len = resampler.input_frames_next();
        let delay_remaining = resampler.output_delay();

        Ok(Self {
            source_rate,
            target_rate,
            resampler: Some(resampler),
            pending_in: Vec::with_capacity(chunk_in_len * 2),
            chunk_in_len,
            delay_remaining,
            total_in_samples: 0,
            total_emitted_out: 0,
        })
    }

    /// Push mono samples at `source_rate` and return newly resampled `target_rate` frames.
    pub fn process_chunk(&mut self, input: &[f32]) -> Result<Vec<f32>, CoreError> {
        if input.is_empty() {
            return Ok(Vec::new());
        }

        if self.source_rate == self.target_rate {
            self.total_in_samples += input.len();
            self.total_emitted_out += input.len();
            return Ok(input.to_vec());
        }

        self.total_in_samples += input.len();
        self.pending_in.extend_from_slice(input);

        let resampler = self
            .resampler
            .as_mut()
            .ok_or_else(|| CoreError::Resample("Streaming resampler missing inner state".into()))?;

        let mut output = Vec::new();
        while self.pending_in.len() >= self.chunk_in_len {
            let chunk = [&self.pending_in[..self.chunk_in_len]];
            let out_chunks = resampler
                .process(&chunk, None)
                .map_err(|e| CoreError::Resample(format!("Streaming resample error: {e}")))?;
            self.pending_in.drain(..self.chunk_in_len);

            if let Some(first) = out_chunks.first() {
                let skip = self.delay_remaining.min(first.len());
                self.delay_remaining -= skip;
                let usable = &first[skip..];
                output.extend_from_slice(usable);
                self.total_emitted_out += usable.len();
            }
        }

        Ok(output)
    }

    /// Flush remaining buffered samples at the end of a recording stream.
    pub fn finish(&mut self) -> Result<Vec<f32>, CoreError> {
        if self.source_rate == self.target_rate {
            self.pending_in.clear();
            return Ok(Vec::new());
        }

        let ratio = self.target_rate as f64 / self.source_rate as f64;
        let expected_total_out = ((self.total_in_samples as f64) * ratio).round() as usize;
        if expected_total_out <= self.total_emitted_out && self.pending_in.is_empty() {
            return Ok(Vec::new());
        }

        let resampler = self
            .resampler
            .as_mut()
            .ok_or_else(|| CoreError::Resample("Streaming resampler missing inner state".into()))?;

        let mut output = Vec::new();
        if !self.pending_in.is_empty() {
            let mut padded = vec![0.0f32; self.chunk_in_len];
            padded[..self.pending_in.len()].copy_from_slice(&self.pending_in);
            self.pending_in.clear();
            let chunk = [padded.as_slice()];
            let out_chunks = resampler
                .process(&chunk, None)
                .map_err(|e| CoreError::Resample(format!("Streaming flush error: {e}")))?;
            if let Some(first) = out_chunks.first() {
                let skip = self.delay_remaining.min(first.len());
                self.delay_remaining -= skip;
                output.extend_from_slice(&first[skip..]);
            }
        }

        let zeros = vec![0.0f32; self.chunk_in_len];
        let needed_more = expected_total_out.saturating_sub(self.total_emitted_out);
        let mut flush_iters = 0usize;
        while output.len() < needed_more && flush_iters < 32 {
            let chunk = [zeros.as_slice()];
            let out_chunks = resampler
                .process(&chunk, None)
                .map_err(|e| CoreError::Resample(format!("Streaming tail flush error: {e}")))?;
            if let Some(first) = out_chunks.first() {
                if first.is_empty() {
                    break;
                }
                let skip = self.delay_remaining.min(first.len());
                self.delay_remaining -= skip;
                output.extend_from_slice(&first[skip..]);
            } else {
                break;
            }
            flush_iters += 1;
        }

        output.truncate(needed_more);
        self.total_emitted_out += output.len();
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_same_rate_passthrough() {
        let resampler = AudioResampler::new(16000, 16000).unwrap();
        let input = vec![0.1, 0.2, 0.3];
        let out = resampler.resample(&input).unwrap();
        assert_eq!(out, input);
    }

    #[test]
    fn test_empty_resample() {
        let resampler = AudioResampler::new(48000, 16000).unwrap();
        let out = resampler.resample(&[]).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn test_48k_to_16k_resample_ratio() {
        // 48000 -> 16000 is a 3:1 downsample ratio
        let resampler = AudioResampler::new(48000, 16000).unwrap();
        // 1 second of 48000 Hz sine wave
        let samples_in: Vec<f32> = (0..48000)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 48000.0).sin())
            .collect();

        let out = resampler.resample(&samples_in).unwrap();
        assert_eq!(out.len(), 16000);
    }

    #[test]
    fn test_44k1_to_16k_resample_ratio() {
        // Standard CD rate 44.1kHz -> 16kHz
        let resampler = AudioResampler::new(44100, 16000).unwrap();
        let samples_in: Vec<f32> = (0..44100)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 44100.0).sin())
            .collect();

        let out = resampler.resample(&samples_in).unwrap();
        assert_eq!(out.len(), 16000);
    }

    #[test]
    fn test_short_input_48k_to_16k_trims_delay() {
        let resampler = AudioResampler::new(48000, 16000).unwrap();
        // 300 samples at 48kHz (~6.25ms) -> 100 samples at 16kHz
        let samples_in = vec![0.25f32; 300];
        let out = resampler.resample(&samples_in).unwrap();
        assert_eq!(out.len(), 100);
        // Group delay trimmed: middle samples track DC value instead of leading zeros.
        assert!(out[50] > 0.15, "Expected trimmed delay, got {}", out[50]);
    }

    #[test]
    fn test_streaming_resampler_incremental_and_flush() {
        let mut streaming = StreamingResampler::new(48000, 16000).unwrap();
        let samples_in: Vec<f32> = (0..24000)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 48000.0).sin())
            .collect();
        let mut total = Vec::new();
        for chunk in samples_in.chunks(480) {
            total.extend(streaming.process_chunk(chunk).unwrap());
        }
        total.extend(streaming.finish().unwrap());
        assert_eq!(total.len(), 8000);
    }
}
