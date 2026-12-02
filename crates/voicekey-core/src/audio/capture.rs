//! Cross-platform audio capture using `cpal` with dynamic device selection and resampling.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, Host, Sample, SampleFormat, Stream, SupportedStreamConfig, I24, U24};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use crate::audio::{AudioResampler, PreRollBuffer, StreamingResampler};
use crate::error::CoreError;

const MAX_RECORDING_SECS: usize = 600;

#[cfg(target_os = "linux")]
static UNMUTE_RUNNING: AtomicBool = AtomicBool::new(false);

/// Information about a detected audio input device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub name: String,
    pub is_default: bool,
    pub channels: u16,
    pub default_sample_rate: u32,
}

fn get_device_name(dev: &Device) -> String {
    dev.description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| dev.to_string())
}

/// Helper to identify dummy or null audio devices that capture only silence.
pub fn is_dummy_or_null_device(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("discard all samples")
        || lower.contains("generate zero samples")
        || lower == "null"
        || lower.starts_with("null ")
}

/// Ensure Linux audio input is unmuted when recording begins.
#[cfg(target_os = "linux")]
pub fn ensure_microphone_unmuted() {
    if let Ok(status) = std::process::Command::new("wpctl")
        .args(["set-mute", "@DEFAULT_AUDIO_SOURCE@", "0"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
    {
        if status.success() {
            return;
        }
    }
    if let Ok(status) = std::process::Command::new("pactl")
        .args(["set-source-mute", "@DEFAULT_SOURCE@", "0"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
    {
        if status.success() {
            return;
        }
    }
    let _ = std::process::Command::new("amixer")
        .args(["sset", "Capture", "cap"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(not(target_os = "linux"))]
pub fn ensure_microphone_unmuted() {}

#[cfg(target_os = "linux")]
fn spawn_unmute_async() {
    if UNMUTE_RUNNING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        std::thread::spawn(|| {
            ensure_microphone_unmuted();
            UNMUTE_RUNNING.store(false, Ordering::SeqCst);
        });
    }
}

#[cfg(not(target_os = "linux"))]
fn spawn_unmute_async() {}

/// Query whether the OS default microphone input is hardware-muted.
/// Returns `Some(true)` if muted, `Some(false)` if unmuted, or `None` if unavailable.
#[cfg(target_os = "windows")]
pub fn is_default_input_muted() -> Option<bool> {
    use std::ffi::c_void;
    use windows_sys::core::GUID;
    use windows_sys::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use windows_sys::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    const CLSID_MM_DEVICE_ENUMERATOR: GUID =
        GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
    const IID_IMM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
    const IID_IAUDIO_ENDPOINT_VOLUME: GUID =
        GUID::from_u128(0x5cdf2c82_841e_4546_9722_0cf74078229a);

    #[repr(C)]
    struct IUnknownVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct IMMDeviceEnumeratorVtbl {
        base: IUnknownVtbl,
        enum_audio_endpoints: *const c_void,
        get_default_audio_endpoint:
            unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct IMMDeviceVtbl {
        base: IUnknownVtbl,
        activate: unsafe extern "system" fn(
            *mut c_void,
            *const GUID,
            u32,
            *const c_void,
            *mut *mut c_void,
        ) -> i32,
    }

    #[repr(C)]
    struct IAudioEndpointVolumeVtbl {
        base: IUnknownVtbl,
        _pad: [*const c_void; 12],
        get_mute: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32,
    }

    unsafe {
        let hr_init = CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32);
        let need_uninit = hr_init == S_OK || hr_init == S_FALSE;
        if hr_init < 0 && hr_init != RPC_E_CHANGED_MODE {
            return None;
        }

        let mut enumerator: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_MM_DEVICE_ENUMERATOR,
            std::ptr::null_mut(),
            CLSCTX_ALL,
            &IID_IMM_DEVICE_ENUMERATOR,
            &mut enumerator,
        );
        if hr < 0 || enumerator.is_null() {
            if need_uninit {
                CoUninitialize();
            }
            return None;
        }

        let mut device: *mut c_void = std::ptr::null_mut();
        let enum_vtbl = &*(*(enumerator as *const *const IMMDeviceEnumeratorVtbl));
        let hr_dev = (enum_vtbl.get_default_audio_endpoint)(enumerator, 1, 0, &mut device);
        (enum_vtbl.base.release)(enumerator);

        if hr_dev < 0 || device.is_null() {
            if need_uninit {
                CoUninitialize();
            }
            return None;
        }

        let mut ep_vol: *mut c_void = std::ptr::null_mut();
        let dev_vtbl = &*(*(device as *const *const IMMDeviceVtbl));
        let hr_act = (dev_vtbl.activate)(
            device,
            &IID_IAUDIO_ENDPOINT_VOLUME,
            CLSCTX_ALL,
            std::ptr::null(),
            &mut ep_vol,
        );
        (dev_vtbl.base.release)(device);

        if hr_act < 0 || ep_vol.is_null() {
            if need_uninit {
                CoUninitialize();
            }
            return None;
        }

        let mut muted: i32 = 0;
        let vol_vtbl = &*(*(ep_vol as *const *const IAudioEndpointVolumeVtbl));
        let hr_mute = (vol_vtbl.get_mute)(ep_vol, &mut muted);
        (vol_vtbl.base.release)(ep_vol);

        if need_uninit {
            CoUninitialize();
        }

        if hr_mute >= 0 {
            Some(muted != 0)
        } else {
            None
        }
    }
}

/// Query whether the OS default microphone input is hardware-muted.
#[cfg(not(target_os = "windows"))]
pub fn is_default_input_muted() -> Option<bool> {
    None
}

#[cfg(target_os = "linux")]
fn pick_preferred_linux_device(devs: &[Device]) -> Option<Device> {
    // 1. Prefer PipeWire Sound Server if present.
    for d in devs {
        let name = get_device_name(d);
        let lower = name.to_lowercase();
        if lower.contains("pipewire") && !is_dummy_or_null_device(&name) {
            tracing::info!("Using PipeWire sound server input: {}", name);
            return Some(d.clone());
        }
    }

    // 2. Prefer exact "default" or PulseAudio over "sysdefault".
    for d in devs {
        let name = get_device_name(d);
        let lower = name.to_lowercase();
        let is_exact_default = lower == "default"
            || lower.starts_with("default ")
            || lower.starts_with("default:")
            || lower == "pulse"
            || lower.starts_with("pulse ");
        if is_exact_default && !is_dummy_or_null_device(&name) {
            tracing::info!("Using default ALSA / Pulse input: {}", name);
            return Some(d.clone());
        }
    }

    // 3. Any pulse/default alias if no exact match existed.
    for d in devs {
        let name = get_device_name(d);
        let lower = name.to_lowercase();
        if (lower.contains("default") || lower.contains("pulse")) && !is_dummy_or_null_device(&name)
        {
            tracing::info!("Using fallback ALSA / Pulse input: {}", name);
            return Some(d.clone());
        }
    }

    // 4. Any non-null device.
    for d in devs {
        let name = get_device_name(d);
        if !is_dummy_or_null_device(&name) {
            tracing::info!("Using audio input device: {}", name);
            return Some(d.clone());
        }
    }

    None
}

/// Intelligently resolve the audio input device to use.
///
/// On Linux:
/// If no specific device is requested, prefers the desktop sound server
/// ("PipeWire Sound Server" or "Default ALSA Output") over raw hardware ALSA cards
/// (which bypass PipeWire, break with Bluetooth headsets, and don't track system volume/mute).
pub fn resolve_input_device(host: &Host, device_name: Option<&str>) -> Result<Device, CoreError> {
    if let Some(name) = device_name {
        let trimmed = name.trim();
        if !trimmed.is_empty() && trimmed != "System Default" {
            if let Ok(devices) = host.input_devices() {
                for d in devices {
                    if get_device_name(&d) == trimmed {
                        return Ok(d);
                    }
                }
            }
            return Err(CoreError::Audio(format!("Device not found: {name}")));
        }
    }

    #[cfg(target_os = "linux")]
    if let Ok(devices) = host.input_devices() {
        let devs: Vec<Device> = devices.collect();
        if let Some(dev) = pick_preferred_linux_device(&devs) {
            return Ok(dev);
        }
    }

    host.default_input_device()
        .ok_or_else(|| CoreError::Audio("No default audio input device found".into()))
}

/// Enumerate audio devices and check input capabilities.
pub struct AudioCaptureManager {
    host: Host,
}

impl AudioCaptureManager {
    pub fn new() -> Self {
        Self {
            host: cpal::default_host(),
        }
    }

    /// List all available audio input devices (excluding dummy/null devices).
    pub fn list_input_devices(&self) -> Result<Vec<AudioDeviceInfo>, CoreError> {
        let devs: Vec<Device> = self
            .host
            .input_devices()
            .map_err(|e| CoreError::Audio(format!("Failed to query input devices: {e}")))?
            .collect();

        #[cfg(target_os = "linux")]
        let default_name = pick_preferred_linux_device(&devs)
            .or_else(|| self.host.default_input_device())
            .as_ref()
            .map(get_device_name);
        #[cfg(not(target_os = "linux"))]
        let default_name = self
            .host
            .default_input_device()
            .as_ref()
            .map(get_device_name);

        let mut list = Vec::new();
        for dev in devs {
            let name = get_device_name(&dev);
            if is_dummy_or_null_device(&name) {
                continue;
            }
            let is_default = default_name.as_deref() == Some(&name);
            let (channels, default_sample_rate) = match dev.default_input_config() {
                Ok(cfg) => (cfg.channels(), cfg.sample_rate()),
                Err(e) => {
                    tracing::debug!("Failed to inspect default config for '{}': {e}", name);
                    (0, 0)
                }
            };
            list.push(AudioDeviceInfo {
                name,
                is_default,
                channels,
                default_sample_rate,
            });
        }

        Ok(list)
    }

    /// Get the default audio input device if available.
    pub fn default_input_device(&self) -> Result<Option<AudioDeviceInfo>, CoreError> {
        let dev = match resolve_input_device(&self.host, None) {
            Ok(d) => d,
            Err(_) => return Ok(None),
        };

        let name = get_device_name(&dev);
        let (channels, default_sample_rate) = match dev.default_input_config() {
            Ok(cfg) => (cfg.channels(), cfg.sample_rate()),
            Err(_) => (0, 0),
        };

        Ok(Some(AudioDeviceInfo {
            name,
            is_default: true,
            channels,
            default_sample_rate,
        }))
    }
}

impl Default for AudioCaptureManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Configuration for real-time audio recording.
#[derive(Debug, Clone)]
pub struct AudioRecorderConfig {
    /// Specific microphone device name, or None for system default.
    pub device_name: Option<String>,

    /// Duration of circular pre-roll buffer in milliseconds (default: 200ms).
    pub pre_roll_ms: u32,

    /// Target sample rate for transcription (default: 16,000 Hz).
    pub target_sample_rate: u32,
}

impl Default for AudioRecorderConfig {
    fn default() -> Self {
        Self {
            device_name: None,
            pre_roll_ms: 200,
            target_sample_rate: 16000,
        }
    }
}

/// Thread-safe real-time microphone stream recorder.
pub struct AudioRecorder {
    config: AudioRecorderConfig,
    is_recording: Arc<AtomicBool>,
    stream_error: Arc<AtomicBool>,
    rms_bits: Arc<AtomicU32>,
    peak_bits: Arc<AtomicU32>,
    captured_samples: Arc<Mutex<Vec<f32>>>,
    pre_roll_buffer: Arc<Mutex<PreRollBuffer>>,
    stream: Option<Stream>,
    active_sample_rate: u32,
    consumed_raw_samples: usize,
    streaming_resampler: Option<StreamingResampler>,
}

impl AudioRecorder {
    pub fn new(config: AudioRecorderConfig) -> Self {
        let pre_roll_buffer = Arc::new(Mutex::new(PreRollBuffer::new(
            config.target_sample_rate,
            config.pre_roll_ms,
        )));

        Self {
            config,
            is_recording: Arc::new(AtomicBool::new(false)),
            stream_error: Arc::new(AtomicBool::new(false)),
            rms_bits: Arc::new(AtomicU32::new(0)),
            peak_bits: Arc::new(AtomicU32::new(0)),
            captured_samples: Arc::new(Mutex::new(Vec::new())),
            pre_roll_buffer,
            stream: None,
            active_sample_rate: 16000,
            consumed_raw_samples: 0,
            streaming_resampler: None,
        }
    }

    /// Start audio capture from the configured or default microphone.
    pub fn start(&mut self) -> Result<(), CoreError> {
        if self.is_recording.load(Ordering::SeqCst) {
            return Ok(());
        }

        let explicit_device = self
            .config
            .device_name
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty() && s != "System Default");
        if !explicit_device {
            spawn_unmute_async();
        }

        let host = cpal::default_host();
        let device = resolve_input_device(&host, self.config.device_name.as_deref())?;

        let stream_config = device
            .default_input_config()
            .map_err(|e| CoreError::Audio(format!("Failed to get default input config: {e}")))?;

        let sample_rate = stream_config.sample_rate();
        let channels = stream_config.channels().max(1) as usize;
        let max_samples = (sample_rate as usize)
            .saturating_mul(MAX_RECORDING_SECS)
            .max(16_000 * MAX_RECORDING_SECS);
        let streaming_resampler =
            StreamingResampler::new(sample_rate, self.config.target_sample_rate)?;

        self.active_sample_rate = sample_rate;
        self.consumed_raw_samples = 0;
        self.streaming_resampler = Some(streaming_resampler);
        self.stream_error.store(false, Ordering::SeqCst);

        // Reset buffers cleanly.
        {
            let mut buf = self
                .captured_samples
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            buf.clear();
        }
        {
            let mut pre = self
                .pre_roll_buffer
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            *pre = PreRollBuffer::new(sample_rate, self.config.pre_roll_ms);
        }

        let is_rec = Arc::clone(&self.is_recording);
        let captured = Arc::clone(&self.captured_samples);
        let pre_roll = Arc::clone(&self.pre_roll_buffer);
        let rms_bits = Arc::clone(&self.rms_bits);
        let peak_bits = Arc::clone(&self.peak_bits);
        let stream_err_flag = Arc::clone(&self.stream_error);

        let err_fn = move |err| {
            tracing::error!("Audio stream error: {err}");
            stream_err_flag.store(true, Ordering::SeqCst);
        };

        macro_rules! build_for {
            ($sample_ty:ty) => {
                Self::build_stream::<$sample_ty>(
                    &device,
                    &stream_config,
                    channels,
                    max_samples,
                    is_rec,
                    captured,
                    pre_roll,
                    rms_bits,
                    peak_bits,
                    err_fn,
                )?
            };
        }

        let stream = match stream_config.sample_format() {
            SampleFormat::F32 => build_for!(f32),
            SampleFormat::F64 => build_for!(f64),
            SampleFormat::I8 => build_for!(i8),
            SampleFormat::I16 => build_for!(i16),
            SampleFormat::I24 => build_for!(I24),
            SampleFormat::I32 => build_for!(i32),
            SampleFormat::I64 => build_for!(i64),
            SampleFormat::U8 => build_for!(u8),
            SampleFormat::U16 => build_for!(u16),
            SampleFormat::U24 => build_for!(U24),
            SampleFormat::U32 => build_for!(u32),
            SampleFormat::U64 => build_for!(u64),
            other => {
                return Err(CoreError::Audio(format!(
                    "Unsupported audio sample format: {other:?}"
                )))
            }
        };

        self.is_recording.store(true, Ordering::SeqCst);
        if let Err(e) = stream.play() {
            self.is_recording.store(false, Ordering::SeqCst);
            self.streaming_resampler = None;
            drop(stream);
            return Err(CoreError::Audio(format!(
                "Failed to play audio stream: {e}"
            )));
        }

        self.stream = Some(stream);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn build_stream<T>(
        device: &Device,
        config: &SupportedStreamConfig,
        channels: usize,
        max_samples: usize,
        is_rec: Arc<AtomicBool>,
        captured: Arc<Mutex<Vec<f32>>>,
        pre_roll: Arc<Mutex<PreRollBuffer>>,
        rms_bits: Arc<AtomicU32>,
        peak_bits: Arc<AtomicU32>,
        err_fn: impl FnMut(cpal::Error) + Send + 'static,
    ) -> Result<Stream, CoreError>
    where
        T: Sample + cpal::SizedSample,
        f32: cpal::FromSample<T>,
    {
        let stream = device
            .build_input_stream(
                config.config(),
                move |data: &[T], _: &cpal::InputCallbackInfo| {
                    let mono_samples = downmix_interleaved_to_mono(data, channels);

                    if mono_samples.is_empty() {
                        return;
                    }

                    let mut sum_sq = 0.0f32;
                    let mut peak = 0.0f32;
                    for &s in &mono_samples {
                        let abs = s.abs();
                        if abs > peak {
                            peak = abs;
                        }
                        sum_sq += s * s;
                    }
                    let rms = (sum_sq / mono_samples.len() as f32).sqrt();

                    rms_bits.store(rms.to_bits(), Ordering::Relaxed);
                    peak_bits.store(peak.to_bits(), Ordering::Relaxed);

                    if is_rec.load(Ordering::Relaxed) {
                        if let Ok(mut buf) = captured.lock() {
                            let remaining = max_samples.saturating_sub(buf.len());
                            if remaining > 0 {
                                buf.extend_from_slice(
                                    &mono_samples[..remaining.min(mono_samples.len())],
                                );
                            }
                        }
                    } else if let Ok(mut pre) = pre_roll.lock() {
                        pre.push_samples(&mono_samples);
                    }
                },
                err_fn,
                None,
            )
            .map_err(|e| CoreError::Audio(format!("Failed to build input stream: {e}")))?;

        Ok(stream)
    }

    /// Incrementally drain newly captured samples since the last call, resampled to `target_sample_rate`.
    pub fn drain_new_samples_16k(&mut self) -> Result<Vec<f32>, CoreError> {
        let new_raw = {
            let buf = self
                .captured_samples
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if buf.len() <= self.consumed_raw_samples {
                return Ok(Vec::new());
            }
            let slice = buf[self.consumed_raw_samples..].to_vec();
            self.consumed_raw_samples = buf.len();
            slice
        };

        if let Some(resampler) = self.streaming_resampler.as_mut() {
            resampler.process_chunk(&new_raw)
        } else if self.active_sample_rate != self.config.target_sample_rate {
            let resampler =
                AudioResampler::new(self.active_sample_rate, self.config.target_sample_rate)?;
            resampler.resample(&new_raw)
        } else {
            Ok(new_raw)
        }
    }

    /// Flush any remaining tail samples buffered inside the streaming resampler.
    pub fn finish_streaming_resample(&mut self) -> Result<Vec<f32>, CoreError> {
        if let Some(resampler) = self.streaming_resampler.as_mut() {
            resampler.finish()
        } else {
            Ok(Vec::new())
        }
    }

    /// Stop an active streaming capture and return only the remaining unconsumed tail resampled to `target_sample_rate`.
    pub fn stop_streaming_tail_16k(&mut self) -> Result<Vec<f32>, CoreError> {
        if let Some(stream) = self.stream.take() {
            let _ = stream.pause();
            drop(stream);
        }
        self.is_recording.store(false, Ordering::SeqCst);

        let mut remaining = self.drain_new_samples_16k()?;
        let flushed = self.finish_streaming_resample()?;
        remaining.extend(flushed);

        self.consumed_raw_samples = 0;
        self.streaming_resampler = None;
        {
            let mut buf = self
                .captured_samples
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            buf.clear();
        }
        {
            let mut pre = self
                .pre_roll_buffer
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            pre.clear();
        }
        self.rms_bits.store(0, Ordering::Relaxed);
        self.peak_bits.store(0, Ordering::Relaxed);

        Ok(remaining)
    }

    /// Stop recording and return accumulated 16,000 Hz mono audio samples.
    pub fn stop(&mut self) -> Result<Vec<f32>, CoreError> {
        // Pause and drop the audio stream before flipping is_recording so tail
        // callbacks cannot pollute the pre-roll buffer for the next session.
        if let Some(stream) = self.stream.take() {
            let _ = stream.pause();
            drop(stream);
        }
        self.is_recording.store(false, Ordering::SeqCst);
        self.consumed_raw_samples = 0;
        self.streaming_resampler = None;

        let mut raw_recorded = {
            let mut buf = self
                .captured_samples
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            std::mem::take(&mut *buf)
        };

        let pre_roll_samples = {
            let mut pre = self
                .pre_roll_buffer
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let samples = pre.get_pre_roll();
            pre.clear();
            samples
        };

        if !pre_roll_samples.is_empty() {
            let mut combined = pre_roll_samples;
            combined.append(&mut raw_recorded);
            raw_recorded = combined;
        }

        let final_16k = if self.active_sample_rate != self.config.target_sample_rate {
            let resampler =
                AudioResampler::new(self.active_sample_rate, self.config.target_sample_rate)?;
            resampler.resample(&raw_recorded)?
        } else {
            raw_recorded
        };

        self.rms_bits.store(0, Ordering::Relaxed);
        self.peak_bits.store(0, Ordering::Relaxed);

        Ok(final_16k)
    }

    /// Peek or clone the currently accumulated 16,000 Hz mono audio samples without stopping the stream.
    pub fn peek_samples(&self) -> Result<Vec<f32>, CoreError> {
        let raw = {
            let buf = self
                .captured_samples
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            buf.clone()
        };

        let pre = {
            let pre_buf = self
                .pre_roll_buffer
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            pre_buf.get_pre_roll()
        };

        let mut combined = pre;
        combined.extend(raw);

        if self.active_sample_rate != self.config.target_sample_rate && !combined.is_empty() {
            let resampler =
                AudioResampler::new(self.active_sample_rate, self.config.target_sample_rate)?;
            resampler.resample(&combined)
        } else {
            Ok(combined)
        }
    }

    /// Query the current RMS and peak volume amplitude levels.
    pub fn current_levels(&self) -> (f32, f32) {
        let rms = f32::from_bits(self.rms_bits.load(Ordering::Relaxed));
        let peak = f32::from_bits(self.peak_bits.load(Ordering::Relaxed));
        (rms, peak)
    }

    /// Check if currently recording.
    pub fn is_recording(&self) -> bool {
        self.is_recording.load(Ordering::SeqCst)
    }

    /// Whether the underlying audio stream reported a runtime error.
    pub fn has_stream_error(&self) -> bool {
        self.stream_error.load(Ordering::SeqCst)
    }

    /// Configured target sample rate.
    pub fn target_sample_rate(&self) -> u32 {
        self.config.target_sample_rate
    }
}

/// Downmix interleaved multi-channel samples to mono without letting dead or
/// out-of-phase channels cancel out active microphone speech.
fn downmix_interleaved_to_mono<T>(data: &[T], channels: usize) -> Vec<f32>
where
    T: Sample + cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let sanitize = |v: f32| -> f32 {
        if v.is_finite() {
            v.clamp(-1.0, 1.0)
        } else {
            0.0
        }
    };

    if channels <= 1 {
        return data
            .iter()
            .map(|&s| sanitize(f32::from_sample(s)))
            .collect();
    }

    let num_frames = data.len() / channels;
    if num_frames == 0 {
        return Vec::new();
    }

    let mut energies = vec![0.0f32; channels];
    let mut avg_energy = 0.0f32;
    let inv_all = 1.0 / channels as f32;

    for frame in data.chunks_exact(channels) {
        let mut sum = 0.0f32;
        for (c, &s) in frame.iter().enumerate() {
            let v = sanitize(f32::from_sample(s));
            energies[c] += v * v;
            sum += v;
        }
        let avg = sum * inv_all;
        avg_energy += avg * avg;
    }

    let mut max_ch = 0usize;
    let mut max_energy = 0.0f32;
    for (c, &e) in energies.iter().enumerate() {
        if e > max_energy {
            max_energy = e;
            max_ch = c;
        }
    }

    // Normal multi-channel path when averaging preserves signal energy.
    if max_energy <= 0.0 || avg_energy >= max_energy * 0.25 {
        return data
            .chunks_exact(channels)
            .map(|frame| {
                let sum: f32 = frame.iter().map(|&s| sanitize(f32::from_sample(s))).sum();
                sanitize(sum * inv_all)
            })
            .collect();
    }

    // Check if ignoring dead/silent channels restores signal energy.
    let active: Vec<usize> = energies
        .iter()
        .enumerate()
        .filter(|(_, &e)| e >= max_energy * 0.25)
        .map(|(c, _)| c)
        .collect();

    if active.len() > 1 {
        let inv_active = 1.0 / active.len() as f32;
        let mut active_energy = 0.0f32;
        for frame in data.chunks_exact(channels) {
            let sum: f32 = active
                .iter()
                .map(|&c| sanitize(f32::from_sample(frame[c])))
                .sum();
            let avg = sum * inv_active;
            active_energy += avg * avg;
        }
        if active_energy >= max_energy * 0.25 {
            return data
                .chunks_exact(channels)
                .map(|frame| {
                    let sum: f32 = active
                        .iter()
                        .map(|&c| sanitize(f32::from_sample(frame[c])))
                        .sum();
                    sanitize(sum * inv_active)
                })
                .collect();
        }
    }

    // Out-of-phase cancellation fallback: use the strongest active channel.
    data.chunks_exact(channels)
        .map(|frame| sanitize(f32::from_sample(frame[max_ch])))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_downmix_preserves_out_of_phase_and_dead_channels() {
        // Out-of-phase stereo [x, -x] would cancel to 0 under naive averaging.
        let out_of_phase = vec![0.4f32, -0.4, 0.2, -0.2, -0.5, 0.5];
        let mono = downmix_interleaved_to_mono(&out_of_phase, 2);
        assert_eq!(mono, vec![0.4, 0.2, -0.5]);

        // 4-channel array with only channel 2 active should not attenuate by 4x.
        let dead_ch = vec![0.0f32, 0.0, 0.6, 0.0, 0.0, 0.0, -0.3, 0.0];
        let mono_dead = downmix_interleaved_to_mono(&dead_ch, 4);
        assert_eq!(mono_dead, vec![0.6, -0.3]);

        // Normal in-phase stereo averages cleanly.
        let stereo = vec![0.4f32, 0.6, -0.2, -0.4];
        let mono_stereo = downmix_interleaved_to_mono(&stereo, 2);
        assert!((mono_stereo[0] - 0.5).abs() < 1e-6);
        assert!((mono_stereo[1] + 0.3).abs() < 1e-6);
    }

    #[test]
    fn test_list_and_default_devices_query() {
        let mgr = AudioCaptureManager::new();
        // Querying devices should safely return a Result without panicking
        let devices = mgr.list_input_devices();
        assert!(devices.is_ok());
        let device_list = devices.unwrap();
        // Null / dummy devices should be filtered out
        for dev in &device_list {
            assert!(!is_dummy_or_null_device(&dev.name));
        }

        let default_dev = mgr.default_input_device();
        assert!(default_dev.is_ok());
    }
}
