//! Tokio actor state machine for VoiceKey desktop lifecycle.
//!
//! Lifecycle States:
//! Idle <-> Recording <-> Transcribing -> (Refining) -> Pasting

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{broadcast, mpsc, watch, Mutex as AsyncMutex};
use tracing::{error, info, warn};

use voicekey_core::audio::{AudioRecorder, AudioRecorderConfig};
use voicekey_core::engine::{WhisperConfig, WhisperEngine};
use voicekey_core::input::ClipboardManager;
use voicekey_core::vad::EnergyVad;
use voicekey_core::CoreError;

/// Current operational state of the VoiceKey engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EngineState {
    #[default]
    Idle,
    Recording,
    Transcribing,
    Refining,
    Pasting,
}

impl std::fmt::Display for EngineState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Idle => write!(f, "Idle"),
            Self::Recording => write!(f, "Recording..."),
            Self::Transcribing => write!(f, "Transcribing..."),
            Self::Refining => write!(f, "Refining..."),
            Self::Pasting => write!(f, "Pasting..."),
        }
    }
}

/// Status payload returned by the actor.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EngineStatus {
    pub state: EngineState,
    pub model: String,
    pub is_muted: bool,
    pub active_device: Option<String>,
}

/// Commands accepted by the VoiceKey Tokio actor.
#[derive(Debug)]
pub enum ActorCommand {
    Toggle,
    Start,
    Stop,
    Cancel,
    SetModel(String),
    ToggleMute,
    SetMute(bool),
    AutoCommit(u64),
    UpdateSettings(Box<crate::settings::SettingsPayload>),
}

/// Outcome emitted when a dictation session ends (pasted, copied, error, or empty).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct DictationOutcome {
    pub status: String,
    pub message: String,
}

/// Ordered overlay lifecycle events emitted by the actor without watch coalescing.
#[derive(Debug, Clone)]
pub enum OverlayEvent {
    State(EngineState),
    Outcome(DictationOutcome),
}

/// Handle to communicate with the background state machine actor.
#[derive(Clone)]
pub struct EngineHandle {
    cmd_tx: mpsc::Sender<ActorCommand>,
    state_rx: watch::Receiver<EngineState>,
    status_rx: watch::Receiver<EngineStatus>,
    partial_text_rx: watch::Receiver<String>,
    overlay_tx: broadcast::Sender<OverlayEvent>,
}

impl EngineHandle {
    pub async fn toggle(&self) {
        let _ = self.cmd_tx.send(ActorCommand::Toggle).await;
    }

    pub fn try_toggle(&self) {
        let _ = self.cmd_tx.try_send(ActorCommand::Toggle);
    }

    pub fn try_start(&self) {
        let _ = self.cmd_tx.try_send(ActorCommand::Start);
    }

    pub fn try_stop(&self) {
        let _ = self.cmd_tx.try_send(ActorCommand::Stop);
    }

    pub async fn cancel(&self) {
        let _ = self.cmd_tx.send(ActorCommand::Cancel).await;
    }

    pub async fn set_model(&self, model: String) {
        let _ = self.cmd_tx.send(ActorCommand::SetModel(model)).await;
    }

    pub async fn toggle_mute(&self) {
        let _ = self.cmd_tx.send(ActorCommand::ToggleMute).await;
    }

    #[allow(dead_code)]
    pub async fn set_mute(&self, muted: bool) {
        let _ = self.cmd_tx.send(ActorCommand::SetMute(muted)).await;
    }

    pub async fn update_settings(&self, settings: crate::settings::SettingsPayload) {
        let _ = self
            .cmd_tx
            .send(ActorCommand::UpdateSettings(Box::new(settings)))
            .await;
    }

    #[allow(dead_code)]
    pub async fn get_status(&self) -> Option<EngineStatus> {
        Some(self.status_rx.borrow().clone())
    }

    pub fn subscribe_state(&self) -> watch::Receiver<EngineState> {
        self.state_rx.clone()
    }

    pub fn subscribe_partial_text(&self) -> watch::Receiver<String> {
        self.partial_text_rx.clone()
    }

    pub fn subscribe_overlay_events(&self) -> broadcast::Receiver<OverlayEvent> {
        self.overlay_tx.subscribe()
    }
}

/// Resolve path to a valid GGML model file or preset.
pub fn resolve_model_path(model_name: &str) -> Option<PathBuf> {
    const MIN_MODEL_BYTES: u64 = 1_000_000;
    let is_valid_model_file = |p: &PathBuf| -> bool {
        p.is_file()
            && std::fs::metadata(p)
                .map(|m| m.len() >= MIN_MODEL_BYTES)
                .unwrap_or(false)
    };

    let p = PathBuf::from(model_name);
    if is_valid_model_file(&p) {
        return Some(p);
    }
    if model_name.contains('/') || model_name.contains('\\') || p.is_absolute() {
        return None;
    }

    let mut search_dirs = Vec::new();
    if let Some(d) = dirs::data_dir() {
        search_dirs.push(d.join("voicekey").join("models"));
    }
    if let Some(c) = dirs::cache_dir() {
        search_dirs.push(c.join("voicekey").join("models"));
    }

    let candidates = [
        format!("ggml-{}.bin", model_name),
        format!("ggml-{}-q5_0.bin", model_name),
        format!("{}.bin", model_name),
        model_name.to_string(),
    ];

    for dir in &search_dirs {
        for candidate in &candidates {
            let candidate_path = dir.join(candidate);
            if is_valid_model_file(&candidate_path) {
                return Some(candidate_path);
            }
        }
    }

    // Fallback: check if any valid GGML .bin model exists in the search directories
    for dir in &search_dirs {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("bin")
                    && is_valid_model_file(&path)
                {
                    tracing::info!(
                        "Requested model '{}' not found, falling back to available model: {}",
                        model_name,
                        path.display()
                    );
                    return Some(path);
                }
            }
        }
    }

    None
}

struct CachedEngineEntry {
    model_name: String,
    config_gen: u64,
    engine: Arc<WhisperEngine>,
}

type SharedCachedEngine = Arc<AsyncMutex<Option<CachedEngineEntry>>>;

async fn get_or_load_engine(
    cached_engine: &SharedCachedEngine,
    model_name: &str,
    config_gen: u64,
    settings: &crate::settings::SettingsPayload,
) -> Option<Arc<WhisperEngine>> {
    {
        let guard = cached_engine.lock().await;
        if let Some(ref entry) = *guard {
            if entry.model_name == model_name && entry.config_gen == config_gen {
                return Some(Arc::clone(&entry.engine));
            }
        }
    }

    let path = resolve_model_path(model_name)?;
    let initial_prompt = {
        let mut vocab = voicekey_core::text::VocabularyPrompt::new()
            .with_base_prompt("The following is a clearly punctuated transcript.");
        if !settings.custom_vocabulary.is_empty() {
            vocab.add_hotwords(settings.custom_vocabulary.iter().map(|s| s.as_str()));
        }
        Some(vocab.build_prompt())
    };
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 8))
        .unwrap_or(4);
    let cfg = WhisperConfig {
        model_path: path,
        language: Some("en".into()),
        threads,
        temperature: 0.0,
        translate: false,
        initial_prompt,
        enable_normalization: true,
        enable_spoken_punctuation: settings.spoken_punctuation,
    };

    match tokio::task::spawn_blocking(move || WhisperEngine::load_from_file(cfg)).await {
        Ok(Ok(eng)) => {
            let arc_eng = Arc::new(eng);
            let mut guard = cached_engine.lock().await;
            *guard = Some(CachedEngineEntry {
                model_name: model_name.to_string(),
                config_gen,
                engine: Arc::clone(&arc_eng),
            });
            Some(arc_eng)
        }
        Ok(Err(e)) => {
            error!("Failed to load Whisper model: {e}");
            None
        }
        Err(e) => {
            error!("Whisper model loader task panicked/failed: {e}");
            None
        }
    }
}

#[cfg(target_os = "linux")]
fn notify_desktop(timeout_ms: &str, body: String) {
    let timeout = timeout_ms.to_string();
    std::thread::spawn(move || {
        let _ = std::process::Command::new("notify-send")
            .args(["-a", "VoiceKey", "-t", &timeout, "VoiceKey", &body])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

#[cfg(not(target_os = "linux"))]
fn notify_desktop(_timeout_ms: &str, _body: String) {}

fn set_engine_state(
    state_tx: &watch::Sender<EngineState>,
    status_tx: &watch::Sender<EngineStatus>,
    overlay_tx: &broadcast::Sender<OverlayEvent>,
    state: &mut EngineState,
    next: EngineState,
) {
    *state = next;
    let _ = state_tx.send(next);
    status_tx.send_modify(|s| s.state = next);
    let _ = overlay_tx.send(OverlayEvent::State(next));
}

fn emit_outcome(
    outcome_tx: &watch::Sender<(u64, Option<DictationOutcome>)>,
    overlay_tx: &broadcast::Sender<OverlayEvent>,
    outcome_seq: &mut u64,
    status: &str,
    message: impl Into<String>,
) {
    let outcome = DictationOutcome {
        status: status.to_string(),
        message: message.into(),
    };
    *outcome_seq = outcome_seq.wrapping_add(1);
    let _ = outcome_tx.send((*outcome_seq, Some(outcome.clone())));
    let _ = overlay_tx.send(OverlayEvent::Outcome(outcome));
}

/// Spawn the Tokio actor state machine task using persisted desktop settings.
pub fn spawn_actor() -> EngineHandle {
    spawn_actor_with_settings(crate::settings::load_settings())
}

/// Spawn the Tokio actor state machine task with an explicit initial settings snapshot.
pub fn spawn_actor_with_settings(
    initial_settings: crate::settings::SettingsPayload,
) -> EngineHandle {
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<ActorCommand>(32);
    let (state_tx, state_rx) = watch::channel(EngineState::Idle);
    let (status_tx, status_rx) = watch::channel(EngineStatus {
        state: EngineState::Idle,
        model: initial_settings.active_model.clone(),
        is_muted: false,
        active_device: initial_settings.audio_device.clone(),
    });
    let (partial_tx, partial_rx) = watch::channel(String::new());
    let (outcome_tx, _outcome_rx) = watch::channel((0u64, None));
    let (overlay_tx, _) = broadcast::channel::<OverlayEvent>(64);
    let overlay_tx_for_actor = overlay_tx.clone();

    let actor_cmd_tx = cmd_tx.clone();
    tauri::async_runtime::spawn(async move {
        let mut state = EngineState::Idle;
        let mut settings = initial_settings;
        let mut model_name = settings.active_model.clone();
        let mut is_muted = false;
        let mut active_recorder: Option<Arc<std::sync::Mutex<AudioRecorder>>> = None;
        let cached_engine: SharedCachedEngine = Arc::new(AsyncMutex::new(None));
        let config_gen = Arc::new(AtomicU64::new(1));
        let mut current_session_id: u64 = 0;
        let mut outcome_seq: u64 = 0;

        info!("VoiceKey Tokio State Machine Actor started in Idle state.");

        while let Some(cmd) = cmd_rx.recv().await {
            let cmd = match cmd {
                ActorCommand::Start => {
                    if state == EngineState::Idle && !is_muted {
                        info!("State transition: Idle -> Recording (Explicit Start)");
                        ActorCommand::Toggle
                    } else {
                        continue;
                    }
                }
                ActorCommand::Stop => {
                    if state == EngineState::Recording {
                        ActorCommand::Toggle
                    } else {
                        continue;
                    }
                }
                ActorCommand::AutoCommit(sid) => {
                    if state == EngineState::Recording && sid == current_session_id {
                        info!("Session {} auto-commit executing stop & paste.", sid);
                        ActorCommand::Toggle
                    } else {
                        info!(
                            "AutoCommit ignored: received for retired session {} (current: {}, state: {:?})",
                            sid, current_session_id, state
                        );
                        continue;
                    }
                }
                other => other,
            };

            match cmd {
                ActorCommand::Toggle => {
                    match state {
                        EngineState::Idle => {
                            if is_muted {
                                info!("Dictation toggle ignored: microphone is muted.");
                                continue;
                            }
                            if resolve_model_path(&model_name).is_none() {
                                warn!("Cannot start dictation: Whisper model '{}' unavailable on disk.", model_name);
                                voicekey_core::audio::play_sound_cue(
                                    voicekey_core::audio::SoundCue::Error,
                                );
                                notify_desktop(
                                    "4000",
                                    format!("Whisper model '{model_name}' not found. Open Settings -> Models to download it."),
                                );
                                emit_outcome(
                                    &outcome_tx,
                                    &overlay_tx_for_actor,
                                    &mut outcome_seq,
                                    "no_model",
                                    format!("Model '{model_name}' missing"),
                                );
                                continue;
                            }

                            info!("State transition: Idle -> Recording");
                            voicekey_core::audio::play_sound_cue(
                                voicekey_core::audio::SoundCue::Start,
                            );
                            let rec_config = AudioRecorderConfig {
                                device_name: settings.audio_device.clone(),
                                pre_roll_ms: 200,
                                target_sample_rate: 16000,
                            };
                            let mut recorder = AudioRecorder::new(rec_config);
                            if let Err(e) = recorder.start() {
                                error!("Failed to start audio recording: {e}");
                                voicekey_core::audio::play_sound_cue(
                                    voicekey_core::audio::SoundCue::Error,
                                );
                                emit_outcome(
                                    &outcome_tx,
                                    &overlay_tx_for_actor,
                                    &mut outcome_seq,
                                    "error",
                                    format!("Mic error: {e}"),
                                );
                                continue;
                            }
                            current_session_id = current_session_id.wrapping_add(1);
                            let session_id = current_session_id;

                            let rec_arc = Arc::new(std::sync::Mutex::new(recorder));
                            active_recorder = Some(Arc::clone(&rec_arc));
                            set_engine_state(
                                &state_tx,
                                &status_tx,
                                &overlay_tx_for_actor,
                                &mut state,
                                EngineState::Recording,
                            );

                            // Pre-warm Whisper engine & run optional streaming/VAD loop off the actor loop.
                            let active_settings = settings.clone();
                            let warm_engine = Arc::clone(&cached_engine);
                            let warm_model = model_name.clone();
                            let warm_gen = config_gen.load(Ordering::SeqCst);
                            let rec_handle = Arc::clone(&rec_arc);
                            let cmd_sender = actor_cmd_tx.clone();
                            let partial_sender = partial_tx.clone();

                            tauri::async_runtime::spawn(async move {
                                let eng_handle = get_or_load_engine(
                                    &warm_engine,
                                    &warm_model,
                                    warm_gen,
                                    &active_settings,
                                )
                                .await;

                                if !active_settings.streaming_enabled
                                    && !active_settings.auto_commit_silence
                                {
                                    return;
                                }

                                let mut session_16k: Vec<f32> = Vec::new();
                                let mut last_sample_len: usize = 0;
                                let mut last_onset_check_idx: usize = 0;
                                let mut last_text = String::new();
                                let mut speech_detected_in_session = false;
                                let silence_limit_samples =
                                    active_settings.silence_timeout_ms as usize * 16;

                                loop {
                                    tokio::time::sleep(tokio::time::Duration::from_millis(250))
                                        .await;

                                    let (is_rec, new_samples) = {
                                        let mut guard =
                                            rec_handle.lock().unwrap_or_else(|p| p.into_inner());
                                        let rec = guard.is_recording();
                                        let s = if rec {
                                            guard.drain_new_samples_16k().unwrap_or_default()
                                        } else {
                                            Vec::new()
                                        };
                                        (rec, s)
                                    };

                                    if !is_rec {
                                        break;
                                    }

                                    if !new_samples.is_empty() {
                                        session_16k.extend_from_slice(&new_samples);
                                        if session_16k.len() > 320_000 {
                                            let trim = session_16k.len() - 320_000;
                                            session_16k.drain(..trim);
                                            last_sample_len = last_sample_len.saturating_sub(trim);
                                            last_onset_check_idx =
                                                last_onset_check_idx.saturating_sub(trim);
                                        }
                                    }

                                    let len = session_16k.len();

                                    // Track speech onset across unseen samples.
                                    if !speech_detected_in_session && len > last_onset_check_idx {
                                        let unseen = &session_16k[last_onset_check_idx..];
                                        for chunk in unseen.chunks(512) {
                                            if voicekey_core::vad::EnergyVad::calculate_rms(chunk)
                                                > 0.002
                                            {
                                                speech_detected_in_session = true;
                                                break;
                                            }
                                        }
                                        last_onset_check_idx = len;
                                    }

                                    // Speculative inference on sliding 10s lookback window (only after speech onset).
                                    if active_settings.streaming_enabled
                                        && speech_detected_in_session
                                        && len >= 8000
                                        && len.saturating_sub(last_sample_len) >= 4000
                                    {
                                        if let Some(ref eng) = eng_handle {
                                            let start_idx = len.saturating_sub(160_000);
                                            let window = session_16k[start_idx..].to_vec();
                                            let eng_ref = Arc::clone(eng);

                                            if let Ok(Ok(res)) =
                                                tokio::task::spawn_blocking(move || {
                                                    eng_ref.transcribe(&window)
                                                })
                                                .await
                                            {
                                                if !res.text.trim().is_empty()
                                                    && res.text != last_text
                                                {
                                                    last_text = res.text.clone();
                                                    let _ = partial_sender.send(res.text);
                                                }
                                            }
                                            last_sample_len = len;
                                        }
                                    }

                                    // Adaptive VAD Silence auto-commit.
                                    if active_settings.auto_commit_silence
                                        && speech_detected_in_session
                                        && silence_limit_samples > 0
                                        && len >= silence_limit_samples
                                    {
                                        let tail = &session_16k[len - silence_limit_samples..];
                                        let tail_has_speech = tail.chunks(512).any(|chunk| {
                                            voicekey_core::vad::EnergyVad::calculate_rms(chunk)
                                                >= 0.0012
                                        });

                                        if !tail_has_speech {
                                            info!(
                                                "Adaptive VAD silence auto-commit triggered for session {} after {}ms silence",
                                                session_id, active_settings.silence_timeout_ms
                                            );
                                            let _ = cmd_sender
                                                .send(ActorCommand::AutoCommit(session_id))
                                                .await;
                                            break;
                                        }
                                    }
                                }
                            });
                        }
                        EngineState::Recording => {
                            info!("State transition: Recording -> Transcribing");
                            let _ = partial_tx.send(String::new());
                            voicekey_core::audio::play_sound_cue(
                                voicekey_core::audio::SoundCue::Stop,
                            );
                            set_engine_state(
                                &state_tx,
                                &status_tx,
                                &overlay_tx_for_actor,
                                &mut state,
                                EngineState::Transcribing,
                            );

                            let (mut samples, stop_err, had_stream_error) = if let Some(rec) =
                                active_recorder.take()
                            {
                                tokio::task::spawn_blocking(move || {
                                    let mut guard = rec.lock().unwrap_or_else(|p| p.into_inner());
                                    let err = guard.has_stream_error();
                                    match guard.stop() {
                                        Ok(s) => (s, None, err),
                                        Err(e) => (Vec::new(), Some(e.to_string()), err),
                                    }
                                })
                                .await
                                .unwrap_or_else(|e| (Vec::new(), Some(e.to_string()), false))
                            } else {
                                (Vec::new(), None, false)
                            };

                            if samples.is_empty() {
                                warn!(
                                    "No audio samples captured (stream_error={had_stream_error}, stop_err={stop_err:?})."
                                );
                                voicekey_core::audio::play_sound_cue(
                                    voicekey_core::audio::SoundCue::Error,
                                );
                                if stop_err.is_some() || had_stream_error {
                                    emit_outcome(
                                        &outcome_tx,
                                        &overlay_tx_for_actor,
                                        &mut outcome_seq,
                                        "error",
                                        "Audio stream error",
                                    );
                                } else if voicekey_core::audio::is_default_input_muted()
                                    == Some(true)
                                {
                                    emit_outcome(
                                        &outcome_tx,
                                        &overlay_tx_for_actor,
                                        &mut outcome_seq,
                                        "mic_muted",
                                        "Microphone is muted",
                                    );
                                } else {
                                    emit_outcome(
                                        &outcome_tx,
                                        &overlay_tx_for_actor,
                                        &mut outcome_seq,
                                        "mic_silent",
                                        "No audio captured",
                                    );
                                }
                                set_engine_state(
                                    &state_tx,
                                    &status_tx,
                                    &overlay_tx_for_actor,
                                    &mut state,
                                    EngineState::Idle,
                                );
                                continue;
                            }

                            // Remove DC offset before evaluating RMS/peak and VAD
                            EnergyVad::remove_dc_offset(&mut samples);
                            let rms = voicekey_core::vad::EnergyVad::calculate_rms(&samples);
                            let peak = voicekey_core::vad::EnergyVad::calculate_peak(&samples);
                            let duration_s = samples.len() as f64 / 16000.0;
                            info!(
                                "Captured {} samples ({:.2}s). RMS: {:.6}, Peak: {:.6}",
                                samples.len(),
                                duration_s,
                                rms,
                                peak
                            );

                            let vad = EnergyVad::default();
                            let has_voice = vad.has_speech(&samples);
                            let is_dead_silent = rms < 0.00005 && peak < 0.0005;
                            if !has_voice && (duration_s < 0.5 || is_dead_silent) {
                                info!(
                                    "No speech detected (RMS: {:.6}, Peak: {:.6}, Duration: {:.2}s), returning to Idle.",
                                    rms, peak, duration_s
                                );
                                voicekey_core::audio::play_sound_cue(
                                    voicekey_core::audio::SoundCue::Error,
                                );
                                if is_dead_silent {
                                    if voicekey_core::audio::is_default_input_muted() == Some(true)
                                    {
                                        emit_outcome(
                                            &outcome_tx,
                                            &overlay_tx_for_actor,
                                            &mut outcome_seq,
                                            "mic_muted",
                                            "Microphone is muted",
                                        );
                                    } else {
                                        notify_desktop(
                                            "3500",
                                            "Microphone input is silent (RMS: 0.0). Check if your microphone is muted or volume is low.".into(),
                                        );
                                        emit_outcome(
                                            &outcome_tx,
                                            &overlay_tx_for_actor,
                                            &mut outcome_seq,
                                            "mic_silent",
                                            "Mic input silent",
                                        );
                                    }
                                } else {
                                    emit_outcome(
                                        &outcome_tx,
                                        &overlay_tx_for_actor,
                                        &mut outcome_seq,
                                        "empty",
                                        "No speech detected",
                                    );
                                }
                                set_engine_state(
                                    &state_tx,
                                    &status_tx,
                                    &overlay_tx_for_actor,
                                    &mut state,
                                    EngineState::Idle,
                                );
                                continue;
                            }

                            // Peak-safe gain normalization for quiet microphones before Whisper
                            EnergyVad::normalize_peak(&mut samples, 0.85, 20.0);

                            let engine = match get_or_load_engine(
                                &cached_engine,
                                &model_name,
                                config_gen.load(Ordering::SeqCst),
                                &settings,
                            )
                            .await
                            {
                                Some(eng) => eng,
                                None => {
                                    warn!("Whisper model '{}' unavailable on disk.", model_name);
                                    voicekey_core::audio::play_sound_cue(
                                        voicekey_core::audio::SoundCue::Error,
                                    );
                                    notify_desktop(
                                        "4000",
                                        format!("Whisper model '{model_name}' not found. Open Settings -> Models to download it."),
                                    );
                                    emit_outcome(
                                        &outcome_tx,
                                        &overlay_tx_for_actor,
                                        &mut outcome_seq,
                                        "no_model",
                                        format!("Model '{model_name}' missing"),
                                    );
                                    set_engine_state(
                                        &state_tx,
                                        &status_tx,
                                        &overlay_tx_for_actor,
                                        &mut state,
                                        EngineState::Idle,
                                    );
                                    continue;
                                }
                            };

                            // Transcribe in worker thread
                            let t0 = Instant::now();
                            let result = match tokio::task::spawn_blocking(move || {
                                engine.transcribe(&samples)
                            })
                            .await
                            {
                                Ok(Ok(res)) => res,
                                Ok(Err(e)) => {
                                    error!("Transcription failed: {e}");
                                    voicekey_core::audio::play_sound_cue(
                                        voicekey_core::audio::SoundCue::Error,
                                    );
                                    emit_outcome(
                                        &outcome_tx,
                                        &overlay_tx_for_actor,
                                        &mut outcome_seq,
                                        "error",
                                        format!("Transcribe error: {e}"),
                                    );
                                    set_engine_state(
                                        &state_tx,
                                        &status_tx,
                                        &overlay_tx_for_actor,
                                        &mut state,
                                        EngineState::Idle,
                                    );
                                    continue;
                                }
                                Err(e) => {
                                    error!("Task join error: {e}");
                                    voicekey_core::audio::play_sound_cue(
                                        voicekey_core::audio::SoundCue::Error,
                                    );
                                    emit_outcome(
                                        &outcome_tx,
                                        &overlay_tx_for_actor,
                                        &mut outcome_seq,
                                        "error",
                                        "Transcription task failed",
                                    );
                                    set_engine_state(
                                        &state_tx,
                                        &status_tx,
                                        &overlay_tx_for_actor,
                                        &mut state,
                                        EngineState::Idle,
                                    );
                                    continue;
                                }
                            };
                            info!(
                                "Transcription completed in {:.2}s: '{}'",
                                t0.elapsed().as_secs_f64(),
                                result.text
                            );

                            if !result.text.trim().is_empty() {
                                // Use actor settings snapshot for debounce delay & LLM configuration
                                let settings_clone = settings.clone();
                                let text_to_transform = result.text.clone();
                                let needs_llm = settings_clone.llm_enabled
                                    || voicekey_core::llm::parse_spoken_command(&text_to_transform)
                                        .is_some();

                                let text_to_paste = if needs_llm {
                                    info!("State transition: Transcribing -> Refining (Smart Cleanup)");
                                    set_engine_state(
                                        &state_tx,
                                        &status_tx,
                                        &overlay_tx_for_actor,
                                        &mut state,
                                        EngineState::Refining,
                                    );

                                    let resolved_llm = if settings_clone.llm_provider != "custom" {
                                        if crate::llm_models::resolve_llm_model_path(
                                            &settings_clone.llm_model_id,
                                        )
                                        .is_some()
                                        {
                                            match crate::llm_runtime::global_runtime()
                                                .ensure_started(&settings_clone.llm_model_id)
                                                .await
                                            {
                                                Ok(ep) => {
                                                    Some((ep, settings_clone.llm_model_id.clone()))
                                                }
                                                Err(e) => {
                                                    warn!("Built-in AI runtime unavailable, using offline fallback: {e}");
                                                    None
                                                }
                                            }
                                        } else {
                                            None
                                        }
                                    } else {
                                        Some((
                                            settings_clone.llm_endpoint.clone(),
                                            settings_clone.llm_model.clone(),
                                        ))
                                    };

                                    tokio::task::spawn_blocking(move || {
                                        let forced_mode = if settings_clone.llm_enabled {
                                            match settings_clone.llm_transform_mode.as_str() {
                                                "auto" => Some(voicekey_core::llm::LlmTransformMode::SmartAuto),
                                                "bullets" => Some(voicekey_core::llm::LlmTransformMode::BulletPoints),
                                                "clean" => Some(voicekey_core::llm::LlmTransformMode::CleanTranscript),
                                                "professional" => Some(voicekey_core::llm::LlmTransformMode::ProfessionalTone),
                                                "casual" => Some(voicekey_core::llm::LlmTransformMode::CasualTone),
                                                "code" => Some(voicekey_core::llm::LlmTransformMode::VoiceToCode),
                                                _ => Some(voicekey_core::llm::LlmTransformMode::SmartAuto),
                                            }
                                        } else {
                                            None
                                        };

                                        let client = if let Some((endpoint, model)) = resolved_llm {
                                            let cfg = voicekey_core::llm::LlmConfig {
                                                enabled: true,
                                                endpoint,
                                                model,
                                                api_type: voicekey_core::llm::LlmApiType::OpenAiCompatible,
                                                timeout_ms: 15_000,
                                                temperature: 0.1,
                                                max_tokens: 512,
                                            };
                                            Some(voicekey_core::llm::HttpLlmClient::new(cfg))
                                        } else {
                                            None
                                        };

                                        voicekey_core::llm::process_with_llm(
                                            &text_to_transform,
                                            forced_mode,
                                            client.as_ref().map(|c| c as &dyn voicekey_core::llm::LlmClient),
                                        )
                                        .unwrap_or(text_to_transform)
                                    })
                                    .await
                                    .unwrap_or_else(|_| result.text.clone())
                                } else {
                                    text_to_transform
                                };

                                set_engine_state(
                                    &state_tx,
                                    &status_tx,
                                    &overlay_tx_for_actor,
                                    &mut state,
                                    EngineState::Pasting,
                                );
                                voicekey_core::audio::play_sound_cue(
                                    voicekey_core::audio::SoundCue::Complete,
                                );

                                let paste_text = text_to_paste.clone();
                                let delay_ms = settings.clipboard_delay_ms;
                                let preserve = settings.clipboard_preserve;
                                let paste_res = tokio::task::spawn_blocking(move || {
                                    ClipboardManager::paste_and_restore(
                                        &paste_text,
                                        preserve,
                                        delay_ms,
                                    )
                                })
                                .await;
                                info!("Auto-paste dispatch result: {:?}", paste_res);

                                match paste_res {
                                    Ok(Ok(())) => {
                                        let preview = if text_to_paste.chars().count() <= 50 {
                                            text_to_paste.clone()
                                        } else {
                                            let truncated: String =
                                                text_to_paste.chars().take(47).collect();
                                            format!("{truncated}...")
                                        };
                                        notify_desktop("2000", format!("Pasted: \"{}\"", preview));
                                        emit_outcome(
                                            &outcome_tx,
                                            &overlay_tx_for_actor,
                                            &mut outcome_seq,
                                            "pasted",
                                            "Done",
                                        );
                                    }
                                    Ok(Err(CoreError::Input(ref e))) => {
                                        warn!(
                                            "Keystroke injection failed after clipboard copy: {e}"
                                        );
                                        notify_desktop(
                                            "3500",
                                            "Copied to clipboard (press Ctrl+V to paste).".into(),
                                        );
                                        emit_outcome(
                                            &outcome_tx,
                                            &overlay_tx_for_actor,
                                            &mut outcome_seq,
                                            "copied_only",
                                            "Press Ctrl+V",
                                        );
                                    }
                                    Ok(Err(ref e)) => {
                                        error!("Clipboard paste failed: {e}");
                                        voicekey_core::audio::play_sound_cue(
                                            voicekey_core::audio::SoundCue::Error,
                                        );
                                        emit_outcome(
                                            &outcome_tx,
                                            &overlay_tx_for_actor,
                                            &mut outcome_seq,
                                            "error",
                                            "Clipboard error",
                                        );
                                    }
                                    Err(ref e) => {
                                        error!("Paste worker task failed: {e}");
                                        emit_outcome(
                                            &outcome_tx,
                                            &overlay_tx_for_actor,
                                            &mut outcome_seq,
                                            "error",
                                            "Paste task failed",
                                        );
                                    }
                                }
                            } else {
                                info!("Transcription produced empty text, nothing to paste.");
                                voicekey_core::audio::play_sound_cue(
                                    voicekey_core::audio::SoundCue::Error,
                                );
                                notify_desktop("3000", "No speech recognized in audio.".into());
                                emit_outcome(
                                    &outcome_tx,
                                    &overlay_tx_for_actor,
                                    &mut outcome_seq,
                                    "empty",
                                    "No speech recognized",
                                );
                            }

                            set_engine_state(
                                &state_tx,
                                &status_tx,
                                &overlay_tx_for_actor,
                                &mut state,
                                EngineState::Idle,
                            );
                        }
                        EngineState::Transcribing
                        | EngineState::Refining
                        | EngineState::Pasting => {
                            info!("Toggle received during {:?}; returning to Idle.", state);
                            current_session_id = current_session_id.wrapping_add(1);
                            let _ = partial_tx.send(String::new());
                            set_engine_state(
                                &state_tx,
                                &status_tx,
                                &overlay_tx_for_actor,
                                &mut state,
                                EngineState::Idle,
                            );
                        }
                    }
                }
                ActorCommand::Start | ActorCommand::Stop | ActorCommand::AutoCommit(_) => {
                    // Pre-normalized to Toggle or skipped before dispatch
                }
                ActorCommand::Cancel => {
                    current_session_id = current_session_id.wrapping_add(1);
                    let _ = partial_tx.send(String::new());
                    if state == EngineState::Recording {
                        info!("Recording cancelled by user.");
                        if let Some(rec) = active_recorder.take() {
                            let _ = tokio::task::spawn_blocking(move || {
                                let _ = rec.lock().unwrap_or_else(|p| p.into_inner()).stop();
                            })
                            .await;
                        }
                        set_engine_state(
                            &state_tx,
                            &status_tx,
                            &overlay_tx_for_actor,
                            &mut state,
                            EngineState::Idle,
                        );
                    }
                }
                ActorCommand::SetModel(new_model) => {
                    info!("Switched active Whisper model to: {}", new_model);
                    model_name = new_model;
                    status_tx.send_modify(|s| s.model = model_name.clone());
                    config_gen.fetch_add(1, Ordering::SeqCst);
                    let mut guard = cached_engine.lock().await;
                    *guard = None;
                }
                ActorCommand::UpdateSettings(new_settings) => {
                    info!(
                        "Actor received updated settings: model={}",
                        new_settings.active_model
                    );
                    if settings.active_model != new_settings.active_model
                        || settings.spoken_punctuation != new_settings.spoken_punctuation
                        || settings.custom_vocabulary != new_settings.custom_vocabulary
                    {
                        model_name = new_settings.active_model.clone();
                        config_gen.fetch_add(1, Ordering::SeqCst);
                        let mut guard = cached_engine.lock().await;
                        *guard = None;
                    }
                    settings = *new_settings;
                    status_tx.send_modify(|s| {
                        s.model = model_name.clone();
                        s.active_device = settings.audio_device.clone();
                    });
                }
                ActorCommand::ToggleMute | ActorCommand::SetMute(_) => {
                    is_muted = match cmd {
                        ActorCommand::ToggleMute => !is_muted,
                        ActorCommand::SetMute(muted) => muted,
                        _ => unreachable!(),
                    };
                    status_tx.send_modify(|s| s.is_muted = is_muted);
                    let _ = partial_tx.send(String::new());
                    info!("Microphone mute state changed: is_muted={}", is_muted);
                    if is_muted {
                        current_session_id = current_session_id.wrapping_add(1);
                        if state == EngineState::Recording {
                            if let Some(rec) = active_recorder.take() {
                                let _ = tokio::task::spawn_blocking(move || {
                                    let _ = rec.lock().unwrap_or_else(|p| p.into_inner()).stop();
                                })
                                .await;
                            }
                            set_engine_state(
                                &state_tx,
                                &status_tx,
                                &overlay_tx_for_actor,
                                &mut state,
                                EngineState::Idle,
                            );
                        }
                    }
                }
            }
        }
    });

    EngineHandle {
        cmd_tx,
        state_rx,
        status_rx,
        partial_text_rx: partial_rx,
        overlay_tx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_state_machine_initial_status() {
        let handle = spawn_actor_with_settings(crate::settings::SettingsPayload::default());
        let status = handle.get_status().await.expect("Expected status");
        assert_eq!(status.state, EngineState::Idle);
        assert_eq!(status.model, "base.en");
        assert!(!status.is_muted);
    }

    #[tokio::test]
    async fn test_state_machine_mute_toggle() {
        let handle = spawn_actor_with_settings(crate::settings::SettingsPayload::default());
        handle.toggle_mute().await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let status = handle.get_status().await.expect("Expected status");
        assert!(status.is_muted);

        handle.toggle_mute().await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let status2 = handle.get_status().await.expect("Expected status");
        assert!(!status2.is_muted);
    }

    #[tokio::test]
    async fn test_state_machine_model_selection() {
        let handle = spawn_actor_with_settings(crate::settings::SettingsPayload::default());
        handle.set_model("tiny.en".into()).await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let status = handle.get_status().await.expect("Expected status");
        assert_eq!(status.model, "tiny.en");
    }

    #[tokio::test]
    async fn test_update_settings_updates_device_and_model() {
        let handle = spawn_actor_with_settings(crate::settings::SettingsPayload::default());
        let updated = crate::settings::SettingsPayload {
            active_model: "small.en".into(),
            audio_device: Some("Studio Mic".into()),
            ..Default::default()
        };
        handle.update_settings(updated).await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let status = handle.get_status().await.expect("Expected status");
        assert_eq!(status.model, "small.en");
        assert_eq!(status.active_device.as_deref(), Some("Studio Mic"));
    }

    #[test]
    fn test_resolve_model_path_rejects_truncated_files() {
        let dir = std::env::temp_dir().join(format!("vk_model_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let tiny_bad = dir.join("tiny_corrupt.bin");
        std::fs::write(&tiny_bad, b"not a model").unwrap();
        assert_eq!(resolve_model_path(tiny_bad.to_str().unwrap()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
