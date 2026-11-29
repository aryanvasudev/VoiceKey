# VoiceKey Cross-Platform Stabilization Implementation Plan

> **Execution Methodology:** Follow systematic TDD debugging per bug: write/run a failing reproduction test first where practical, fix the root cause cleanly without duplicating logic, and run complete verification after each phase before moving on.

**Spec:** [2026-11-29-voicekey-stabilization-design.md](file:///home/aryan/Documents/Projects/VoiceKey/docs/superpowers/specs/2026-11-29-voicekey-stabilization-design.md)  
**Roadmap:** [.planning/ROADMAP.md](file:///home/aryan/Documents/Projects/VoiceKey/.planning/ROADMAP.md) (Phases 17.1–17.5; Phases 18–19 stay queued)

---

## Phase 17.1 — Repo Hygiene, Legacy Python Removal & CI/Release Pipeline
1. **Clean tracked config & add root LICENSE / Cargo.lock:**
   - Remove `.cargo/config.toml` and redundant `crates/voicekey-android-ffi/bindings/kotlin/`.
   - Add MIT `LICENSE` at repo root.
   - Update `.gitignore` to track `Cargo.lock` and ignore `*.apk`, `*.jks`, `*.keystore`, `android/keystore.properties`, `release-dist/`, `.idea/`.
   - Verify whether `crates/voicekey-desktop/gen/schemas/` is cleanly generated at build time or unneeded in git; remove generated bloat if `tauri_build::build()` works cleanly without committed copies.
2. **Delete legacy Python v1:**
   - Remove `src/voicekey/`, `tests/`, `pyproject.toml`, `uv.lock`, `.python-version`, `test_mic.wav` (`git rm` tracked files + delete untracked `test_mic.wav`).
   - Update `.planning/PROJECT.md` to describe v2 Rust/Tauri/Android cleanly.
3. **Fix `.github/workflows/release.yml`:**
   - Gate release builds on tests (`cargo test --workspace`, `./gradlew test`), split build matrix cleanly from a single downstream `publish-release` job to eliminate `softprops/action-gh-release@v2` races, fix Linux `VoiceKey_*.AppImage` and Windows `*-setup.exe`/`*.msi` staging without `|| true`, fix Linux CLI tarball structure, fix Windows `PATH` around `git\usr\bin`, produce one consolidated `SHA256SUMS.txt` without self-hashing, add versioned Android artifacts & keystore secret support.
4. **Harden `.github/workflows/ci.yml`:**
   - Run `cargo clippy --workspace --all-targets --all-features -- -D warnings`.
   - Update `android` CI job (`ubuntu-24.04`, caches, `clippy` on Android target, `git diff --exit-code` on generated UniFFI bindings, `./gradlew :voicekey-core:test :app:test`, `:app:assembleDebug`).
5. **Phase 17.1 Verification:** Validate workflow YAML syntax (`python3 -c "import yaml; ..."` / `actionlint` if available), confirm clean `cargo check/clippy/test` without `.cargo/config.toml`.

## Phase 17.2 — Core Engine & CLI Reliability (`voicekey-core`, `voicekey-cli`)
1. **Core Errors & Cargo Manifest (`error.rs`, `voicekey-core/Cargo.toml`):**
   - Add `Clipboard`, `Input`, `Ipc`, `Config` variants to `CoreError`.
   - Move `cpal` under `[target.'cfg(not(target_os = "android"))'.dependencies]` and configure `arboard` cleanly (trim image codecs, enable Wayland support if compatible).
2. **Terminal Detection (`input/terminal.rs`):**
   - Implement exact basename/class matching across Windows, Hyprland (`serde_json`), Sway (focused node traversal), X11 (`WM_CLASS` tokens), and GNOME/KDE Wayland; remove substring `"st"` trap; distinguish classic conhost vs Windows Terminal. Add thorough unit tests.
3. **Clipboard & Key Injection (`input/clipboard.rs`, `input/injector.rs`):**
   - Clean `wl-copy` stdio & wait on child process to avoid zombies; honor exact `restore_delay_ms`; add monotonic paste generation token to prevent concurrent restore clobbering; refresh broken `arboard` instance on error.
   - Add RAII modifier release guards on `uinput`/`SendInput` errors, clear broken persistent `uinput`, narrow lock duration, handle held physical modifiers (`Shift`/`Ctrl`/`Alt`), and add `--clearmodifiers` / layout notes for fallback tools.
4. **Audio Capture & Resampler (`audio/capture.rs`, `audio/resampler.rs`, `audio/wav.rs`, `audio/buffer.rs`, `audio/downmix.rs`, `audio/feedback.rs`):**
   - Fix `AudioResampler` `output_delay()` trimming/tail-flushing and add stateful streaming resampler support; verify short-clip frequency/energy preservation in tests.
   - Fix `AudioRecorder`: correct `start()`/`stop()` ordering (no tail-to-start pre-roll contamination), support `I32`/`I24`/`F64`/`I8`/`U8`/`U32` formats, replace `.lock().unwrap()`, add recording max cap, add incremental sample cursor (`O(1)` streaming reads), avoid blocking subprocesses on Linux `start()`.
   - Harden `read_wav` error propagation, `PreRollBuffer(0)` handling, mono `downmix_to_mono` clamping, `play_sound_cue` no-op guard on non-desktop targets.
5. **Whisper, VAD & Streaming (`engine/whisper.rs`, `engine/streaming.rs`, `vad/mod.rs`, `vad/streaming.rs`):**
   - Guard `< 400` samples safely, clamp `threads >= 1`, verify `n_segments >= 0`, reject NULs safely, fix `params.set_language(None)` for auto-detection, fix contraction/punctuation segment joins.
   - Guard `frame_size == 0` & `sample_rate == 0`, unify `EnergyVad` threshold behavior, handle arbitrary input chunk sizes cleanly in `AdaptiveVad`, bound `StreamingTranscriber` buffer and eliminate redundant tail inferences.
6. **Text, LLM, IPC & CLI (`text/*`, `llm/*`, `ipc/mod.rs`, `hotkey/mod.rs`, `voicekey-cli/src/main.rs`):**
   - Fix `spoken_punct.rs` decimals/versions/times/URLs/newlines/hyphens, `normalizer.rs` repeated tokens, `vocabulary.rs` empty base, and update `parity_tests.rs`.
   - Fix `templates.rs` Unicode offset panic (`chars`/regex spans); fix `client.rs` `/v1` health URL, bounded `ureq` reads, `LazyLock` regexes, `"like"` filler bug, comma bullets, code spacing, and `ForcedMode::Custom`.
   - Harden Unix `IpcServer` (timeouts, line limits, safe directory perms) + implement Windows Named Pipe IPC in `ipc/mod.rs` + fix `HotkeyRouter` status initialization.
   - Fix `voicekey-cli`: `--no-spoken-punct`, `--duration` validation, `EPIPE`-safe flushing, untrusted `/tmp` removal, `--mode` validation, `stream` auto-commit deduplication & EOF termination, `doctor` diagnostics accuracy.
7. **Phase 17.2 Verification:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace`.

## Phase 17.3 — Desktop App (`voicekey-desktop`) & Linux System Integration
1. **Tauri Capabilities (`capabilities/default.json`):** Define explicit ACL permissions for `overlay` and `settings`.
2. **State Actor (`state.rs`):** Safe UTF-8 truncation, `spawn_blocking` model loading, full settings invalidation of `cached_engine`, poison-safe locks, VAD gating, and incremental `StreamingTranscriber` loop.
3. **Shell, Hotkeys, Tray, Settings, Models & UI (`main.rs`, `commands.rs`, `tray.rs`, `settings.rs`, `models.rs`, `ui/index.html`):**
   - Preserve overlay during `Transcribing`/`Pasting`, guard muted toggle, parse `--settings`/`--minimized` (CLI + `single_instance`), close-to-hide for Settings window, manage `TrayController` state & sync autostart setting.
   - Cache settings in shared `RwLock` for hotkey handler, register primary shortcut only (+ fallback only on primary failure), atomic monitor-clamped settings saves, HTTP timeouts/integrity checks/div-by-zero fix in `models.rs`, XSS-safe DOM rendering & dynamic overlay height in `ui/index.html`.
4. **Linux Scripts & Docs:** Fix `install.sh`, `scripts/install_linux_desktop.sh`, `scripts/install_systemd_service.sh`, `scripts/setup_gnome_hotkey.sh`, `scripts/voicekey.desktop`, `scripts/verify_installation.py`, and `README.md`.
5. **Phase 17.3 Verification:** `cargo clippy` & `cargo test -p voicekey-desktop`, test desktop binary startup/CLI/UI/ACL loading (`--settings`, `--minimized`), validate shell scripts (`bash -n` / `shellcheck` if installed).

## Phase 17.4 — Android Runtime, IME, Audio & Packaging (`voicekey-android-ffi`, `android/`)
1. **Native Build & UniFFI (`build_android_native.sh`, `voicekey-android-ffi/src/lib.rs`, `VoiceKeyCore.kt`):**
   - Bundle `libc++_shared.so` into `jniLibs/<abi>/`, fix bash target array & OS host lib detection, clamp `threads >= 1`, regenerate `voicekey_android_ffi.kt`, expose `AutoCloseable`, `transformText`, `adaptiveVadCheckSilence` in `VoiceKeyCore.kt`.
2. **Gradle Signing, R8, F-Droid & Packaging (`build.gradle.kts`, `proguard-rules.pro`, `AndroidManifest.xml`, `package_android_*.sh`, `fdroid/`):**
   - Configure env/keystore release signing + enable R8 shrinking (`isMinifyEnabled = true`, `isShrinkResources = true`) with complete ProGuard rules; fix `allowBackup` / `targetSdk` warnings; clean Android packaging scripts and F-Droid build metadata.
3. **Foreground Service & AudioRecorder (`VoiceKeyAudioRecordingService.kt`, `VoiceKeyAudioRecorder.kt`, `WaveformView.kt`):**
   - Use `stopService` cleanly + catch `SecurityException`/`ForegroundServiceStartNotAllowedException`; eliminate stale pre-roll leakage, check `getMinBufferSize` & `RECORDSTATE_RECORDING`, synchronize thread join before `release()`, prevent busy-spin & `NaN` propagation, use `VOICE_RECOGNITION`.
4. **IME, Model Manager & Settings (`VoiceKeyInputMethodService.kt`, `VoiceKeyModelManager.kt`, `SettingsActivity.kt`, layouts/XML):**
   - Synchronized async model loading off Main thread, live settings invalidation, multilingual auto-detection, safe `handleEnter` / surrogate backspace / picker fallback, VAD check before Whisper, permission prompt/redirect to `SettingsActivity`, accessibility/overlap/touch-target/insets layout fixes.
   - SHA-256 + `sizeBytes` enforcement on model verification/activation, clean connection/redirect/cancellation/disk-space/throttled progress handling, background download survival, UI cards for `small.en`/threads/model management, listener ordering.
5. **Phase 17.4 Verification:** Rebuild native Android `.so`s via `scripts/build_android_native.sh`, verify `libc++_shared.so` & new symbols via `readelf`/`nm`/`unzip -l`, verify `:app:assembleRelease` APK with R8 enabled.

## Phase 17.5 — Cross-Platform End-to-End Verification & Test Hardening
1. Fix `VoiceKeyCoreTest.kt` and automate host `.so` resolution inside Gradle test configuration (`JAVA_HOME=/home/aryan/.local/opt/jdk-17.0.21.1+2`).
2. Add comprehensive regression tests across Kotlin (`VoiceKeyAudioRecorderTest`, `VoiceKeyModelManagerTest`) and Rust (`voicekey-core`, `voicekey-cli`, `voicekey-desktop`, `voicekey-android-ffi`).
3. Run complete final verification across every platform toolchain and confirm clean `git status` & docs.
