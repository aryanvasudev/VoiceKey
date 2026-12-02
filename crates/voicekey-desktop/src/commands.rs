//! Tauri IPC Commands invoked by the floating overlay and settings UI.

use std::sync::Arc;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_autostart::ManagerExt;
use tracing::info;

use crate::models::{
    check_model_on_disk, delete_model_from_disk, download_model_with_progress,
    get_available_presets, recommend_model, ModelInfoDto, RecommendedModelDto,
};
use crate::settings::{
    get_cached_settings, load_settings, normalize_settings, save_settings as persist_settings,
    SettingsPayload,
};
use crate::state::{EngineHandle, EngineStatus};
use crate::tray::TrayController;
use voicekey_core::audio::AudioCaptureManager;
use voicekey_core::LlmClient;

/// DTO for audio input devices.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AudioDeviceDto {
    pub name: String,
    pub is_default: bool,
    pub channels: u16,
    pub sample_rate: u32,
}

#[tauri::command]
pub async fn get_engine_status(engine: State<'_, EngineHandle>) -> Result<EngineStatus, String> {
    engine
        .get_status()
        .await
        .ok_or_else(|| "Failed to query engine status".into())
}

#[tauri::command]
pub async fn toggle_dictation(engine: State<'_, EngineHandle>) -> Result<(), String> {
    engine.toggle().await;
    Ok(())
}

#[tauri::command]
pub async fn cancel_dictation(
    app: AppHandle,
    engine: State<'_, EngineHandle>,
) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("overlay") {
        save_valid_overlay_position(&win);
        let _ = win.hide();
    }
    engine.cancel().await;
    Ok(())
}

#[tauri::command]
pub fn list_audio_devices() -> Result<Vec<AudioDeviceDto>, String> {
    let mgr = AudioCaptureManager::new();
    let devices = mgr
        .list_input_devices()
        .map_err(|e| format!("Failed to list devices: {e}"))?;

    Ok(devices
        .into_iter()
        .map(|d| AudioDeviceDto {
            name: d.name,
            is_default: d.is_default,
            channels: d.channels,
            sample_rate: d.default_sample_rate,
        })
        .collect())
}

#[tauri::command]
pub async fn get_models_info(engine: State<'_, EngineHandle>) -> Result<Vec<ModelInfoDto>, String> {
    let presets = get_available_presets();
    let status = engine.get_status().await;
    let active_model = status
        .as_ref()
        .map(|s| s.model.as_str())
        .unwrap_or("base.en");
    let rec = recommend_model();

    let mut result = Vec::new();
    for p in presets {
        let (is_downloaded, size_mb) = match check_model_on_disk(&p.filename) {
            Some((_, mb)) => (true, mb),
            None => (false, p.size_bytes as f64 / 1_048_576.0),
        };

        result.push(ModelInfoDto {
            id: p.id.clone(),
            name: p.name,
            filename: p.filename,
            is_downloaded,
            size_mb,
            description: p.description,
            is_active: p.id == active_model,
            is_recommended: p.id == rec.model_id,
        });
    }

    Ok(result)
}

#[tauri::command]
pub async fn download_model(app: AppHandle, model_id: String) -> Result<String, String> {
    let path = download_model_with_progress(app, model_id).await?;
    Ok(path.display().to_string())
}

#[tauri::command]
pub async fn delete_model(
    app: AppHandle,
    engine: State<'_, EngineHandle>,
    model_id: String,
) -> Result<(), String> {
    delete_model_from_disk(&model_id)?;

    let mut settings = load_settings();
    if settings.active_model == model_id {
        let next_model = get_available_presets()
            .into_iter()
            .find(|p| p.id != model_id && check_model_on_disk(&p.filename).is_some())
            .map(|p| p.id)
            .unwrap_or_else(|| "base.en".to_string());
        settings.active_model = next_model.clone();
        let _ = persist_settings(&settings);
        engine.update_settings(settings.clone()).await;
        if let Some(tray) = app.try_state::<Arc<TrayController>>() {
            tray.update_active_model(&next_model);
        }
    }
    Ok(())
}

#[tauri::command]
pub fn get_recommended_model() -> RecommendedModelDto {
    recommend_model()
}

#[tauri::command]
pub fn get_settings() -> SettingsPayload {
    load_settings()
}

#[tauri::command]
pub async fn save_settings_cmd(
    app: AppHandle,
    engine: State<'_, EngineHandle>,
    mut settings: SettingsPayload,
) -> Result<(), String> {
    // Preserve latest dragged overlay coordinates if the settings UI snapshot lacks them.
    let existing = get_cached_settings();
    if settings.overlay_x.is_none() || settings.overlay_y.is_none() {
        settings.overlay_x = existing.overlay_x;
        settings.overlay_y = existing.overlay_y;
    }

    normalize_settings(&mut settings);

    // 1. Update active model and settings in engine actor
    engine.update_settings(settings.clone()).await;

    if !settings.llm_enabled
        || settings.llm_provider != "builtin"
        || existing.llm_model_id != settings.llm_model_id
    {
        crate::llm_runtime::global_runtime().stop();
    }

    // 2. Sync tray radio checkmarks and autostart status
    if let Some(tray) = app.try_state::<Arc<TrayController>>() {
        tray.update_active_model(&settings.active_model);
        tray.update_autostart(settings.launch_at_startup);
    }

    let autolaunch = app.autolaunch();
    if settings.launch_at_startup {
        let _ = autolaunch.enable();
    } else {
        let _ = autolaunch.disable();
    }

    // 3. Update global shortcuts
    register_configured_shortcuts(&app, &settings.hotkey_binding);

    // 4. Persist to disk
    persist_settings(&settings)?;
    info!("Saved settings and updated active engine configuration.");
    Ok(())
}

/// Register the configured global hotkey, falling back only when primary registration fails.
pub fn register_configured_shortcuts(app: &AppHandle, primary_binding: &str) {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
    let global_shortcut = app.global_shortcut();
    let _ = global_shortcut.unregister_all();

    let primary = primary_binding.trim();
    if let Ok(sc) = primary.parse::<Shortcut>() {
        match global_shortcut.register(sc) {
            Ok(_) => {
                info!("Registered primary global shortcut: {primary}");
                return;
            }
            Err(e) => tracing::warn!("Failed to register primary shortcut '{primary}': {e}"),
        }
    } else {
        tracing::warn!("Could not parse primary shortcut: '{primary}'");
    }

    for fallback in ["ctrl+shift+space", "f9"] {
        if !primary.eq_ignore_ascii_case(fallback) {
            if let Ok(sc) = fallback.parse::<Shortcut>() {
                if global_shortcut.register(sc).is_ok() {
                    info!("Registered fallback global shortcut: {fallback}");
                    return;
                }
            }
        }
    }
}

#[tauri::command]
pub async fn open_settings_window(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.show();
        let _ = win.set_focus();
    }
    Ok(())
}

#[tauri::command]
pub fn start_drag(window: tauri::WebviewWindow) -> Result<(), String> {
    window.start_dragging().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_overlay_position(window: tauri::WebviewWindow) -> Result<Option<(f64, f64)>, String> {
    if let Ok(pos) = window.outer_position() {
        if let Ok(scale) = window.scale_factor() {
            let logical_x = pos.x as f64 / scale;
            let logical_y = pos.y as f64 / scale;
            return Ok(Some((logical_x, logical_y)));
        }
    }
    Ok(None)
}

#[tauri::command]
pub async fn save_overlay_position(
    _engine: State<'_, EngineHandle>,
    x: f64,
    y: f64,
) -> Result<(), String> {
    if x.is_finite() && y.is_finite() && x > -16384.0 && y > -16384.0 {
        let mut settings = load_settings();
        if settings.overlay_x != Some(x) || settings.overlay_y != Some(y) {
            settings.overlay_x = Some(x);
            settings.overlay_y = Some(y);
            let _ = persist_settings(&settings);
            info!("Saved overlay window position: ({:.1}, {:.1})", x, y);
        }
    }
    Ok(())
}

/// Persist the overlay's current logical position only when visible and within valid bounds.
pub fn save_valid_overlay_position(win: &tauri::WebviewWindow) {
    if !win.is_visible().unwrap_or(false) {
        return;
    }
    if let Ok(pos) = win.outer_position() {
        if let Ok(scale) = win.scale_factor() {
            let logical_x = pos.x as f64 / scale;
            let logical_y = pos.y as f64 / scale;
            if logical_x.is_finite()
                && logical_y.is_finite()
                && logical_x > -16384.0
                && logical_y > -16384.0
                && logical_x < 65536.0
                && logical_y < 65536.0
                && (logical_x != 0.0 || logical_y != 0.0)
            {
                let mut settings = get_cached_settings();
                if settings.overlay_x != Some(logical_x) || settings.overlay_y != Some(logical_y) {
                    settings.overlay_x = Some(logical_x);
                    settings.overlay_y = Some(logical_y);
                    let _ = persist_settings(&settings);
                }
            }
        }
    }
}

/// Reliably show and pin the floating overlay window at the user's chosen saved coordinates.
/// Prevents window managers (e.g. GNOME Mutter on Wayland/XWayland) from resetting position near cursor.
pub fn show_overlay_window(win: &tauri::WebviewWindow) {
    let settings = get_cached_settings();
    let (mut target_x, mut target_y) =
        if let (Some(x), Some(y)) = (settings.overlay_x, settings.overlay_y) {
            if x.is_finite()
                && y.is_finite()
                && x > -16384.0
                && y > -16384.0
                && x < 65536.0
                && y < 65536.0
            {
                (x, y)
            } else {
                (100.0, 32.0)
            }
        } else if let Ok(Some(monitor)) = win.current_monitor() {
            let size = monitor.size();
            let scale = monitor.scale_factor();
            let mon_w = size.width as f64 / scale;
            let win_w = 312.0;
            let x = ((mon_w - win_w) / 2.0).max(0.0);
            let y = 32.0;
            (x, y)
        } else {
            (100.0, 32.0)
        };

    if let Ok(Some(monitor)) = win.current_monitor() {
        let size = monitor.size();
        let mpos = monitor.position();
        let scale = monitor.scale_factor();
        let mon_x = mpos.x as f64 / scale;
        let mon_y = mpos.y as f64 / scale;
        let mon_w = size.width as f64 / scale;
        let mon_h = size.height as f64 / scale;
        let max_x = (mon_x + mon_w - 312.0).max(mon_x);
        let max_y = (mon_y + mon_h - 44.0).max(mon_y);
        target_x = target_x.clamp(mon_x, max_x);
        target_y = target_y.clamp(mon_y, max_y);
    }

    let pos = tauri::Position::Logical(tauri::LogicalPosition {
        x: target_x,
        y: target_y,
    });

    // 1. Pre-configure position and non-activating window style prior to show
    let _ = win.set_position(pos);
    let _ = win.set_focusable(false);

    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST,
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW,
        };
        if let Ok(hwnd) = win.hwnd() {
            unsafe {
                let ex = GetWindowLongPtrW(hwnd.0 as _, GWL_EXSTYLE);
                SetWindowLongPtrW(
                    hwnd.0 as _,
                    GWL_EXSTYLE,
                    ex | (WS_EX_NOACTIVATE as isize) | (WS_EX_TOOLWINDOW as isize),
                );
                SetWindowPos(
                    hwnd.0 as _,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    // 2. Map window and assert always-on-top without stealing focus.
    // Call win.show() alongside Win32 SW_SHOWNOACTIVATE so tao's internal
    // WindowFlags::VISIBLE stays true and subsequent win.hide() calls take effect.
    let _ = win.show();
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
        if let Ok(hwnd) = win.hwnd() {
            unsafe {
                ShowWindow(hwnd.0 as _, SW_SHOWNOACTIVATE);
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = win.set_always_on_top(true);
    }

    let _ = win.set_position(pos);

    // 4. Debounce check after window manager has completed X11/Wayland MapRequest
    let win_clone = win.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        let _ = win_clone.set_position(pos);
    });
}

/// Reliably hide the floating overlay window and persist its last valid coordinates.
pub fn hide_overlay_window(win: &tauri::WebviewWindow) {
    save_valid_overlay_position(win);
    let _ = win.hide();
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindowVisible, ShowWindow, SW_HIDE};
        if let Ok(hwnd) = win.hwnd() {
            unsafe {
                if IsWindowVisible(hwnd.0 as _) != 0 {
                    ShowWindow(hwnd.0 as _, SW_HIDE);
                }
            }
        }
    }
}

#[tauri::command]
pub fn hide_overlay(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("overlay") {
        hide_overlay_window(&win);
    }
    Ok(())
}

#[tauri::command]
pub async fn test_llm_connection(endpoint: String, model: Option<String>) -> Result<bool, String> {
    let model_name = model
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| get_cached_settings().llm_model);
    tokio::task::spawn_blocking(move || {
        let cfg = voicekey_core::llm::LlmConfig {
            enabled: true,
            endpoint,
            model: model_name,
            api_type: voicekey_core::llm::LlmApiType::OpenAiCompatible,
            timeout_ms: 1500,
            temperature: 0.1,
            max_tokens: 16,
        };
        let client = voicekey_core::llm::HttpLlmClient::new(cfg);
        client.is_available()
    })
    .await
    .map_err(|e| format!("Failed to test LLM connection: {e}"))
}

#[tauri::command]
pub fn get_llm_models_info() -> Vec<crate::llm_models::LlmModelInfoDto> {
    let settings = get_cached_settings();
    crate::llm_models::get_llm_models_info(&settings.llm_model_id)
}

#[tauri::command]
pub async fn download_llm_model(app: AppHandle, model_id: String) -> Result<String, String> {
    let path = crate::llm_models::download_llm_model(app, model_id.clone()).await?;
    let settings = get_cached_settings();
    if settings.llm_enabled
        && settings.llm_provider == "builtin"
        && settings.llm_model_id == model_id
    {
        let _ = crate::llm_runtime::global_runtime()
            .ensure_started(&model_id)
            .await;
    }
    Ok(path.display().to_string())
}

#[tauri::command]
pub fn cancel_llm_download(model_id: String) -> Result<(), String> {
    crate::llm_models::cancel_llm_download(&model_id);
    Ok(())
}

#[tauri::command]
pub fn delete_llm_model(model_id: String) -> Result<(), String> {
    let status = crate::llm_runtime::global_runtime().status();
    if status.running && status.model_id.as_deref() == Some(model_id.as_str()) {
        crate::llm_runtime::global_runtime().stop();
    }
    crate::llm_models::delete_llm_model(&model_id)
}

#[tauri::command]
pub fn get_app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[tauri::command]
pub fn get_llm_runtime_status() -> crate::llm_runtime::LlmRuntimeStatus {
    crate::llm_runtime::global_runtime().status()
}
