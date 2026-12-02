//! Active window terminal emulator detection.

use std::env;

/// Known terminal emulator process names and Wayland/X11 window classes.
/// Note: Windows classic console hosts (`cmd.exe`, `powershell.exe`) paste with `Ctrl+V`
/// and are intentionally excluded so they do not receive `Ctrl+Shift+V`.
pub const KNOWN_TERMINAL_CLASSES: &[&str] = &[
    "alacritty",
    "kitty",
    "foot",
    "footclient",
    "gnome-terminal",
    "gnome-terminal-server",
    "org.gnome.terminal",
    "ptyxis",
    "org.gnome.ptyxis",
    "konsole",
    "org.kde.konsole",
    "wezterm",
    "wezterm-gui",
    "org.wezfurlong.wezterm",
    "xterm",
    "uxterm",
    "ghostty",
    "com.mitchellh.ghostty",
    "terminator",
    "tilix",
    "com.gexperts.tilix",
    "rxvt",
    "urxvt",
    "st",
    "st-256color",
    "xfce4-terminal",
    "mate-terminal",
    "lxterminal",
    "sakura",
    "guake",
    "yakuake",
    "tilda",
    "terminology",
    "blackbox",
    "com.raggesilver.blackbox",
    "rio",
    "warp",
    "dev.warp.warp",
    "tabby",
    "hyper",
    "kgx",
    "org.gnome.console",
    "qterminal",
    "lxqt-terminal",
    "deepin-terminal",
    "contour",
    "org.contourterminal.contour",
    "cool-retro-term",
    "zutty",
    "wezterm-mux-server",
    "windowsterminal",
    "wt",
    "mintty",
];

/// Normalize an identifier (executable path, desktop app_id, or X11 class) and match exact terminal names.
pub(crate) fn is_terminal_identifier(raw: &str) -> bool {
    let trimmed = raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .to_lowercase();
    if trimmed.is_empty() {
        return false;
    }

    // Extract executable basename if this looks like a filesystem path
    let basename = trimmed.rsplit(['/', '\\']).next().unwrap_or(&trimmed);
    let normalized = basename.strip_suffix(".exe").unwrap_or(basename);

    if KNOWN_TERMINAL_CLASSES.contains(&normalized) {
        return true;
    }

    // Also handle desktop-suffix variants or terminal title/class suffixes like `st-...` / `xterm-...` / `rxvt-...`
    normalized.starts_with("st-")
        || normalized.starts_with("xterm-")
        || normalized.starts_with("rxvt-")
        || normalized.starts_with("urxvt")
        || normalized
            .strip_suffix(".desktop")
            .is_some_and(|stem| KNOWN_TERMINAL_CLASSES.contains(&stem))
}

/// Parse `hyprctl activewindow -j` JSON output using only `class` and `initialClass`.
pub(crate) fn parse_hyprland_activewindow(json_str: &str) -> bool {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) else {
        return false;
    };
    for key in ["class", "initialClass"] {
        if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
            if is_terminal_identifier(s) {
                return true;
            }
        }
    }
    false
}

/// Recursively find the single focused node in `swaymsg -t get_tree` output and check `app_id` / `class`.
pub(crate) fn parse_sway_focused_terminal(json_str: &str) -> bool {
    fn visit(node: &serde_json::Value) -> Option<bool> {
        if node.get("focused").and_then(|v| v.as_bool()) == Some(true) {
            if let Some(app_id) = node.get("app_id").and_then(|v| v.as_str()) {
                if is_terminal_identifier(app_id) {
                    return Some(true);
                }
            }
            if let Some(class) = node
                .get("window_properties")
                .and_then(|wp| wp.get("class"))
                .and_then(|v| v.as_str())
            {
                if is_terminal_identifier(class) {
                    return Some(true);
                }
            }
            return Some(false);
        }

        for child_key in ["nodes", "floating_nodes"] {
            if let Some(children) = node.get(child_key).and_then(|v| v.as_array()) {
                for child in children {
                    if let Some(found) = visit(child) {
                        return Some(found);
                    }
                }
            }
        }
        None
    }

    let Ok(tree) = serde_json::from_str::<serde_json::Value>(json_str) else {
        return false;
    };
    visit(&tree).unwrap_or(false)
}

/// Parse `xdotool getactivewindow getwindowclassname` or `WM_CLASS` token output.
pub(crate) fn parse_x11_window_classes(raw: &str) -> bool {
    raw.split([',', '\n', '\r']).any(is_terminal_identifier)
}

/// Check whether a specific Windows HWND belongs to a known terminal emulator.
#[cfg(target_os = "windows")]
pub(crate) fn is_hwnd_terminal(hwnd_raw: isize) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    if hwnd_raw == 0 {
        return false;
    }
    unsafe {
        let hwnd = hwnd_raw as windows_sys::Win32::Foundation::HWND;
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid > 0 {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if !handle.is_null() {
                let mut buf = [0u16; 1024];
                let mut size = buf.len() as u32;
                let success = QueryFullProcessImageNameW(
                    handle,
                    0 as PROCESS_NAME_FORMAT,
                    buf.as_mut_ptr(),
                    &mut size,
                );
                CloseHandle(handle);
                if success != 0 && size > 0 {
                    let path = String::from_utf16_lossy(&buf[..size as usize]);
                    return is_terminal_identifier(&path);
                }
            }
        }
    }
    false
}

/// Check whether the currently focused window is a terminal emulator.
///
/// When active, text pasting should use `Ctrl+Shift+V` instead of standard `Ctrl+V`.
pub fn is_active_window_terminal() -> bool {
    // 1. Check Hyprland active window via HYPRLAND_INSTANCE_SIGNATURE
    if env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        if let Ok(output) = std::process::Command::new("hyprctl")
            .args(["activewindow", "-j"])
            .output()
        {
            if output.status.success() {
                return parse_hyprland_activewindow(&String::from_utf8_lossy(&output.stdout));
            }
        }
    }

    // 2. Check Sway active window via SWAYSOCK
    if env::var_os("SWAYSOCK").is_some() {
        if let Ok(output) = std::process::Command::new("swaymsg")
            .args(["-t", "get_tree"])
            .output()
        {
            if output.status.success() {
                return parse_sway_focused_terminal(&String::from_utf8_lossy(&output.stdout));
            }
        }
    }

    // 3. Check KDE Wayland active window via kdotool if present
    #[cfg(target_os = "linux")]
    if env::var_os("WAYLAND_DISPLAY").is_some() {
        if let Ok(output) = std::process::Command::new("kdotool")
            .args(["getactivewindow", "getwindowclassname"])
            .output()
        {
            if output.status.success() {
                return parse_x11_window_classes(&String::from_utf8_lossy(&output.stdout));
            }
        }
    }

    // 4. Check X11 via xdotool if available
    if env::var_os("DISPLAY").is_some() {
        if let Ok(output) = std::process::Command::new("xdotool")
            .args(["getactivewindow", "getwindowclassname"])
            .output()
        {
            if output.status.success() {
                return parse_x11_window_classes(&String::from_utf8_lossy(&output.stdout));
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let target = crate::input::injector::KeyInjector::target_window_or_foreground();
        if target != 0 {
            return is_hwnd_terminal(target);
        }
        let hwnd = unsafe { GetForegroundWindow() };
        is_hwnd_terminal(hwnd as isize)
    }

    #[cfg(not(target_os = "windows"))]
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_known_terminals_contains_common_clients() {
        assert!(KNOWN_TERMINAL_CLASSES.contains(&"alacritty"));
        assert!(KNOWN_TERMINAL_CLASSES.contains(&"kitty"));
        assert!(KNOWN_TERMINAL_CLASSES.contains(&"gnome-terminal"));
        assert!(KNOWN_TERMINAL_CLASSES.contains(&"ptyxis"));
        assert!(KNOWN_TERMINAL_CLASSES.contains(&"ghostty"));
    }

    #[test]
    fn test_no_false_positive_on_system32_or_substrings() {
        assert!(!is_terminal_identifier(r"C:\Windows\System32\notepad.exe"));
        assert!(!is_terminal_identifier(r"C:\Program Files\Steam\steam.exe"));
        assert!(!is_terminal_identifier(
            r"C:\Users\dev\Desktop\Visual Studio\devenv.exe"
        ));
        assert!(!is_terminal_identifier("jetbrains-rustrover"));
        assert!(!is_terminal_identifier("systemsettings"));
        assert!(!is_terminal_identifier("ristretto"));
        assert!(!is_terminal_identifier(r"C:\Windows\System32\cmd.exe"));
        assert!(!is_terminal_identifier(
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
        ));

        assert!(is_terminal_identifier(
            r"C:\Users\dev\AppData\Local\Microsoft\WindowsApps\WindowsTerminal.exe"
        ));
        assert!(is_terminal_identifier("st"));
        assert!(is_terminal_identifier("st-256color"));
        assert!(is_terminal_identifier("org.gnome.Ptyxis"));
        assert!(is_terminal_identifier("com.mitchellh.ghostty"));
    }

    #[test]
    fn test_hyprland_ignores_title_substrings() {
        let vscode = r#"{"class":"Code","initialClass":"Code","title":"Steam / Rust / Settings — Visual Studio Code"}"#;
        assert!(!parse_hyprland_activewindow(vscode));

        let ghostty = r#"{"class":"com.mitchellh.ghostty","initialClass":"com.mitchellh.ghostty","title":"bash"}"#;
        assert!(parse_hyprland_activewindow(ghostty));
    }

    #[test]
    fn test_sway_tree_checks_only_focused_node() {
        let tree_with_unfocused_terminal = r#"{
            "nodes": [
                {"focused": false, "app_id": "foot", "nodes": [], "floating_nodes": []},
                {"focused": true, "app_id": "firefox", "nodes": [], "floating_nodes": []}
            ],
            "floating_nodes": []
        }"#;
        assert!(!parse_sway_focused_terminal(tree_with_unfocused_terminal));

        let tree_with_focused_terminal = r#"{
            "nodes": [
                {"focused": true, "app_id": "foot", "nodes": [], "floating_nodes": []},
                {"focused": false, "app_id": "firefox", "nodes": [], "floating_nodes": []}
            ],
            "floating_nodes": []
        }"#;
        assert!(parse_sway_focused_terminal(tree_with_focused_terminal));
    }

    #[test]
    fn test_x11_window_classes_exact_match() {
        assert!(!parse_x11_window_classes("steam"));
        assert!(!parse_x11_window_classes("rustrover, settings"));
        assert!(parse_x11_window_classes("Alacritty"));
        assert!(parse_x11_window_classes("\"st-256color\", \"st\""));
    }

    #[test]
    fn test_is_active_window_terminal_does_not_panic() {
        let _ = is_active_window_terminal();
    }
}
