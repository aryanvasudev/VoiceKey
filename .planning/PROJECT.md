# VoiceKey

Cross-platform, 100% offline hotkey-driven voice dictation with hardware-level auto-paste for Linux, Windows, and Android.

## Tech Stack
- **Core Engine (`crates/voicekey-core`):** Pure Rust DSP (`cpal` audio capture, `rubato` 16kHz resampling, 200ms circular pre-roll), VAD (`EnergyVad`, `AdaptiveVad`), quantized GGML `whisper-rs` (`whisper.cpp`) inference, text normalization/spoken punctuation, local LLM transform / offline fallback, IPC server, and native input injection (`/dev/uinput` / `ydotool` / `xdotool` + Wayland/X11 clipboard on Linux; Win32 `SendInput` + named pipes on Windows).
- **Desktop Shell (`crates/voicekey-desktop`):** Tauri v2 + Tokio actor state machine, global shortcuts (`tauri-plugin-global-shortcut`), native system tray, draggable floating recording overlay with live streaming captions, multi-tab Settings UI, and SHA-256 verified GGML model manager.
- **Headless CLI (`crates/voicekey-cli`):** Diagnostic (`doctor`, `devices`), recording/transcription (`record`, `transcribe`, `listen`, `stream`), auto-paste (`paste`), LLM transform (`transform`), and daemon IPC (`toggle`, `start`, `stop`, `cancel`, `status`) tool.
- **Android IME & Core FFI (`crates/voicekey-android-ffi`, `android/`):** UniFFI Kotlin bindings (`arm64-v8a`, `x86_64`), custom `InputMethodService` voice keyboard with `AudioRecord` foreground service, waveform UI, and on-device model manager.
