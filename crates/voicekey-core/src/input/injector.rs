//! Cross-platform hardware keystroke injection for auto-pasting.

use crate::error::CoreError;
#[cfg(target_os = "linux")]
use std::thread::sleep;
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
use evdev::uinput::VirtualDeviceBuilder;
#[cfg(target_os = "linux")]
use evdev::{AttributeSet, EventType, InputEvent, Key};

#[cfg(target_os = "linux")]
static PERSISTENT_UINPUT: std::sync::Mutex<Option<evdev::uinput::VirtualDevice>> =
    std::sync::Mutex::new(None);

#[cfg(target_os = "windows")]
static LAST_TARGET_WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Keyboard injector simulating hardware keystroke shortcuts (`Ctrl+V` or `Ctrl+Shift+V`).
pub struct KeyInjector;

impl KeyInjector {
    #[cfg(target_os = "linux")]
    fn create_uinput_device() -> Result<evdev::uinput::VirtualDevice, CoreError> {
        let mut keys = AttributeSet::<Key>::new();
        // Provide full key set 1..=127 so systemd-udevd tags device with ID_INPUT_KEYBOARD=1
        for code in 1..=127 {
            keys.insert(Key::new(code));
        }

        VirtualDeviceBuilder::new()
            .map_err(|e| CoreError::Input(format!("Failed to open /dev/uinput: {e}")))?
            .name("VoiceKey Virtual Keyboard")
            .with_keys(&keys)
            .and_then(|b| b.build())
            .map_err(|e| CoreError::Input(format!("Failed to build uinput device: {e}")))
    }

    #[cfg(target_os = "linux")]
    fn emit_paste_sequence(
        device: &mut evdev::uinput::VirtualDevice,
        is_terminal: bool,
    ) -> Result<(), CoreError> {
        let mut pressed: Vec<Key> = Vec::with_capacity(3);

        let result: Result<(), CoreError> = (|| {
            let ctrl = Key::KEY_LEFTCTRL;
            device
                .emit(&[InputEvent::new(EventType::KEY, ctrl.code(), 1)])
                .map_err(|e| CoreError::Input(format!("uinput emit error: {e}")))?;
            pressed.push(ctrl);
            sleep(Duration::from_millis(15));

            if is_terminal {
                let shift = Key::KEY_LEFTSHIFT;
                device
                    .emit(&[InputEvent::new(EventType::KEY, shift.code(), 1)])
                    .map_err(|e| CoreError::Input(format!("uinput emit error: {e}")))?;
                pressed.push(shift);
                sleep(Duration::from_millis(15));
            }

            let key_v = Key::KEY_V;
            device
                .emit(&[InputEvent::new(EventType::KEY, key_v.code(), 1)])
                .map_err(|e| CoreError::Input(format!("uinput emit error: {e}")))?;
            pressed.push(key_v);
            sleep(Duration::from_millis(30));

            while let Some(k) = pressed.pop() {
                device
                    .emit(&[InputEvent::new(EventType::KEY, k.code(), 0)])
                    .map_err(|e| CoreError::Input(format!("uinput emit release error: {e}")))?;
                sleep(Duration::from_millis(15));
            }

            Ok(())
        })();

        // Best-effort release of any modifiers still held down if emit failed mid-chord
        if result.is_err() {
            while let Some(k) = pressed.pop() {
                let _ = device.emit(&[InputEvent::new(EventType::KEY, k.code(), 0)]);
            }
        }

        result
    }

    /// Eagerly initialize the hardware keystroke injector virtual device.
    pub fn init() {
        #[cfg(target_os = "linux")]
        {
            let mut guard = PERSISTENT_UINPUT
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.is_none() {
                if let Ok(dev) = Self::create_uinput_device() {
                    tracing::info!("Eagerly initialized VoiceKey Virtual Keyboard device.");
                    *guard = Some(dev);
                }
            }
        }
    }

    /// Inject a paste keystroke sequence.
    ///
    /// If `is_terminal` is true, injects `Ctrl+Shift+V`.
    /// Otherwise, injects `Ctrl+V`.
    pub fn inject_paste(is_terminal: bool) -> Result<(), CoreError> {
        #[cfg(target_os = "linux")]
        {
            Self::inject_linux_uinput(is_terminal)
        }

        #[cfg(target_os = "windows")]
        {
            Self::inject_windows_sendinput(is_terminal)
        }

        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = is_terminal;
            Err(CoreError::Input(
                "Unsupported OS for keystroke injection".into(),
            ))
        }
    }

    #[cfg(target_os = "linux")]
    fn inject_linux_uinput(is_terminal: bool) -> Result<(), CoreError> {
        let mut guard = PERSISTENT_UINPUT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if guard.is_none() {
            match Self::create_uinput_device() {
                Ok(dev) => {
                    *guard = Some(dev);
                    // Allow libinput and the Wayland compositor to recognize the new keyboard
                    sleep(Duration::from_millis(150));
                }
                Err(e) => {
                    drop(guard);
                    tracing::warn!("{e}, falling back to external tool...");
                    return Self::inject_linux_fallback(is_terminal);
                }
            }
        }

        if let Some(ref mut device) = *guard {
            match Self::emit_paste_sequence(device, is_terminal) {
                Ok(()) => {
                    sleep(Duration::from_millis(20));
                    Ok(())
                }
                Err(e) => {
                    // Drop dead/broken VirtualDevice so next call recreates or uses fallback
                    *guard = None;
                    drop(guard);
                    tracing::warn!("uinput emission failed ({e}), trying fallback tools...");
                    Self::inject_linux_fallback(is_terminal)
                }
            }
        } else {
            drop(guard);
            Self::inject_linux_fallback(is_terminal)
        }
    }

    #[cfg(target_os = "linux")]
    fn inject_linux_fallback(is_terminal: bool) -> Result<(), CoreError> {
        // Try wtype (Wayland)
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            let mut cmd = std::process::Command::new("wtype");
            if is_terminal {
                cmd.args([
                    "-M", "ctrl", "-M", "shift", "-k", "v", "-m", "shift", "-m", "ctrl",
                ]);
            } else {
                cmd.args(["-M", "ctrl", "-k", "v", "-m", "ctrl"]);
            }
            if let Ok(status) = cmd.status() {
                if status.success() {
                    return Ok(());
                }
            }
        }

        // Try ydotool (works across Wayland, X11, and TTY when ydotoold is active)
        let mut ydo = std::process::Command::new("ydotool");
        if is_terminal {
            ydo.args(["key", "29:1", "42:1", "47:1", "47:0", "42:0", "29:0"]);
        } else {
            ydo.args(["key", "29:1", "47:1", "47:0", "29:0"]);
        }
        if let Ok(status) = ydo.status() {
            if status.success() {
                return Ok(());
            }
        }

        // Try xdotool (X11) with --clearmodifiers so held hotkey modifiers do not corrupt paste
        if std::env::var_os("DISPLAY").is_some() {
            let key = if is_terminal {
                "ctrl+shift+v"
            } else {
                "ctrl+v"
            };
            if let Ok(status) = std::process::Command::new("xdotool")
                .args(["key", "--clearmodifiers", key])
                .status()
            {
                if status.success() {
                    return Ok(());
                }
            }
        }

        Err(CoreError::Input(
            "Could not inject keystroke: /dev/uinput, wtype, ydotool, and xdotool failed".into(),
        ))
    }

    /// Eagerly remember the active foreground window handle on Windows prior to recording/overlay.
    pub fn remember_active_window() {
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
            let hwnd = unsafe { GetForegroundWindow() };
            if !hwnd.is_null() {
                LAST_TARGET_WINDOW.store(hwnd as isize, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    /// Restore keyboard focus to the target window prior to paste injection.
    pub fn restore_active_window() {
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                GetForegroundWindow, SetForegroundWindow,
            };
            let target = LAST_TARGET_WINDOW.load(std::sync::atomic::Ordering::SeqCst);
            if target != 0 {
                let cur = unsafe { GetForegroundWindow() };
                if cur as isize != target {
                    unsafe {
                        SetForegroundWindow(target as _);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(60));
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn make_key_input(
        vk: u16,
        flags: u32,
    ) -> windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            MapVirtualKeyW, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, MAPVK_VK_TO_VSC,
        };
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    #[cfg(target_os = "windows")]
    fn inject_windows_sendinput(is_terminal: bool) -> Result<(), CoreError> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, SendInput, INPUT, KEYEVENTF_KEYUP, VK_CONTROL, VK_LCONTROL, VK_LMENU,
            VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
        };
        const VK_V_CODE: u16 = 0x56;

        Self::restore_active_window();

        unsafe {
            // 1. Release any physically held hotkey modifiers so injected keystroke is seen cleanly
            let mut released_any = false;
            for mod_vk in [
                VK_LSHIFT,
                VK_RSHIFT,
                VK_LMENU,
                VK_RMENU,
                VK_LWIN,
                VK_RWIN,
                VK_LCONTROL,
                VK_RCONTROL,
            ] {
                if (GetAsyncKeyState(mod_vk as i32) as u16 & 0x8000) != 0 {
                    let release = [Self::make_key_input(mod_vk, KEYEVENTF_KEYUP)];
                    SendInput(1, release.as_ptr(), std::mem::size_of::<INPUT>() as i32);
                    released_any = true;
                }
            }
            if released_any {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }

            // 2. Press Ctrl (and Shift if terminal) down
            let mut mod_down = vec![Self::make_key_input(VK_CONTROL, 0)];
            if is_terminal {
                mod_down.push(Self::make_key_input(VK_SHIFT, 0));
            }
            let sent_mod_down = SendInput(
                mod_down.len() as u32,
                mod_down.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
            if sent_mod_down != mod_down.len() as u32 {
                return Err(CoreError::Input(
                    "Win32 SendInput failed to inject modifier keystrokes (possibly UIPI elevation restriction)"
                        .into(),
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(20));

            // 3. Press V down
            let v_down = [Self::make_key_input(VK_V_CODE, 0)];
            SendInput(1, v_down.as_ptr(), std::mem::size_of::<INPUT>() as i32);
            std::thread::sleep(std::time::Duration::from_millis(25));

            // 4. Release V
            let v_up = [Self::make_key_input(VK_V_CODE, KEYEVENTF_KEYUP)];
            SendInput(1, v_up.as_ptr(), std::mem::size_of::<INPUT>() as i32);
            std::thread::sleep(std::time::Duration::from_millis(20));

            // 5. Release Ctrl (and Shift if terminal)
            let mut mod_up = vec![Self::make_key_input(VK_CONTROL, KEYEVENTF_KEYUP)];
            if is_terminal {
                mod_up.push(Self::make_key_input(VK_SHIFT, KEYEVENTF_KEYUP));
            }
            SendInput(
                mod_up.len() as u32,
                mod_up.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
            std::thread::sleep(std::time::Duration::from_millis(15));
        }

        Ok(())
    }
}
