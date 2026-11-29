#!/usr/bin/env python3
"""VoiceKey v2 — Linux Installation & Environment Verification Script.

Verifies Rust binaries, audio capture, desktop helpers, /dev/uinput permissions,
systemd user service, GNOME shortcuts, models on disk, and live daemon IPC.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent


def check_mark(ok: bool) -> str:
    return "✅ [PASS]" if ok else "⚠️ [FAIL]"


def find_binary(name: str) -> str | None:
    found = shutil.which(name)
    if found:
        return found
    for candidate in (
        Path.home() / ".local" / "bin" / name,
        PROJECT_ROOT / "target" / "release" / name,
        PROJECT_ROOT / "target" / "debug" / name,
    ):
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return str(candidate)
    return None


def main() -> int:
    print("=" * 65)
    print(" VoiceKey Installation & Environment Verification")
    print("=" * 65)

    failures = 0

    # 1. Binaries
    print("\n1. VoiceKey Rust Binaries:")
    cli_bin = find_binary("voicekey-cli")
    desktop_bin = find_binary("voicekey-desktop")
    if cli_bin:
        print(f"  {check_mark(True)} voicekey-cli: {cli_bin}")
    else:
        print(f"  {check_mark(False)} voicekey-cli not found in PATH, ~/.local/bin, or target/")
        failures += 1

    if desktop_bin:
        print(f"  {check_mark(True)} voicekey-desktop: {desktop_bin}")
    else:
        print("  ℹ️ [OPTIONAL] voicekey-desktop not found (CLI-only install or not yet built)")

    # 2. Hardware & Audio Doctor via voicekey-cli
    print("\n2. Audio, CPU SIMD & Models (voicekey-cli doctor):")
    if cli_bin:
        doc = subprocess.run([cli_bin, "doctor"], capture_output=True, text=True, check=False)
        if doc.returncode == 0 and "Found " in doc.stdout and "audio input device" in doc.stdout:
            print(f"  {check_mark(True)} Audio input subsystem healthy")
        else:
            print(f"  {check_mark(False)} Audio input check did not find an active microphone")
            failures += 1
        for line in doc.stdout.splitlines():
            if any(tok in line for tok in ("AVX2", "ARM NEON", "Found", "No GGML models")):
                print(f"     {line.strip()}")
    else:
        print(f"  {check_mark(False)} Skipped (voicekey-cli unavailable)")

    # 3. Sound Feedback Utilities
    print("\n3. Audio Feedback & Notification Utilities:")
    canberra = shutil.which("canberra-gtk-play")
    pw_play = shutil.which("pw-play")
    if canberra or pw_play:
        print(f"  {check_mark(True)} Sound cue player: {canberra or pw_play}")
    else:
        print("  ℹ️ [OPTIONAL] Neither canberra-gtk-play nor pw-play found")

    notify_send = shutil.which("notify-send")
    if notify_send:
        print(f"  {check_mark(True)} notify-send found: {notify_send}")
    else:
        print(f"  {check_mark(False)} notify-send missing (install libnotify / libnotify-bin)")
        failures += 1

    # 4. Clipboard Utility
    print("\n4. Wayland / X11 Clipboard Utilities:")
    wl_copy = shutil.which("wl-copy")
    xclip = shutil.which("xclip") or shutil.which("xsel")
    if wl_copy or xclip:
        print(f"  {check_mark(True)} Clipboard tool: {wl_copy or xclip}")
    else:
        print(f"  {check_mark(False)} Install wl-clipboard (Wayland) or xclip (X11)")
        failures += 1

    # 5. /dev/uinput Permissions
    print("\n5. Linux Keystroke Injection (/dev/uinput):")
    uinput = Path("/dev/uinput")
    if uinput.exists() and os.access(uinput, os.R_OK | os.W_OK):
        print(f"  {check_mark(True)} /dev/uinput is readable and writable.")
    else:
        print(f"  {check_mark(False)} /dev/uinput missing or not writable by current user.")
        print("     Tip: sudo cp scripts/99-voicekey-uinput.rules /etc/udev/rules.d/ && sudo usermod -aG input $USER")
        failures += 1

    # 6. Systemd User Service
    print("\n6. Systemd User Autostart Service:")
    unit_path = Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config")) / "systemd" / "user" / "voicekey.service"
    if unit_path.exists() and shutil.which("systemctl"):
        enabled = subprocess.run(["systemctl", "--user", "is-enabled", "voicekey.service"], capture_output=True, text=True, check=False).stdout.strip()
        active = subprocess.run(["systemctl", "--user", "is-active", "voicekey.service"], capture_output=True, text=True, check=False).stdout.strip()
        print(f"  {check_mark(True)} Installed ({unit_path}) | enabled={enabled} | active={active}")
    else:
        print("  ℹ️ [OPTIONAL] Service unit not installed. Run './scripts/install_systemd_service.sh' to install.")

    # 7. GNOME Global Shortcut
    print("\n7. GNOME Global Shortcut:")
    if shutil.which("gsettings"):
        res = subprocess.run(
            ["gsettings", "get", "org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings"],
            capture_output=True,
            text=True,
            check=False,
        )
        if "voicekey" in res.stdout:
            print(f"  {check_mark(True)} VoiceKey custom keybinding configured in GNOME settings.")
        else:
            print("  ℹ️ No GNOME custom keybinding found (Tauri global shortcuts or './scripts/setup_gnome_hotkey.sh' can be used).")
    else:
        print("  ℹ️ Non-GNOME desktop environment.")

    # 8. Running Desktop IPC Socket
    print("\n8. Desktop Daemon IPC:")
    if cli_bin:
        ipc = subprocess.run([cli_bin, "status"], capture_output=True, text=True, check=False)
        if ipc.returncode == 0:
            print(f"  {check_mark(True)} Desktop daemon responding: {ipc.stdout.strip()}")
        else:
            print("  ℹ️ Desktop daemon not currently running. Launch with 'voicekey-desktop'.")

    print("\n" + "=" * 65)
    if failures == 0:
        print("🎉 All core requirements verified! VoiceKey is ready for dictation.")
        return 0
    print(f"⚠️ Verification finished with {failures} missing requirement(s).")
    return 1


if __name__ == "__main__":
    sys.exit(main())
