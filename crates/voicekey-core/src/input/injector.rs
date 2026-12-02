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

    /// Check if any common hotkey trigger or modifier key is currently held down on Windows.
    /// Used as a fallback to detect key release in hold-to-talk mode if `WM_HOTKEY` misses key-up.
    pub fn any_hotkey_key_down() -> bool {
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                GetAsyncKeyState, VK_F9, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL,
                VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SPACE,
            };
            let keys = [
                VK_LSHIFT,
                VK_RSHIFT,
                VK_LMENU,
                VK_RMENU,
                VK_LWIN,
                VK_RWIN,
                VK_LCONTROL,
                VK_RCONTROL,
                VK_SPACE,
                VK_F9,
            ];
            keys.iter()
                .any(|&vk| unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 })
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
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
    /// Ignores VoiceKey's own windows and Windows taskbar/tray windows so clicking the tray or
    /// showing the overlay never clobbers the paste target.
    pub fn remember_active_window() {
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::System::Threading::GetCurrentProcessId;
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
            };
            unsafe {
                let hwnd = GetForegroundWindow();
                if !hwnd.is_null() {
                    let mut pid: u32 = 0;
                    GetWindowThreadProcessId(hwnd, &mut pid);
                    if pid != GetCurrentProcessId() {
                        let mut class_buf = [0u16; 64];
                        let len =
                            GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32);
                        if len > 0 {
                            let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
                            if matches!(
                                class_name.as_str(),
                                "Shell_TrayWnd"
                                    | "Shell_SecondaryTrayWnd"
                                    | "NotifyIconOverflowWindow"
                                    | "TopLevelWindowForOverflowXamlIsland"
                            ) {
                                return;
                            }
                        }
                        LAST_TARGET_WINDOW
                            .store(hwnd as isize, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            }
        }
    }

    /// Return the remembered Windows target HWND if still valid, or the current foreground HWND.
    #[cfg(target_os = "windows")]
    pub(crate) fn target_window_or_foreground() -> isize {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsWindow};
        let target = LAST_TARGET_WINDOW.load(std::sync::atomic::Ordering::SeqCst);
        if target != 0 && unsafe { IsWindow(target as _) } != 0 {
            return target;
        }
        unsafe { GetForegroundWindow() as isize }
    }

    /// Restore keyboard focus to the target window prior to paste injection.
    pub fn restore_active_window() {
        #[cfg(target_os = "windows")]
        {
            let _ = Self::restore_active_window_checked();
        }
    }

    #[cfg(target_os = "windows")]
    fn restore_active_window_checked() -> Result<(), CoreError> {
        use windows_sys::Win32::System::Threading::{
            AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow,
            SetForegroundWindow, ShowWindow, SW_RESTORE,
        };
        let target = LAST_TARGET_WINDOW.load(std::sync::atomic::Ordering::SeqCst);
        let cur = unsafe { GetForegroundWindow() };
        if target == 0 || unsafe { IsWindow(target as _) } == 0 {
            if !cur.is_null() {
                let mut pid: u32 = 0;
                unsafe { GetWindowThreadProcessId(cur, &mut pid) };
                if pid != unsafe { GetCurrentProcessId() } {
                    return Ok(());
                }
            }
            return Err(CoreError::Input(
                "No external target window focused for paste".into(),
            ));
        }
        if cur as isize == target {
            return Ok(());
        }
        unsafe {
            if IsIconic(target as _) != 0 {
                ShowWindow(target as _, SW_RESTORE);
            }
            let target_thread = GetWindowThreadProcessId(target as _, std::ptr::null_mut());
            let cur_fg_thread = if !cur.is_null() {
                GetWindowThreadProcessId(cur, std::ptr::null_mut())
            } else {
                0
            };
            let self_thread = GetCurrentThreadId();

            let attached_self = target_thread != 0
                && target_thread != self_thread
                && AttachThreadInput(self_thread, target_thread, 1) != 0;
            let attached_fg = cur_fg_thread != 0
                && cur_fg_thread != target_thread
                && cur_fg_thread != self_thread
                && AttachThreadInput(cur_fg_thread, target_thread, 1) != 0;

            BringWindowToTop(target as _);
            SetForegroundWindow(target as _);

            if attached_fg {
                AttachThreadInput(cur_fg_thread, target_thread, 0);
            }
            if attached_self {
                AttachThreadInput(self_thread, target_thread, 0);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(60));

        let fg_after = unsafe { GetForegroundWindow() };
        if !fg_after.is_null() {
            let mut pid: u32 = 0;
            unsafe { GetWindowThreadProcessId(fg_after, &mut pid) };
            if pid == unsafe { GetCurrentProcessId() } {
                return Err(CoreError::Input(
                    "Could not restore focus from VoiceKey to target window".into(),
                ));
            }
        }
        Ok(())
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
    fn send_inputs(
        inputs: &[windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT],
        step: &str,
    ) -> Result<(), CoreError> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT};
        let sent = unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            )
        };
        if sent != inputs.len() as u32 {
            return Err(CoreError::Input(format!(
                "Win32 SendInput failed during {step} (sent {sent}/{} events; target window may be elevated)",
                inputs.len()
            )));
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    fn inject_windows_sendinput(is_terminal: bool) -> Result<(), CoreError> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, KEYEVENTF_KEYUP, VK_CONTROL, VK_F9, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
            VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE,
        };
        const VK_V_CODE: u16 = 0x56;

        struct ModifierReleaseGuard {
            keys: Vec<u16>,
            armed: bool,
        }
        impl Drop for ModifierReleaseGuard {
            fn drop(&mut self) {
                if !self.armed || self.keys.is_empty() {
                    return;
                }
                let releases: Vec<_> = self
                    .keys
                    .iter()
                    .rev()
                    .map(|&vk| KeyInjector::make_key_input(vk, KEYEVENTF_KEYUP))
                    .collect();
                let _ = KeyInjector::send_inputs(&releases, "modifier cleanup");
            }
        }

        Self::restore_active_window_checked()?;

        // 1. Wait briefly for user to release stop-hotkey keys so physical key-up doesn't race Ctrl+V.
        let tracked_keys = [
            VK_LSHIFT,
            VK_RSHIFT,
            VK_LMENU,
            VK_RMENU,
            VK_LWIN,
            VK_RWIN,
            VK_LCONTROL,
            VK_RCONTROL,
            VK_SPACE,
            VK_F9,
        ];
        let wait_deadline = std::time::Instant::now() + std::time::Duration::from_millis(160);
        while std::time::Instant::now() < wait_deadline {
            let any_down = tracked_keys
                .iter()
                .any(|&vk| unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 });
            if !any_down {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }

        // Release any still-held modifiers cleanly prior to injecting the paste chord.
        // If Alt is still down, tap Ctrl around releasing Alt so Windows does not activate the menu bar.
        let alt_down = [VK_LMENU, VK_RMENU]
            .iter()
            .any(|&vk| unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 });
        if alt_down {
            let _ = Self::send_inputs(&[Self::make_key_input(VK_CONTROL, 0)], "suppress alt menu");
        }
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
            if unsafe { (GetAsyncKeyState(mod_vk as i32) as u16 & 0x8000) != 0 } {
                let release = [Self::make_key_input(mod_vk, KEYEVENTF_KEYUP)];
                let _ = Self::send_inputs(&release, "release held modifier");
                released_any = true;
            }
        }
        if alt_down {
            let _ = Self::send_inputs(
                &[Self::make_key_input(VK_CONTROL, KEYEVENTF_KEYUP)],
                "release alt-menu ctrl",
            );
            released_any = true;
        }
        if released_any {
            std::thread::sleep(std::time::Duration::from_millis(15));
        }

        // 2. Press Ctrl (and Shift if terminal) down with RAII release protection.
        let mut held_mods = vec![VK_CONTROL];
        if is_terminal {
            held_mods.push(VK_SHIFT);
        }
        let mut guard = ModifierReleaseGuard {
            keys: held_mods.clone(),
            armed: false,
        };

        let mod_down: Vec<_> = held_mods
            .iter()
            .map(|&vk| Self::make_key_input(vk, 0))
            .collect();
        Self::send_inputs(&mod_down, "modifier keydown")?;
        guard.armed = true;
        std::thread::sleep(std::time::Duration::from_millis(20));

        // 3. Press V down
        Self::send_inputs(&[Self::make_key_input(VK_V_CODE, 0)], "V keydown")?;
        std::thread::sleep(std::time::Duration::from_millis(25));

        // 4. Release V
        Self::send_inputs(
            &[Self::make_key_input(VK_V_CODE, KEYEVENTF_KEYUP)],
            "V keyup",
        )?;
        std::thread::sleep(std::time::Duration::from_millis(20));

        // 5. Release Ctrl (and Shift if terminal)
        let mod_up: Vec<_> = held_mods
            .iter()
            .rev()
            .map(|&vk| Self::make_key_input(vk, KEYEVENTF_KEYUP))
            .collect();
        Self::send_inputs(&mod_up, "modifier keyup")?;
        guard.armed = false;
        std::thread::sleep(std::time::Duration::from_millis(15));

        Ok(())
    }
}
