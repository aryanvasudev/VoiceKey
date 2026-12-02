//! Audio feedback sound cues for recording start, stop, paste, and errors.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundCue {
    Start,
    Stop,
    Complete,
    Error,
}

/// Play an audible cue asynchronously without blocking the caller.
pub fn play_sound_cue(cue: SoundCue) {
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = cue;
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    std::thread::spawn(move || {
        #[cfg(target_os = "linux")]
        {
            let name = match cue {
                SoundCue::Start => "audio-volume-change",
                SoundCue::Stop => "message",
                SoundCue::Complete => "complete",
                SoundCue::Error => "dialog-warning",
            };

            // 1. Try canberra-gtk-play (standard GNOME / freedesktop)
            if let Ok(status) = std::process::Command::new("canberra-gtk-play")
                .args(["-i", name])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
            {
                if status.success() {
                    return;
                }
            }

            // 2. Fallback to pw-play with system sound file
            let path = format!("/usr/share/sounds/freedesktop/stereo/{name}.oga");
            if std::path::Path::new(&path).exists() {
                let _ = std::process::Command::new("pw-play")
                    .arg(&path)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            }
        }

        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::Media::Audio::{
                PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC,
            };

            let wav = cached_cue_wav(cue);
            // SAFETY: `wav` is `'static` (from OnceLock) containing a valid RIFF/WAVE PCM buffer,
            // and `SND_SYNC` waits for playback to complete before returning.
            unsafe {
                PlaySoundW(
                    wav.as_ptr() as *const u16,
                    std::ptr::null_mut(),
                    SND_MEMORY | SND_SYNC | SND_NODEFAULT,
                );
            }
        }
    });
}

#[cfg(any(target_os = "windows", test))]
const SAMPLE_RATE: u32 = 44_100;

#[cfg(any(target_os = "windows", test))]
fn cached_cue_wav(cue: SoundCue) -> &'static [u8] {
    use std::sync::OnceLock;

    static START_WAV: OnceLock<Vec<u8>> = OnceLock::new();
    static STOP_WAV: OnceLock<Vec<u8>> = OnceLock::new();
    static COMPLETE_WAV: OnceLock<Vec<u8>> = OnceLock::new();
    static ERROR_WAV: OnceLock<Vec<u8>> = OnceLock::new();

    match cue {
        SoundCue::Start => START_WAV.get_or_init(|| synthesize_cue_wav(cue)),
        SoundCue::Stop => STOP_WAV.get_or_init(|| synthesize_cue_wav(cue)),
        SoundCue::Complete => COMPLETE_WAV.get_or_init(|| synthesize_cue_wav(cue)),
        SoundCue::Error => ERROR_WAV.get_or_init(|| synthesize_cue_wav(cue)),
    }
}

/// Synthesize a soft, click-free 16-bit mono PCM WAV buffer for the given cue.
#[cfg(any(target_os = "windows", test))]
fn synthesize_cue_wav(cue: SoundCue) -> Vec<u8> {
    // Each cue is a sequence of (frequency_hz, duration_ms, start_offset_ms, amplitude).
    // Overlapping notes slightly creates a smooth, natural marimba/chime feel.
    let notes: &[(f32, f32, f32, f32)] = match cue {
        // Warm ascending fifth (D5 -> A5): crisp, subtle "mic on" cue
        SoundCue::Start => &[
            (587.33, 55.0, 0.0, 0.24),
            (880.00, 75.0, 38.0, 0.26),
        ],
        // Matching descending fifth (A5 -> D5): gentle "mic off" cue
        SoundCue::Stop => &[
            (880.00, 50.0, 0.0, 0.20),
            (587.33, 75.0, 35.0, 0.22),
        ],
        // Soft high confirmation (G5 -> C6): subtle "pasted" cue
        SoundCue::Complete => &[
            (783.99, 50.0, 0.0, 0.16),
            (1046.50, 95.0, 35.0, 0.18),
        ],
        // Muted low descending interval (E4 -> C4): non-jarring error cue
        SoundCue::Error => &[
            (329.63, 75.0, 0.0, 0.24),
            (261.63, 110.0, 55.0, 0.24),
        ],
    };

    let total_ms = notes
        .iter()
        .map(|&(_, dur, offset, _)| dur + offset)
        .fold(0.0_f32, f32::max);
    let total_samples = ((total_ms / 1000.0) * SAMPLE_RATE as f32).ceil() as usize;
    let mut mix = vec![0.0_f32; total_samples];

    for &(freq, dur_ms, offset_ms, amp) in notes {
        let start_idx = ((offset_ms / 1000.0) * SAMPLE_RATE as f32).round() as usize;
        let len = ((dur_ms / 1000.0) * SAMPLE_RATE as f32).round() as usize;
        if len == 0 {
            continue;
        }
        let attack_samples = ((0.006 * SAMPLE_RATE as f32) as usize).max(1).min(len / 2);

        for i in 0..len {
            let idx = start_idx + i;
            if idx >= mix.len() {
                break;
            }
            let t = i as f32 / SAMPLE_RATE as f32;
            let norm = i as f32 / len as f32;

            // Smooth raised-cosine attack + exponential decay for a soft, click-free pluck.
            let attack = if i < attack_samples {
                0.5 * (1.0 - (std::f32::consts::PI * i as f32 / attack_samples as f32).cos())
            } else {
                1.0
            };
            let decay = (-4.5 * norm).exp() * (1.0 - norm.powi(4));

            // Fundamental sine + gentle 2nd harmonic (12%) for warmth.
            let phase = 2.0 * std::f32::consts::PI * freq * t;
            let wave = phase.sin() + 0.12 * (2.0 * phase).sin();
            mix[idx] += wave * amp * attack * decay;
        }
    }

    encode_pcm16_wav(&mix, SAMPLE_RATE)
}

#[cfg(any(target_os = "windows", test))]
fn encode_pcm16_wav(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let byte_rate = sample_rate * 2;

    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16_u32.to_le_bytes()); // PCM fmt chunk size
    buf.extend_from_slice(&1_u16.to_le_bytes()); // PCM format
    buf.extend_from_slice(&1_u16.to_le_bytes()); // Mono
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&2_u16.to_le_bytes()); // Block align
    buf.extend_from_slice(&16_u16.to_le_bytes()); // Bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());

    for &s in samples {
        let pcm = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        buf.extend_from_slice(&pcm.to_le_bytes());
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthesized_cues_produce_valid_click_free_wavs() {
        for cue in [
            SoundCue::Start,
            SoundCue::Stop,
            SoundCue::Complete,
            SoundCue::Error,
        ] {
            let wav = synthesize_cue_wav(cue);
            assert!(wav.len() > 44);
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            assert_eq!(&wav[12..16], b"fmt ");
            assert_eq!(&wav[36..40], b"data");

            let samples: Vec<i16> = wav[44..]
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                .collect();
            assert!(!samples.is_empty());
            // Start and end at zero so playback never clicks.
            assert_eq!(samples[0], 0);
            assert!(samples.last().unwrap().abs() <= 5);
            // Peak stays well below clipping.
            let peak = samples.iter().map(|s| s.abs()).max().unwrap();
            assert!(peak > 1000 && peak < 20000, "unexpected peak: {peak}");
        }
    }
}
