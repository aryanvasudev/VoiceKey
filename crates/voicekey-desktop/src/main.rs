// Prevents additional console window on Windows in release
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod models;
mod settings;
mod state;
mod tray;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager};
use tracing::{error, info};

use crate::state::spawn_actor;
use crate::tray::setup_tray;
use voicekey_core::ipc::{IpcCommand, IpcResponse, IpcServer};

struct ManagedIpcServer(Mutex<Option<IpcServer>>);

fn main() {
    #[cfg(target_os = "linux")]
    {
        // On Linux GNOME/KDE Wayland, running under XWayland allows:
        // 1. True always-on-top (_NET_WM_STATE_ABOVE) overlay layering
        // 2. Custom window positioning without Wayland compositor centering overrides
        // 3. Undecorated transparent window without window titlebars
        if std::env::var_os("DISPLAY").is_some() && std::env::var_os("GDK_BACKEND").is_none() {
            std::env::set_var("GDK_BACKEND", "x11");
        }
    }

    tracing_subscriber::fmt::init();
    info!(
        "Starting VoiceKey Desktop Shell v{}",
        env!("CARGO_PKG_VERSION")
    );

    // Eagerly initialize hardware keystroke virtual keyboard
    voicekey_core::input::KeyInjector::init();

    let engine = spawn_actor();

    let engine_for_single_instance = engine.clone();
    let engine_for_setup = engine.clone();
    let engine_for_ipc = engine.clone();
    let engine_for_hotkey = engine.clone();
    let engine_for_state = engine.clone();

    let app = tauri::Builder::default()
        .manage(engine_for_state)
        .manage(ManagedIpcServer(Mutex::new(None)))
        .invoke_handler(tauri::generate_handler![
            crate::commands::get_engine_status,
            crate::commands::toggle_dictation,
            crate::commands::cancel_dictation,
            crate::commands::list_audio_devices,
            crate::commands::get_models_info,
            crate::commands::download_model,
            crate::commands::delete_model,
            crate::commands::get_recommended_model,
            crate::commands::get_settings,
            crate::commands::save_settings_cmd,
            crate::commands::open_settings_window,
            crate::commands::start_drag,
            crate::commands::get_overlay_position,
            crate::commands::save_overlay_position,
            crate::commands::hide_overlay,
            crate::commands::test_llm_connection,
        ])
        .plugin(tauri_plugin_single_instance::init(
            move |app, argv, _cwd| {
                if argv.iter().any(|arg| arg == "--settings") {
                    info!("Second instance requested Settings window.");
                    if let Some(win) = app.get_webview_window("settings") {
                        let _ = win.show();
                        let _ = win.set_focus();
                    }
                    return;
                }
                info!("Second instance detected! Triggering dictation toggle.");
                voicekey_core::KeyInjector::remember_active_window();
                engine_for_single_instance.try_toggle();
            },
        ))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .plugin({
            let hotkey_held = Arc::new(AtomicBool::new(false));
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |_app, _shortcut, event| {
                    let settings = crate::settings::get_cached_settings();
                    let is_hold_to_talk = settings.hotkey_mode == "hold_to_talk";

                    match event.state() {
                        tauri_plugin_global_shortcut::ShortcutState::Pressed => {
                            if hotkey_held.swap(true, Ordering::SeqCst) {
                                return;
                            }
                            voicekey_core::KeyInjector::remember_active_window();
                            if is_hold_to_talk {
                                engine_for_hotkey.try_start();
                            } else {
                                engine_for_hotkey.try_toggle();
                            }
                        }
                        tauri_plugin_global_shortcut::ShortcutState::Released => {
                            hotkey_held.store(false, Ordering::SeqCst);
                            if is_hold_to_talk {
                                engine_for_hotkey.try_stop();
                            }
                        }
                    }
                })
                .build()
        })
        .on_window_event(|window, event| {
            // Keep hidden Settings window alive when closed via OS titlebar button.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "settings" {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .setup(move |app| {
            let handle = app.handle();

            let initial_settings = crate::settings::load_settings();
            crate::commands::register_configured_shortcuts(handle, &initial_settings.hotkey_binding);

            let args: Vec<String> = std::env::args().collect();
            let open_settings_arg = args.iter().any(|arg| arg == "--settings");
            let minimized_arg = args.iter().any(|arg| arg == "--minimized");
            if open_settings_arg || (!minimized_arg && !crate::models::has_any_model_on_disk()) {
                if let Some(win) = handle.get_webview_window("settings") {
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            }

            let hide_gen = Arc::new(AtomicU64::new(0));

            // Single owner watching state transitions to show/hide overlay consistently
            let app_handle_for_state_watcher = app.handle().clone();
            let hide_gen_for_state = Arc::clone(&hide_gen);
            let mut state_rx = engine_for_setup.subscribe_state();
            tauri::async_runtime::spawn(async move {
                let mut prev_state = *state_rx.borrow();
                while state_rx.changed().await.is_ok() {
                    let cur_state = *state_rx.borrow();
                    let _ = app_handle_for_state_watcher.emit(
                        "engine-state-changed",
                        format!("{cur_state:?}").to_lowercase(),
                    );
                    if let Some(win) = app_handle_for_state_watcher.get_webview_window("overlay") {
                        match cur_state {
                            crate::state::EngineState::Recording => {
                                hide_gen_for_state.fetch_add(1, Ordering::SeqCst);
                                if prev_state == crate::state::EngineState::Idle {
                                    crate::commands::show_overlay_window(&win);
                                }
                            }
                            crate::state::EngineState::Transcribing
                            | crate::state::EngineState::Pasting => {
                                hide_gen_for_state.fetch_add(1, Ordering::SeqCst);
                            }
                            crate::state::EngineState::Idle => {
                                let delay_ms = match prev_state {
                                    crate::state::EngineState::Pasting => 1300,
                                    crate::state::EngineState::Transcribing => 2000,
                                    _ => 0,
                                };
                                if delay_ms == 0 {
                                    crate::commands::save_valid_overlay_position(&win);
                                    let _ = win.hide();
                                } else {
                                    let token =
                                        hide_gen_for_state.fetch_add(1, Ordering::SeqCst) + 1;
                                    let gen_ref = Arc::clone(&hide_gen_for_state);
                                    let win_clone = win.clone();
                                    tauri::async_runtime::spawn(async move {
                                        tokio::time::sleep(std::time::Duration::from_millis(
                                            delay_ms,
                                        ))
                                        .await;
                                        if gen_ref.load(Ordering::SeqCst) == token {
                                            crate::commands::save_valid_overlay_position(&win_clone);
                                            let _ = win_clone.hide();
                                        }
                                    });
                                }
                            }
                        }
                    }
                    prev_state = cur_state;
                }
            });

            // Background watcher for partial streaming transcripts
            let app_handle_for_partial = app.handle().clone();
            let mut partial_rx = engine_for_setup.subscribe_partial_text();
            tauri::async_runtime::spawn(async move {
                while partial_rx.changed().await.is_ok() {
                    let text = partial_rx.borrow().clone();
                    let _ = app_handle_for_partial.emit("stream-partial-transcript", text);
                }
            });

            // Background watcher for dictation outcomes (pasted, copied_only, no_model, error, etc.)
            let app_handle_for_outcome = app.handle().clone();
            let hide_gen_for_outcome = Arc::clone(&hide_gen);
            let mut outcome_rx = engine_for_setup.subscribe_outcome();
            tauri::async_runtime::spawn(async move {
                while outcome_rx.changed().await.is_ok() {
                    let maybe_outcome = outcome_rx.borrow().1.clone();
                    if let Some(outcome) = maybe_outcome {
                        let is_no_model = outcome.status == "no_model";
                        let is_idle_alert =
                            is_no_model || outcome.status == "error" || outcome.status == "mic_silent";
                        let _ = app_handle_for_outcome.emit("dictation-result", &outcome);

                        if is_idle_alert {
                            if let Some(win) =
                                app_handle_for_outcome.get_webview_window("overlay")
                            {
                                let token =
                                    hide_gen_for_outcome.fetch_add(1, Ordering::SeqCst) + 1;
                                crate::commands::show_overlay_window(&win);
                                let gen_ref = Arc::clone(&hide_gen_for_outcome);
                                tauri::async_runtime::spawn(async move {
                                    tokio::time::sleep(std::time::Duration::from_millis(2400))
                                        .await;
                                    if gen_ref.load(Ordering::SeqCst) == token {
                                        crate::commands::save_valid_overlay_position(&win);
                                        let _ = win.hide();
                                    }
                                });
                            }
                        }

                        if is_no_model {
                            if let Some(settings_win) =
                                app_handle_for_outcome.get_webview_window("settings")
                            {
                                let _ = settings_win.show();
                                let _ = settings_win.set_focus();
                            }
                        }
                    }
                }
            });

            let eng = engine_for_setup.clone();
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                setup_tray(handle, eng)
            })) {
                Ok(Ok(tray_ctrl)) => {
                    app.manage(tray_ctrl);
                    info!("VoiceKey System Tray initialized successfully.");
                }
                Ok(Err(e)) => tracing::warn!("Failed to initialize system tray: {e}"),
                Err(_) => tracing::warn!(
                    "System tray unavailable (libayatana-appindicator3 not found). Continuing with floating overlay."
                ),
            }

            // Start local IPC Server for CLI and shortcut integration
            let engine_ipc = engine_for_ipc.clone();
            match IpcServer::start(move |cmd| {
                let engine = engine_ipc.clone();
                match cmd {
                    IpcCommand::Toggle => {
                        voicekey_core::KeyInjector::remember_active_window();
                        engine.try_toggle();
                        IpcResponse::Ok
                    }
                    IpcCommand::Start => {
                        voicekey_core::KeyInjector::remember_active_window();
                        engine.try_start();
                        IpcResponse::Ok
                    }
                    IpcCommand::Stop => {
                        engine.try_stop();
                        IpcResponse::Ok
                    }
                    IpcCommand::Cancel => {
                        tauri::async_runtime::spawn(async move {
                            engine.cancel().await;
                        });
                        IpcResponse::Ok
                    }
                    IpcCommand::Status => {
                        let s = *engine.subscribe_state().borrow();
                        IpcResponse::State(format!("{s:?}").to_lowercase())
                    }
                }
            }) {
                Ok(srv) => {
                    info!(
                        "Desktop IPC server listening on: {}",
                        srv.socket_path().display()
                    );
                    if let Some(managed) = app.try_state::<ManagedIpcServer>() {
                        *managed.0.lock().unwrap_or_else(|p| p.into_inner()) = Some(srv);
                    }
                }
                Err(e) => {
                    error!("Failed to start desktop IPC server: {e}");
                }
            };

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Error while building VoiceKey desktop application");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(managed) = app_handle.try_state::<ManagedIpcServer>() {
                let _ = managed.0.lock().unwrap_or_else(|p| p.into_inner()).take();
            }
        }
    });
}
