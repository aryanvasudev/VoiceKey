#!/usr/bin/env bash
# VoiceKey - GNOME Keyboard Shortcut Setup Script
# Configures a global shortcut for `voicekey toggle` using gsettings.

set -euo pipefail

BINDING_NAME="VoiceKey Dictation"
BINDING_PATH="/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/voicekey/"
DEFAULT_KEY="<Control><Shift>space"
KEY_COMBINATION="${1:-$DEFAULT_KEY}"

if ! command -v gsettings >/dev/null 2>&1; then
    echo "Error: 'gsettings' not found. This script requires a GNOME-based desktop environment." >&2
    exit 1
fi

# Locate voicekey-cli binary
VOICEKEY_CLI="$(command -v voicekey-cli 2>/dev/null || true)"
if [[ -z "$VOICEKEY_CLI" ]]; then
    if [[ -x "${HOME}/.local/bin/voicekey-cli" ]]; then
        VOICEKEY_CLI="${HOME}/.local/bin/voicekey-cli"
    else
        SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
        PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
        if [[ -x "$PROJECT_DIR/target/release/voicekey-cli" ]]; then
            VOICEKEY_CLI="$PROJECT_DIR/target/release/voicekey-cli"
        else
            VOICEKEY_CLI="voicekey-cli"
        fi
    fi
fi

if [[ "${1:-}" == "--remove" ]]; then
    echo "Removing VoiceKey GNOME shortcuts..."
    python3 - <<'EOF'
import ast, subprocess

res = subprocess.run(
    ["gsettings", "get", "org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings"],
    capture_output=True,
    text=True,
    check=True,
)
raw = res.stdout.strip()
items = [] if raw.startswith("@as") else ast.literal_eval(raw)
items = [p for p in items if "voicekey" not in p]
val_str = str(items) if items else "@as []"
subprocess.run(
    ["gsettings", "set", "org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings", val_str],
    check=True,
)
print("VoiceKey shortcuts removed successfully.")
EOF
    exit 0
fi

echo "Configuring GNOME shortcut for VoiceKey..."
echo "  Action:  $VOICEKEY_CLI toggle"
echo "  Binding: $KEY_COMBINATION ($BINDING_PATH)"

# Set primary binding details
gsettings set "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:$BINDING_PATH" name "$BINDING_NAME"
gsettings set "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:$BINDING_PATH" command "$VOICEKEY_CLI toggle"
gsettings set "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:$BINDING_PATH" binding "$KEY_COMBINATION"

# Append to custom-keybindings list safely using sys.argv
python3 - "$BINDING_PATH" <<'EOF'
import ast, subprocess, sys

res = subprocess.run(
    ["gsettings", "get", "org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings"],
    capture_output=True,
    text=True,
    check=True,
)
raw = res.stdout.strip()
items = [] if raw.startswith("@as") else ast.literal_eval(raw)

for target in sys.argv[1:]:
    if target not in items:
        items.append(target)

subprocess.run(
    ["gsettings", "set", "org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings", str(items)],
    check=True,
)
print("Updated GNOME custom-keybindings list.")
EOF

echo ""
echo "Successfully configured global hotkey: $KEY_COMBINATION -> '$VOICEKEY_CLI toggle'"
echo "Test it now by opening any text field and pressing: $KEY_COMBINATION"
