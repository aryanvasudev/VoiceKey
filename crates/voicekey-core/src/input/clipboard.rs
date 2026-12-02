#[cfg(not(target_os = "android"))]
use arboard::Clipboard;
#[cfg(not(target_os = "android"))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(target_os = "android"))]
#[cfg(not(target_os = "android"))]
use std::sync::Mutex;
#[cfg(not(target_os = "android"))]
use std::thread;
#[cfg(not(target_os = "android"))]
use std::time::Duration;

use crate::error::CoreError;
#[cfg(not(target_os = "android"))]
use crate::input::injector::KeyInjector;
use crate::input::terminal::is_active_window_terminal;

#[cfg(not(target_os = "android"))]
static PERSISTENT_CLIPBOARD: Mutex<Option<Clipboard>> = Mutex::new(None);
#[cfg(not(target_os = "android"))]
static PASTE_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Clipboard manager handling copy, paste, and atomic state restoration.
pub struct ClipboardManager;

impl ClipboardManager {
    #[cfg(not(target_os = "android"))]
    fn get_arboard_text() -> Result<String, CoreError> {
        let mut last_err = None;
        for attempt in 0..4 {
            let mut guard = PERSISTENT_CLIPBOARD
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if guard.is_none() {
                *guard = Clipboard::new().ok();
            }
            if let Some(ref mut cb) = *guard {
                match cb.get_text() {
                    Ok(text) => return Ok(text),
                    Err(e) => {
                        // Drop potentially stale X11/Win32 clipboard handle so next attempt recreates it
                        *guard = None;
                        last_err = Some(format!("Failed to read clipboard via arboard: {e}"));
                    }
                }
            } else {
                last_err = Some("Clipboard backend unavailable".into());
            }
            drop(guard);
            if attempt < 3 {
                thread::sleep(Duration::from_millis(15));
            }
        }
        Err(CoreError::Clipboard(
            last_err.unwrap_or_else(|| "Clipboard backend unavailable".into()),
        ))
    }

    #[cfg(not(target_os = "android"))]
    fn set_arboard_text(text: &str) -> Result<(), CoreError> {
        let mut last_err = None;
        for attempt in 0..4 {
            let mut guard = PERSISTENT_CLIPBOARD
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if guard.is_none() {
                *guard = Clipboard::new().ok();
            }
            if let Some(ref mut cb) = *guard {
                match cb.set_text(text) {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        *guard = None;
                        last_err = Some(format!("Failed to write clipboard via arboard: {e}"));
                    }
                }
            } else {
                last_err = Some("Clipboard backend unavailable".into());
            }
            drop(guard);
            if attempt < 3 {
                thread::sleep(Duration::from_millis(15));
            }
        }
        Err(CoreError::Clipboard(
            last_err.unwrap_or_else(|| "Clipboard backend unavailable".into()),
        ))
    }

    #[cfg(target_os = "linux")]
    fn wayland_get_text() -> Option<String> {
        std::env::var_os("WAYLAND_DISPLAY")?;
        let mut child = std::process::Command::new("wl-paste")
            .args(["--no-newline"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;

        let deadline = std::time::Instant::now() + Duration::from_millis(350);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        return None;
                    }
                    use std::io::Read;
                    let mut out = Vec::new();
                    if let Some(mut stdout) = child.stdout.take() {
                        let _ = stdout.read_to_end(&mut out);
                    }
                    return Some(String::from_utf8_lossy(&out).to_string());
                }
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return None;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn wayland_set_text(text: &str) -> bool {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return false;
        }
        use std::io::Write;
        let Ok(mut child) = std::process::Command::new("wl-copy")
            .args(["--type", "text/plain;charset=utf-8"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            return false;
        };

        if let Some(mut stdin) = child.stdin.take() {
            if stdin.write_all(text.as_bytes()).is_err() {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
            drop(stdin);
        }

        // `wl-copy` forks a background selection holder and the parent exits promptly.
        // Reap the parent with a short deadline to avoid zombie processes.
        let deadline = std::time::Instant::now() + Duration::from_millis(350);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        // Still running in foreground: spawn reaper thread and assume ready
                        thread::spawn(move || {
                            let _ = child.wait();
                        });
                        return true;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => return false,
            }
        }
    }

    /// Read the current plain text from the system clipboard.
    pub fn get_text() -> Result<String, CoreError> {
        #[cfg(target_os = "android")]
        {
            Err(CoreError::Clipboard(
                "Android clipboard is managed by InputMethodService / Android ClipboardManager"
                    .into(),
            ))
        }

        #[cfg(not(target_os = "android"))]
        {
            // On Linux Wayland, try wl-paste first even when XWayland DISPLAY is set
            #[cfg(target_os = "linux")]
            if let Some(text) = Self::wayland_get_text() {
                return Ok(text);
            }

            Self::get_arboard_text()
        }
    }

    /// Set the plain text of the system clipboard.
    pub fn set_text(text: &str) -> Result<(), CoreError> {
        #[cfg(target_os = "android")]
        {
            let _ = text;
            Err(CoreError::Clipboard(
                "Android clipboard is managed by InputMethodService / Android ClipboardManager"
                    .into(),
            ))
        }

        #[cfg(not(target_os = "android"))]
        {
            // Bump generation whenever clipboard is explicitly written so stale restore timers cancel
            PASTE_GENERATION.fetch_add(1, Ordering::SeqCst);

            // On Linux Wayland, prefer wl-copy so native Wayland windows receive the selection
            #[cfg(target_os = "linux")]
            if Self::wayland_set_text(text) {
                return Ok(());
            }

            Self::set_arboard_text(text)
        }
    }

    /// Copy the transcribed text to clipboard, auto-paste into active target window,
    /// and optionally restore the user's prior clipboard content after a debounce delay.
    pub fn paste_and_restore(
        text: &str,
        preserve_clipboard: bool,
        restore_delay_ms: u64,
    ) -> Result<(), CoreError> {
        if text.is_empty() {
            return Ok(());
        }

        #[cfg(not(target_os = "android"))]
        let generation = {
            let is_terminal = is_active_window_terminal();

            // 1. Read existing clipboard if preservation is enabled
            let previous_text = if preserve_clipboard {
                Self::get_text().ok()
            } else {
                None
            };

            // 2. Write transcribed text to clipboard (bumps PASTE_GENERATION)
            Self::set_text(text)?;
            let my_gen = PASTE_GENERATION.load(Ordering::SeqCst);

            // Brief delay allows Wayland / X11 / Win32 compositor to register selection
            #[cfg(target_os = "windows")]
            thread::sleep(Duration::from_millis(100));
            #[cfg(not(target_os = "windows"))]
            thread::sleep(Duration::from_millis(70));

            // 3. Inject simulated Ctrl+V or Ctrl+Shift+V
            KeyInjector::inject_paste(is_terminal)?;

            // 4. If preservation enabled, restore previous clipboard only if no newer paste happened
            if let Some(prev) = previous_text {
                let delay = Duration::from_millis(restore_delay_ms);
                thread::spawn(move || {
                    thread::sleep(delay);
                    if PASTE_GENERATION.load(Ordering::SeqCst) == my_gen {
                        #[cfg(target_os = "linux")]
                        if Self::wayland_set_text(&prev) {
                            return;
                        }
                        let _ = Self::set_arboard_text(&prev);
                    }
                });
            }

            my_gen
        };

        #[cfg(not(target_os = "android"))]
        let _ = generation;

        #[cfg(target_os = "android")]
        {
            let _ = (
                preserve_clipboard,
                restore_delay_ms,
                is_active_window_terminal(),
            );
            return Err(CoreError::Clipboard(
                "Clipboard auto-paste is not supported directly in Android core".into(),
            ));
        }

        #[cfg(not(target_os = "android"))]
        Ok(())
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static TEST_CLIPBOARD_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn test_paste_generation_increments_on_clipboard_update() {
        let _guard = TEST_CLIPBOARD_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let saved = ClipboardManager::get_text().ok();
        let before = PASTE_GENERATION.load(Ordering::SeqCst);
        let _ = ClipboardManager::set_text("voicekey_gen_test");
        let after = PASTE_GENERATION.load(Ordering::SeqCst);
        assert!(after > before);
        if let Some(prev) = saved {
            let _ = ClipboardManager::set_text(&prev);
        }
    }

    #[test]
    fn test_clipboard_set_and_get_when_display_present() {
        let _guard = TEST_CLIPBOARD_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let has_display =
            std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
        if !has_display && cfg!(target_os = "linux") {
            return;
        }
        let saved = ClipboardManager::get_text().ok();
        let test_payload = format!("voicekey_test_token_{}", std::process::id());
        if ClipboardManager::set_text(&test_payload).is_ok() {
            let read_back = ClipboardManager::get_text().expect("get_text should succeed");
            assert_eq!(read_back, test_payload);
        }
        if let Some(prev) = saved {
            let _ = ClipboardManager::set_text(&prev);
        }
    }
}
