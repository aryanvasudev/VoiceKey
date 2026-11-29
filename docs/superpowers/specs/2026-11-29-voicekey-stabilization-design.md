# VoiceKey Cross-Platform Stabilization & Hardening Design Specification

**Date:** 2026-11-29  
**Target Scope:** `voicekey-core`, `voicekey-cli`, `voicekey-desktop`, `voicekey-android-ffi`, `android/`, CI/CD workflows, install scripts, and repository hygiene  
**Out of Scope (Queued):** Phase 18 (Wireless Remote Microphone) and Phase 19 (Multilingual Speech & Instant Translation) remain queued until Phases 17.1–17.5 complete.

---

## 1. Strategic Decisions

1. **Legacy Python v1 Removal:**  
   Remove legacy Python v1 (`src/voicekey/`, `tests/`, `pyproject.toml`, `uv.lock`, `.python-version`, `test_mic.wav`) rather than releasing it alongside v2. Python v1 (`0.1.0`) is Linux-Wayland-only, relies on conflicting entrypoints (`voicekey`, `voicekeyd`), incompatible IPC JSON schema (`~/.local/state/voicekey/daemon.sock`), unverified model downloads, and outdated system setup. Full git history remains preserved prior to Phase 17.1.
2. **Release Asset Cleanup:**  
   Delete helper binaries (`linuxdeploy-*.AppImage`) accidentally uploaded to GitHub Releases `v0.2.1` and `v0.2.2`, clean `SHA256SUMS-linux-x86_64.txt`, and harden `.github/workflows/release.yml` so future releases never include build tools or partial bundles.
3. **Android Release Signing & R8:**  
   Replace hardcoded `signingConfigs.getByName("debug")` with environment/property-driven release signing (`ANDROID_KEYSTORE_PATH`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`), enable `isMinifyEnabled = true` + `isShrinkResources = true` with complete JNA/UniFFI R8 keep rules, and keep an explicit opt-in CI fallback flag (`VOICEKEY_ALLOW_DEBUG_SIGNING=true`) with warning annotation only until repository secrets are populated.
4. **Desktop Hotkeys (`voicekey-desktop`):**  
   Register only the user's configured global hotkey binding, falling back to `F9` only when primary shortcut registration fails rather than unconditionally hijacking both `Ctrl+Shift+Space` and `F9` globally.
5. **Queued Feature Phases:**  
   Insert Phases `17.1`–`17.5` before `Phase 18` in `.planning/ROADMAP.md` so Phases `18` and `19` remain cleanly queued without breaking `.planning/18-CONTEXT.md` or `.planning/18-PLAN.md`.

---

## 2. Architecture & Component Fix Design

### Phase 17.1 — Repo Hygiene, Legacy Python Removal & CI/Release Pipeline
- **Repository Cleanup:** Remove `src/voicekey/`, `tests/`, `pyproject.toml`, `uv.lock`, `.python-version`, `test_mic.wav`, `.cargo/config.toml` (hardcoded `/home/aryan` paths), duplicate `crates/voicekey-android-ffi/bindings/kotlin/`, and generated `crates/voicekey-desktop/gen/schemas/` (verify `tauri_build::build()` succeeds cleanly). Add root `LICENSE` (MIT) and track `Cargo.lock` in git (updating `.gitignore`).
- **Release Workflow (`.github/workflows/release.yml`):**
  - Build Linux, Windows, and Android in parallel jobs uploading staged artifacts via `actions/upload-artifact@v4`, followed by a single `publish-release` job (`needs: [build-linux, build-windows, build-android]`) that computes consolidated `SHA256SUMS.txt` and creates/updates the GitHub Release atomically.
  - Use explicit asset paths (`VoiceKey_*.AppImage`, `VoiceKey_*.deb`, `VoiceKey_*.rpm`, `*-setup.exe`, `*.msi`) with strict existence checks (no silent `2>/dev/null || true`).
  - Package standalone Linux CLI tarballs without broken repo-only scripts (or provide clean CLI installer mode), restore clean `PATH` on Windows before `bash` steps, and version Android release filenames (`voicekey-v${VERSION}.apk`, `voicekey-core-v${VERSION}.aar`).
- **CI Workflow (`.github/workflows/ci.yml`):**
  - Keep Linux & Windows workspace `fmt`, `clippy --all-targets --all-features`, and `cargo test`.
  - Expand `android` job to run `cargo clippy -p voicekey-android-ffi --target aarch64-linux-android` (or `--all-features`), verify `git diff --exit-code` on generated UniFFI Kotlin bindings, run `./gradlew :voicekey-core:test :app:test`, and verify `:app:assembleDebug` + `:app:assembleRelease`.

### Phase 17.2 — Core Engine & CLI Reliability (`voicekey-core`, `voicekey-cli`)
- **Errors (`error.rs`):** Add `Clipboard`, `Input`, `Ipc`, `Config` variants to `CoreError`.
- **Terminal Detection (`input/terminal.rs`):**
  - Replace `.contains("st")` substring matching with exact normalized executable/class matching across Windows (`GetWindowThreadProcessId` + `QueryFullProcessImageNameW`), Hyprland (`hyprctl activewindow -j` JSON parsing), Sway (`swaymsg -t get_tree` focused-node traversal), X11 (`xprop`/`xdotool` `WM_CLASS` tokens), and GNOME/KDE Wayland terminals. Distinguish modern Windows Terminal (`wt`/`windowsterminal.exe`, `Ctrl+Shift+V`) from classic console host (`cmd.exe`/`powershell.exe`, `Ctrl+V`).
- **Clipboard & Injection (`input/clipboard.rs`, `input/injector.rs`):**
  - Enable Wayland clipboard data-control where appropriate and ensure `wl-copy` closes stdio cleanly and reaps its child process without zombies; remove `.max(400)` override and cancel stale clipboard-restore timers via monotonic generation counter; reset broken clipboard handles on error.
  - Guard `uinput` and Win32 `SendInput` modifier state with RAII release guards on failure, invalidate poisoned `PERSISTENT_UINPUT`, avoid holding mutexes across `thread::sleep`, and wait/clear physically held modifiers so hotkeys like `Ctrl+Shift+Space` don't distort `Ctrl+V` into `Ctrl+Shift+V`.
- **Whisper & Streaming DSP (`engine/whisper.rs`, `engine/streaming.rs`, `audio/resampler.rs`, `audio/capture.rs`, `vad/`):**
  - Guard `WhisperEngine`: reject/zero-pad sub-minimum inputs (`< 400` samples) safely, clamp `threads >= 1`, reject negative `n_segments` & interior NULs, explicitly pass `params.set_language(None)` for auto-detection, and fix segment-join spacing before punctuation/contractions.
  - Fix `AudioResampler`: properly account for `FftFixedInOut::output_delay()` + zero-flush tail so short audio isn't zeroed out, and reuse stateful resamplers across streaming chunks.
  - Fix `AudioRecorder`: eliminate `.lock().unwrap()`, move stream start/pause ordering so pre-roll never steals recording tail on `stop()`, support `I32`/`I24`/`F64`/`I8`/`U8`/`U32` sample formats, make Linux mic unmute opt-in/non-blocking, add incremental sample draining (`O(1)` per streaming tick), and gate `cpal` dependencies cleanly off `target_os = "android"`.
  - Harden `EnergyVad`, `AdaptiveVad`, and `StreamingTranscriber` against `frame_size == 0`, `sample_rate == 0`, inconsistent `peak` vs `energy_threshold`, arbitrary chunk lengths, and unbounded speech buffers.
- **Text, LLM, IPC & CLI (`text/`, `llm/`, `ipc/mod.rs`, `hotkey/mod.rs`, `voicekey-cli`):**
  - Preserve decimals, times, versions, filenames, and URLs in `apply_spoken_punctuation`; preserve `\n`; fix hyphen trailing space (`next-item`); strengthen hallucination stripping and empty-base prompt handling.
  - Fix UTF-8 char-boundary panics in `llm/templates.rs`; fix `/v1/v1/models`, bounded JSON reads, `LazyLock` regexes, filler word `"like"` heuristic, comma splitting, and `VoiceToCode` punctuation spacing in `llm/client.rs`.
  - Harden Unix `IpcServer` (no `chmod` on `/tmp`, bounded line size, timeouts, connection cap) and implement Windows named-pipe IPC so CLI controls work cross-platform.
  - Fix `voicekey-cli`: allow disabling `--spoken-punct`, validate `--duration`, handle `EPIPE`, validate `--mode`, remove unverified `/tmp/voicekey/models` lookup, fix `handle_stream` `--auto-commit` duplication & EOF hang.

### Phase 17.3 — Desktop App (`voicekey-desktop`) & Linux System Integration
- **Tauri v2 Capabilities (`capabilities/default.json`):** Grant explicit window/event/autostart/global-shortcut/app permissions to `overlay` and `settings`.
- **State Actor & Audio (`state.rs`):** Safe UTF-8 char truncation (`chars().take(47)`), `spawn_blocking` for `WhisperEngine::load_from_file`, invalidate cached engine on vocabulary/punctuation/thread updates, poison-safe mutex access, strict VAD gating, incremental `StreamingTranscriber` integration.
- **UI & Shell (`main.rs`, `commands.rs`, `tray.rs`, `settings.rs`, `models.rs`, `ui/index.html`):**
  - Keep overlay visible during `Transcribing`/`Pasting` states and prevent mute-state overlay lockups; parse `--settings` and `--minimized` on startup and in `single_instance`; hide Settings on close instead of destroying it; manage `Arc<TrayController>` for live tray sync and persist tray autostart toggle.
  - Cache settings in shared memory (`RwLock`) instead of disk reads on every hotkey event; register primary hotkey only (fallback on registration failure); use atomic settings saves and monitor-clamped `(>= 0, >= 0)` coordinates; add HTTP timeouts, div-by-zero guards, and SHA-256 disk validation in `models.rs`; replace unsafe `innerHTML` in UI and dynamically size overlay height for streaming text.
- **Linux Installers & Docs:** Fix `install.sh` (`--cli-only` unit bug, removed `|| true` masking), `scripts/install_linux_desktop.sh`, `scripts/install_systemd_service.sh` (`voicekey-desktop` + `PassEnvironment`), `scripts/setup_gnome_hotkey.sh` (`voicekey-cli toggle`, no forced `F9` conflict), `scripts/voicekey.desktop` (`--settings`), `scripts/verify_installation.py` (Rust v2 verification), and `README.md`.

### Phase 17.4 — Android Runtime, IME, Audio & Packaging (`voicekey-android-ffi`, `android/`)
- **Native Build & UniFFI (`build_android_native.sh`, `voicekey-android-ffi/src/lib.rs`, `VoiceKeyCore.kt`):**
  - Copy `libc++_shared.so` per ABI into `jniLibs/`, validate threads `>= 1` safely, regenerate Kotlin bindings including `voicekey_transform_text` and `voicekey_adaptive_vad_check_silence`, implement `AutoCloseable`/`close()` in `VoiceKeyCore`, reduce float list churn where supported cleanly.
- **Signing, ProGuard, F-Droid & Packaging (`build.gradle.kts`, `package_android_*.sh`, `fdroid/`):**
  - Env-driven release signing + R8 enabled + complete JNA/UniFFI rules; remove hardcoded `/home/aryan` paths and stale `0.2.0` dead fallback code in scripts; update F-Droid metadata with native Rust/NDK prebuild steps and current version.
- **IME, Service, Recorder, Models & Settings (`android/app/...`):**
  - Fix `VoiceKeyAudioRecordingService.stop()` (`stopService` + Android 14+ guards + cleanup on start failure).
  - Fix `VoiceKeyAudioRecorder`: clean pre-roll reset without cross-session leakage, check `getMinBufferSize()` and `RECORDSTATE_RECORDING`, synchronize thread join prior to `release()`, eliminate spin loops and `NaN` amplitudes, use `AudioSource.VOICE_RECOGNITION`.
  - Fix `VoiceKeyInputMethodService`: off-main-thread synchronized engine load, live preference invalidation, auto language detection for multilingual models, safe `handleEnter` (`IME_ACTION_UNSPECIFIED` + multiline), surrogate-safe backspace, picker fallback, VAD check before Whisper, UI concurrency guards, cancellation in `onFinishInputView`/`onDestroy`, denied permission Settings launch, layout overlap/touch-target/accessibility fixes.
  - Fix `VoiceKeyModelManager` & `SettingsActivity`: enforce SHA-256 + `sizeBytes` checks on discovery/activation, clean connection/redirect handling, download mutex + cancellation + disk space + throttled progress, background download survival across rotation, expose `small.en`/threads/delete UI, attach listeners after loading prefs.

### Phase 17.5 — Cross-Platform End-to-End Verification & Regression Suite
- Repair `VoiceKeyCoreTest.kt` (dynamic version assertion + host library build integration so all FFI tests execute via `./gradlew test`) and rewrite `VoiceKeyAudioRecorderTest.kt` / `VoiceKeyModelManagerTest.kt` to test real production logic.
- Expand Rust unit & integration tests across `voicekey-core`, `voicekey-cli`, and `voicekey-desktop` covering every bug class fixed in Phases 17.1–17.4.
- Execute clean workspace verification (`cargo fmt`, `cargo clippy` desktop + android target + `--all-features`, `cargo test --workspace`, `cargo-ndk` + ELF/APK inspection, `./gradlew test`, `./gradlew :app:assembleRelease`) without skipped or broken checks.
