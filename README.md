<div align="center">
  <img src="crates/voicekey-desktop/icons/128x128.png" width="96" alt="VoiceKey logo" />

  # VoiceKey

  *Speak naturally, type instantly — free, private, offline voice typing for your desktop and phone.*

  [![Rust 1.80+](https://img.shields.io/badge/rust-1.80+-orange.svg?style=flat-square)](https://www.rust-lang.org/)
  [![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg?style=flat-square)](LICENSE)
  [![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20Windows%20%7C%20Android-blue.svg?style=flat-square)](https://github.com/aryanvasudev/VoiceKey)
  [![Latest Release](https://img.shields.io/github/v/release/aryanvasudev/VoiceKey?style=flat-square)](https://github.com/aryanvasudev/VoiceKey/releases)
  [![CI Build](https://img.shields.io/github/actions/workflow/status/aryanvasudev/VoiceKey/ci.yml?style=flat-square&label=CI)](https://github.com/aryanvasudev/VoiceKey/actions)

  ⭐ If you find VoiceKey helpful, please star the repository!

  [About](#about-voicekey) • [What It Does](#what-voicekey-does) • [How It Works](#how-it-works) • [Download & Install](#download--installation) • [How to Use](#how-to-use) • [Choose a Model](#choosing-an-ai-model) • [For Power Users](#for-power-users--developers)

</div>

---

## About VoiceKey

Writing long emails, essays, chat messages, or notes can be exhausting. Many people prefer to speak their thoughts aloud, but most voice dictation tools require expensive subscriptions, lock you into proprietary ecosystems, or send your private voice recordings to cloud servers.

**VoiceKey** is a free, open-source personal voice typing assistant for **Linux**, **Windows**, and **Android**. 

With VoiceKey, you press a shortcut on your keyboard, speak naturally into your microphone, and your words appear on screen in real time right where your cursor is.

> [!NOTE]
> **100% Private & Offline:** Your voice never leaves your device. VoiceKey uses a local on-device AI speech model (Whisper) to transcribe your words without needing an internet connection.

---

## What VoiceKey Does

- **Types into any app** — Speak directly into Slack, Discord, Google Docs, Notion, Microsoft Word, email clients, text editors, terminal windows, or web browsers.
- **Lightning fast (<300ms typical)** — Words appear on your screen almost immediately after you finish speaking.
- **Protects your clipboard** — If you already copied text or an image before speaking, VoiceKey temporarily holds it, pastes your speech, and restores your original clipboard automatically.
- **Floating recording widget** — A lightweight, draggable pill on your screen displays live audio waveforms and a timer so you always know when VoiceKey is listening.
- **Smart spoken punctuation** — Just say *"comma"*, *"period"*, or *"new line"* and VoiceKey formats your text naturally.
- **Custom vocabulary** — Add your own names, slang, medical terms, or technical acronyms so VoiceKey recognizes them accurately every time.
- **Android keyboard app included** — Use the exact same private voice typing experience on your Android phone or tablet.

---

## How It Works

You don't need any technical knowledge to use VoiceKey. Here is what happens behind the scenes in three simple steps:

```
  1. Press Shortcut                   2. Local AI Transcribes                 3. Instant Auto-Paste
 ┌──────────────────────┐             ┌───────────────────────┐              ┌──────────────────────┐
 │  Press hotkey or tap │  Audio      │  Whisper AI model     │  Text        │  Text pastes cleanly │
 │  the microphone pill ├────────────►│  processes speech     ├─────────────►│  at your active      │
 │  and speak naturally │             │  100% on your CPU     │              │  cursor position     │
 └──────────────────────┘             └───────────────────────┘              └──────────────────────┘
```

1. **You trigger recording:** Tap your shortcut key (such as `Ctrl+Shift+Space` or `F9`) or tap the floating microphone pill.
2. **On-device AI transcribes your voice:** A compact, local speech-recognition engine (Whisper) converts your speech to text directly on your computer's processor in milliseconds.
3. **VoiceKey types for you:** The transcribed text is automatically pasted at your cursor position, and your previous clipboard contents are restored untouched.

---

## Download & Installation

Choose the version that matches your system from the [Releases](https://github.com/aryanvasudev/VoiceKey/releases) page:

| System | Recommended Download | How to Install |
| :--- | :--- | :--- |
| **Windows** | `VoiceKey_<version>_x64-setup.exe` | Double-click the `.exe` installer and follow the setup wizard. |
| **Linux (Universal)** | `VoiceKey_<version>_amd64.AppImage` | Download, right-click $\rightarrow$ **Properties** $\rightarrow$ **Allow executing as program**, and double-click to run. |
| **Ubuntu / Debian** | `VoiceKey_<version>_amd64.deb` | Double-click to install via your Software Center, or run `sudo dpkg -i VoiceKey*.deb`. |
| **Fedora / RHEL** | `VoiceKey-<version>-1.x86_64.rpm` | Install via Software Center or run `sudo rpm -i VoiceKey*.rpm`. |
| **Android** | `voicekey-<version>-android.apk` | Download onto your phone, tap to install, and enable the VoiceKey keyboard in **Settings**. |

### Linux Quick Setup Script
If you prefer installing from the terminal, run the automated desktop installer script included in the repository:

```bash
chmod +x install.sh
./install.sh
```

This script automatically sets up the VoiceKey desktop launcher, system tray icon, and background service.

> [!IMPORTANT]
> **Linux Wayland & X11 Auto-Paste Permissions:**
> To paste text automatically without requiring administrator (`sudo`) privileges, your user account needs access to `/dev/uinput`. The `install.sh` script sets this up for you automatically. If installing manually:
> ```bash
> sudo cp scripts/99-voicekey-uinput.rules /etc/udev/rules.d/
> sudo udevadm control --reload-rules && sudo udevadm trigger
> sudo usermod -aG input "$USER"
> ```
> *(Log out and log back in once for the permission to apply.)*

---

## How to Use

### 1. Start VoiceKey
Launch **VoiceKey** from your application menu or desktop shortcut.
- A small floating microphone pill will appear on your screen.
- A VoiceKey icon will appear in your system tray (taskbar notification area):
  - 🟢 **Green:** Ready & idle
  - 🔴 **Red:** Recording your voice
  - 🟡 **Yellow:** Transcribing speech

### 2. Dictate Your Text
Place your cursor in any text box (such as an email, text message, or document):
- **Toggle Mode (default):** Tap `Ctrl+Shift+Space` (or `F9`), speak your sentence, and tap the shortcut again. VoiceKey will transcribe your speech and paste it instantly.
- **Hold-to-Talk Mode:** Press and hold your hotkey, speak, and let go of the key to paste immediately.

### 3. Spoken Punctuation
VoiceKey automatically converts spoken commands into written punctuation:

| Say | VoiceKey Types |
| :--- | :--- |
| *"hello world comma how are you question mark"* | `hello world, how are you?` |
| *"first line new line second line"* | `first line`<br>`second line` |
| *"new paragraph"* | Starts a new paragraph |
| *"exclamation mark"* / *"colon"* / *"hyphen"* | `!` / `:` / `-` |

### 4. Customizing Settings
Right-click or click the system tray icon to open **Settings**:
- **Audio Device:** Pick your preferred microphone.
- **Dictation:** Customize your hotkeys, toggle between Hold-to-Talk and Toggle mode, or adjust typing speed.
- **Vocabulary:** Teach VoiceKey your name, company terminology, or custom acronyms.
- **AI Models:** Download and switch between different speech models with one click.

---

## Choosing an AI Model

VoiceKey uses compact, optimized Whisper speech models. You can download and switch models right inside the desktop Settings window under the **Models** tab:

| Model | Download Size | Speed | Accuracy | Best For |
| :--- | :--- | :--- | :--- | :--- |
| **`tiny.en`** | ~75 MB | ⚡ Instant (<250ms) | Good | Quick messages, older laptops, battery efficiency |
| **`base.en`** | ~142 MB | 🚀 Very Fast (~400ms) | Great *(Recommended)* | Daily writing, emails, general dictation |
| **`small.en`** | ~466 MB | 🎯 Fast (~900ms) | Excellent | Accents, technical vocabulary, scientific terms |
| **`medium.en`**| ~1.5 GB | ⏱️ Balanced (~2.2s) | Maximum | Complex prose, multi-language dictation |

> [!TIP]
> **Recommendation:** Start with **`base.en`**. It provides the ideal balance of accuracy and sub-second speed for everyday typing.

---

## For Power Users & Developers

<details>
<summary><b>Command Line Interface (`voicekey-cli`)</b></summary>

VoiceKey includes a headless CLI tool for scripting, terminal integration, and keyboard shortcut binding in tiling window managers (like i3, Sway, or Hyprland):

```text
Usage: voicekey-cli <COMMAND>

Commands:
  doctor      Diagnose microphone, CPU instruction sets (AVX2/FMA/NEON), and models
  devices     List all detected audio input devices and identify the system default
  listen      Interactive one-step microphone test and terminal transcription
  toggle      Toggle dictation state (start recording if idle, stop & paste if active)
  paste       Inject text directly into active window with clipboard auto-restore
  transcribe  Transcribe any 16kHz WAV audio file offline
```

**Common Examples:**
```bash
# Check if your microphone and models are working properly
voicekey-cli doctor

# Try out a quick microphone recording test in your terminal
voicekey-cli listen -m base.en

# Bind to a custom hotkey in Sway / Hyprland config:
# bindsym $mod+d exec voicekey-cli toggle
```
</details>

<details>
<summary><b>Building from Source</b></summary>

If you want to build VoiceKey yourself or contribute to development:

**Requirements:**
- Rust 1.80+ (`rustup default stable`)
- C/C++ compiler (`gcc`, `clang`, or MSVC)
- CMake 3.15+

**Build commands:**
```bash
# Clone the repository
git clone https://github.com/aryanvasudev/VoiceKey.git
cd VoiceKey

# Build desktop application
cargo build --release -p voicekey-desktop

# Build CLI utility
cargo build --release -p voicekey-cli

# Run workspace tests
cargo test --workspace
```

**Android Native Modules (Optional):**
```bash
# Compile native libraries for Android (arm64-v8a & x86_64)
./scripts/build_android_native.sh arm64-v8a x86_64

# Package Android APK
./scripts/package_android_apk.sh
```
</details>

<details>
<summary><b>Project Architecture & Folder Structure</b></summary>

```text
VoiceKey/
├── android/                  # Android Studio project (VoiceKey IME keyboard app & AAR module)
├── crates/
│   ├── voicekey-core/        # Cross-platform audio capture (cpal), VAD, and Whisper GGML engine
│   ├── voicekey-desktop/     # Tauri v2 desktop shell, floating pill overlay, and tray controller
│   ├── voicekey-cli/         # Standalone verification, diagnosis, and scripting CLI
│   └── voicekey-android-ffi/ # UniFFI foreign function interface & Kotlin bindings
├── scripts/                  # Packaging scripts, udev rules, and desktop installer
├── install.sh                # Automated all-in-one Linux desktop installer
└── Cargo.toml                # Rust workspace definition
```
</details>
