#[cfg(not(target_os = "android"))]
use arboard::Clipboard;
#[cfg(not(target_os = "android"))]
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use crate::error::CoreError;
use crate::input::injector::KeyInjector;
use crate::input::terminal::is_active_window_terminal;

#[cfg(not(target_os = "android"))]
static PERSISTENT_CLIPBOARD: Mutex<Option<Clipboard>> = Mutex::new(None);

/// Clipboard manager handling copy, paste, and atomic state restoration.
pub struct ClipboardManager;

impl ClipboardManager {
    /// Read the current plain text from the system clipboard.
    pub fn get_text() -> Result<String, CoreError> {
        #[cfg(target_os = "android")]
        {
            Err(CoreError::Audio(
                "Android clipboard is managed by InputMethodService / Android ClipboardManager"
                    .into(),
            ))
        }

        #[cfg(not(target_os = "android"))]
        {
            // Try persistent arboard instance first
            if let Ok(mut guard) = PERSISTENT_CLIPBOARD.lock() {
                if guard.is_none() {
                    *guard = Clipboard::new().ok();
                }
                if let Some(ref mut cb) = *guard {
                    if let Ok(text) = cb.get_text() {
                        return Ok(text);
                    }
                }
            }

            // Wayland fallback via wl-paste with short timeout
            #[cfg(target_os = "linux")]
            {
                if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                    let cmd_result = if std::path::Path::new("/usr/bin/timeout").exists()
                        || std::path::Path::new("/bin/timeout").exists()
                    {
                        std::process::Command::new("timeout")
                            .args(["300ms", "wl-paste", "--no-newline"])
                            .output()
                    } else {
                        std::process::Command::new("wl-paste")
                            .args(["--no-newline"])
                            .output()
                    };

                    if let Ok(output) = cmd_result {
                        if output.status.success() {
                            return Ok(String::from_utf8_lossy(&output.stdout).to_string());
                        }
                    }
                }
            }

            Err(CoreError::Audio("Failed to read system clipboard".into()))
        }
    }

    /// Set the plain text of the system clipboard.
    pub fn set_text(text: &str) -> Result<(), CoreError> {
        #[cfg(target_os = "android")]
        {
            let _ = text;
            return Err(CoreError::Audio(
                "Android clipboard is managed by InputMethodService / Android ClipboardManager"
                    .into(),
            ));
        }

        #[cfg(not(target_os = "android"))]
        {
            let mut arboard_ok = false;
            if let Ok(mut guard) = PERSISTENT_CLIPBOARD.lock() {
                if guard.is_none() {
                    *guard = Clipboard::new().ok();
                }
                if let Some(ref mut cb) = *guard {
                    if cb.set_text(text).is_ok() {
                        arboard_ok = true;
                    }
                }
            }

            if arboard_ok {
                return Ok(());
            }

            // On Linux Wayland, fallback to wl-copy only if arboard could not access clipboard
            #[cfg(target_os = "linux")]
            {
                if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                    use std::io::Write;
                    if let Ok(mut child) = std::process::Command::new("wl-copy")
                        .stdin(std::process::Stdio::piped())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                    {
                        if let Some(mut stdin) = child.stdin.take() {
                            let _ = stdin.write_all(text.as_bytes());
                        }
                        // Do not block indefinitely on wl-copy which serves clipboard content
                        return Ok(());
                    }
                }
            }

            Err(CoreError::Audio(
                "Failed to write to system clipboard".into(),
            ))
        }
    }

    /// Copy the transcribed text to clipboard, auto-paste into active target window,
    /// and optionally restore the user's prior clipboard content after a debounce delay.
    ///
    /// The 250ms asynchronous delay ensures that target applications (Chrome, VSCode, Slack)
    /// have completed reading the text from the OS clipboard event loop before the previous
    /// clipboard content is restored.
    pub fn paste_and_restore(
        text: &str,
        preserve_clipboard: bool,
        restore_delay_ms: u64,
    ) -> Result<(), CoreError> {
        if text.is_empty() {
            return Ok(());
        }

        let is_terminal = is_active_window_terminal();

        // 1. Read existing clipboard if preservation is enabled
        let previous_text = if preserve_clipboard {
            Self::get_text().ok()
        } else {
            None
        };

        // 2. Write transcribed text to clipboard
        Self::set_text(text)?;

        // Brief delay (70ms) allows Wayland / X11 compositor to register selection
        thread::sleep(Duration::from_millis(70));

        // 3. Inject simulated Ctrl+V or Ctrl+Shift+V
        KeyInjector::inject_paste(is_terminal)?;

        // 4. If preservation enabled, restore previous clipboard asynchronously
        if let Some(prev) = previous_text {
            let delay = Duration::from_millis(restore_delay_ms.max(400));
            thread::spawn(move || {
                thread::sleep(delay);
                let _ = Self::set_text(&prev);
            });
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clipboard_set_and_get() {
        let test_payload = format!("voicekey_test_token_{}", std::process::id());
        let res = ClipboardManager::set_text(&test_payload);
        if res.is_ok() {
            let read_back = ClipboardManager::get_text();
            assert!(read_back.is_ok(), "Expected get_text() to succeed");
            assert_eq!(read_back.unwrap(), test_payload);
        }
    }
}
