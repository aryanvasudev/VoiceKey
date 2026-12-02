//! Desktop and engine configuration settings persistence.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::{LazyLock, RwLock};
use tracing::info;

static SETTINGS_CACHE: LazyLock<RwLock<Option<SettingsPayload>>> =
    LazyLock::new(|| RwLock::new(None));

/// Settings payload passed between frontend and backend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsPayload {
    pub audio_device: Option<String>,
    pub active_model: String,
    pub spoken_punctuation: bool,
    pub hotkey_mode: String,
    #[serde(default = "default_hotkey_binding")]
    pub hotkey_binding: String,
    pub clipboard_preserve: bool,
    pub clipboard_delay_ms: u64,
    pub custom_vocabulary: Vec<String>,
    pub launch_at_startup: bool,
    #[serde(default)]
    pub overlay_x: Option<f64>,
    #[serde(default)]
    pub overlay_y: Option<f64>,
    #[serde(default)]
    pub llm_enabled: bool,
    #[serde(default = "default_llm_provider")]
    pub llm_provider: String,
    #[serde(default = "default_llm_model_id")]
    pub llm_model_id: String,
    #[serde(default = "default_llm_endpoint")]
    pub llm_endpoint: String,
    #[serde(default = "default_llm_model")]
    pub llm_model: String,
    #[serde(default = "default_llm_mode")]
    pub llm_transform_mode: String,
    #[serde(default = "default_true")]
    pub streaming_enabled: bool,
    #[serde(default)]
    pub auto_commit_silence: bool,
    #[serde(default = "default_silence_timeout")]
    pub silence_timeout_ms: u32,
}

fn default_true() -> bool {
    true
}

fn default_hotkey_binding() -> String {
    "Ctrl+Shift+Space".into()
}

fn default_silence_timeout() -> u32 {
    800
}

fn default_llm_provider() -> String {
    "builtin".into()
}

fn default_llm_model_id() -> String {
    "qwen2.5-0.5b".into()
}

fn default_llm_endpoint() -> String {
    "http://127.0.0.1:11434".into()
}

fn default_llm_model() -> String {
    "qwen2.5:0.5b".into()
}

fn default_llm_mode() -> String {
    "auto".into()
}

impl Default for SettingsPayload {
    fn default() -> Self {
        Self {
            audio_device: None,
            active_model: "base.en".into(),
            spoken_punctuation: true,
            hotkey_mode: "toggle".into(),
            hotkey_binding: default_hotkey_binding(),
            clipboard_preserve: true,
            #[cfg(target_os = "windows")]
            clipboard_delay_ms: 600,
            #[cfg(not(target_os = "windows"))]
            clipboard_delay_ms: 300,
            custom_vocabulary: vec![
                "VoiceKey".into(),
                "Rust".into(),
                "Tauri".into(),
                "API".into(),
                "async".into(),
                "Kubernetes".into(),
            ],
            launch_at_startup: false,
            overlay_x: None,
            overlay_y: None,
            llm_enabled: false,
            llm_provider: default_llm_provider(),
            llm_model_id: default_llm_model_id(),
            llm_endpoint: default_llm_endpoint(),
            llm_model: default_llm_model(),
            llm_transform_mode: default_llm_mode(),
            streaming_enabled: true,
            auto_commit_silence: false,
            silence_timeout_ms: 800,
        }
    }
}

/// Resolve the configuration file path on disk (~/.config/voicekey/desktop_config.json).
pub fn get_config_path() -> PathBuf {
    if let Some(override_dir) = std::env::var_os("VOICEKEY_CONFIG_DIR") {
        let dir = PathBuf::from(override_dir);
        if !dir.as_os_str().is_empty() {
            return dir.join("desktop_config.json");
        }
    }
    if let Some(cfg) = dirs::config_dir() {
        return cfg.join("voicekey").join("desktop_config.json");
    }
    std::env::temp_dir()
        .join("voicekey")
        .join("desktop_config.json")
}

/// Sanitize bounds and defaults on user configuration.
pub fn normalize_settings(settings: &mut SettingsPayload) {
    if settings.active_model.trim().is_empty() {
        settings.active_model = "base.en".into();
    }
    if settings.hotkey_binding.trim().is_empty() {
        settings.hotkey_binding = default_hotkey_binding();
    } else {
        settings.hotkey_binding = settings.hotkey_binding.trim().to_string();
    }
    settings.clipboard_delay_ms = settings.clipboard_delay_ms.clamp(100, 10_000);
    settings.silence_timeout_ms = settings.silence_timeout_ms.clamp(200, 10_000);
    if settings.llm_provider.trim() != "custom" {
        settings.llm_provider = default_llm_provider();
    }
    if settings.llm_model_id.trim().is_empty() {
        settings.llm_model_id = default_llm_model_id();
    }
    if settings.llm_endpoint.trim().is_empty() {
        settings.llm_endpoint = default_llm_endpoint();
    }
    if settings.llm_model.trim().is_empty() {
        settings.llm_model = default_llm_model();
    }
    if let (Some(x), Some(y)) = (settings.overlay_x, settings.overlay_y) {
        if !x.is_finite()
            || !y.is_finite()
            || x <= -16384.0
            || y <= -16384.0
            || x >= 65536.0
            || y >= 65536.0
        {
            settings.overlay_x = None;
            settings.overlay_y = None;
        }
    } else {
        settings.overlay_x = None;
        settings.overlay_y = None;
    }
}

/// Read settings directly from disk without updating or consulting the in-memory cache.
pub fn load_settings_from_disk() -> SettingsPayload {
    let path = get_config_path();
    if path.exists() {
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(mut settings) = serde_json::from_str::<SettingsPayload>(&content) {
                normalize_settings(&mut settings);
                return settings;
            }
        }
    }
    SettingsPayload::default()
}

/// Load settings from in-memory cache (initializing from disk on first read).
pub fn get_cached_settings() -> SettingsPayload {
    if let Ok(guard) = SETTINGS_CACHE.read() {
        if let Some(ref cached) = *guard {
            return cached.clone();
        }
    }
    let loaded = load_settings_from_disk();
    if let Ok(mut guard) = SETTINGS_CACHE.write() {
        if guard.is_none() {
            *guard = Some(loaded.clone());
        }
        return guard.as_ref().cloned().unwrap_or(loaded);
    }
    loaded
}

/// Load settings from disk (if `VOICEKEY_CONFIG_DIR` is overridden or cache uninitialized) and refresh cache.
pub fn load_settings() -> SettingsPayload {
    let loaded = load_settings_from_disk();
    if let Ok(mut guard) = SETTINGS_CACHE.write() {
        *guard = Some(loaded.clone());
    }
    loaded
}

/// Save settings payload atomically to disk and refresh the in-memory cache.
pub fn save_settings(settings: &SettingsPayload) -> Result<(), String> {
    let mut sanitized = settings.clone();
    normalize_settings(&mut sanitized);
    let path = get_config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "Failed to create configuration directory {}: {e}",
                parent.display()
            )
        })?;
    }

    let json = serde_json::to_string_pretty(&sanitized)
        .map_err(|e| format!("Failed to serialize settings: {e}"))?;

    let tmp_path = path.with_extension("json.tmp");
    if fs::write(&tmp_path, &json).is_ok() {
        if fs::rename(&tmp_path, &path).is_err() {
            let _ = fs::remove_file(&tmp_path);
            fs::write(&path, &json).map_err(|e| {
                format!("Failed to write configuration file {}: {e}", path.display())
            })?;
        }
    } else {
        fs::write(&path, &json)
            .map_err(|e| format!("Failed to write configuration file {}: {e}", path.display()))?;
    }

    if let Ok(mut guard) = SETTINGS_CACHE.write() {
        *guard = Some(sanitized);
    }

    info!("Settings persisted successfully to {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_serialization_roundtrip() {
        let original = SettingsPayload::default();
        let json = serde_json::to_string(&original).unwrap();
        let deserialized: SettingsPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.active_model, original.active_model);
        assert_eq!(deserialized.hotkey_binding, "Ctrl+Shift+Space");
        assert_eq!(deserialized.clipboard_delay_ms, original.clipboard_delay_ms);
        assert!(deserialized.spoken_punctuation);
        assert!(!deserialized.llm_enabled);
        assert_eq!(deserialized.llm_model, "qwen2.5:0.5b");
        assert_eq!(deserialized.llm_endpoint, "http://127.0.0.1:11434");
        assert!(deserialized.streaming_enabled);
        assert!(!deserialized.auto_commit_silence);
        assert_eq!(deserialized.silence_timeout_ms, 800);
    }

    #[test]
    fn test_shortcut_parsing() {
        use std::str::FromStr;
        use tauri_plugin_global_shortcut::Shortcut;
        for s in [
            "Ctrl+Shift+Space",
            "ctrl+shift+space",
            "F9",
            "f9",
            "Ctrl+Shift+V",
            "Alt+Space",
            "Alt+Z",
        ] {
            let parsed = Shortcut::from_str(s);
            assert!(parsed.is_ok(), "Failed to parse {}: {:?}", s, parsed.err());
        }
    }

    #[test]
    fn test_normalize_settings_resets_corrupted_windows_minimized_coords() {
        let mut s = SettingsPayload {
            overlay_x: Some(-32000.0),
            overlay_y: Some(-32000.0),
            ..Default::default()
        };
        normalize_settings(&mut s);
        assert_eq!(s.overlay_x, None);
        assert_eq!(s.overlay_y, None);

        let mut valid = SettingsPayload {
            overlay_x: Some(400.0),
            overlay_y: Some(32.0),
            ..Default::default()
        };
        normalize_settings(&mut valid);
        assert_eq!(valid.overlay_x, Some(400.0));
        assert_eq!(valid.overlay_y, Some(32.0));
    }
}
