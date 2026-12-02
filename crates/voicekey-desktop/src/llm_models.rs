//! Built-in Hugging Face GGUF model registry, resumable downloader, and SHA-256 verification.

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tracing::{error, info};

static ACTIVE_LLM_DOWNLOADS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));
static CANCEL_LLM_DOWNLOADS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

struct LlmDownloadGuard(String);
impl Drop for LlmDownloadGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE_LLM_DOWNLOADS.lock() {
            active.remove(&self.0);
        }
        if let Ok(mut cancelled) = CANCEL_LLM_DOWNLOADS.lock() {
            cancelled.remove(&self.0);
        }
    }
}

/// Specification of a curated built-in GGUF model preset from Hugging Face.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmModelPreset {
    pub id: String,
    pub name: String,
    pub filename: String,
    pub url: String,
    pub expected_sha256: String,
    pub size_bytes: u64,
    pub description: String,
}

/// UI-safe model status payload (omits raw technical sizes and parameters).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmModelInfoDto {
    pub id: String,
    pub name: String,
    pub is_downloaded: bool,
    pub description: String,
    pub is_active: bool,
    pub is_recommended: bool,
}

/// Progress event emitted over the Tauri event bus as `llm_download_progress`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmDownloadProgress {
    pub model_id: String,
    pub percentage: f32,
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
}

/// Curated Hugging Face GGUF presets with verified SHA-256 digests.
pub fn get_available_llm_presets() -> Vec<LlmModelPreset> {
    vec![
        LlmModelPreset {
            id: "qwen2.5-0.5b".into(),
            name: "Quick Polish".into(),
            filename: "qwen2.5-0.5b-instruct-q4_k_m.gguf".into(),
            url: "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/main/qwen2.5-0.5b-instruct-q4_k_m.gguf".into(),
            expected_sha256: "74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db".into(),
            size_bytes: 491_400_032,
            description: "Fastest everyday cleanup for fixing typos, filler words, and punctuation.".into(),
        },
        LlmModelPreset {
            id: "llama-3.2-1b".into(),
            name: "Balanced Writer".into(),
            filename: "Llama-3.2-1B-Instruct-Q4_K_M.gguf".into(),
            url: "https://huggingface.co/bartowski/Llama-3.2-1B-Instruct-GGUF/resolve/main/Llama-3.2-1B-Instruct-Q4_K_M.gguf".into(),
            expected_sha256: "6f85a640a97cf2bf5b8e764087b1e83da0fdb51d7c9fab7d0fece9385611df83".into(),
            size_bytes: 807_694_464,
            description: "Well-rounded rewrites for messages, notes, and structured bullet points.".into(),
        },
        LlmModelPreset {
            id: "qwen2.5-1.5b".into(),
            name: "Deep Rewrite".into(),
            filename: "qwen2.5-1.5b-instruct-q4_k_m.gguf".into(),
            url: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf".into(),
            expected_sha256: "6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e".into(),
            size_bytes: 1_117_320_736,
            description: "Most capable formatting for longer paragraphs, tone shifts, and technical notes.".into(),
        },
    ]
}

/// Directory storing downloaded GGUF models (`<data_dir>/voicekey/models/llm`).
pub fn get_llm_models_dir() -> PathBuf {
    if let Some(data_dir) = dirs::data_dir() {
        return data_dir.join("voicekey").join("models").join("llm");
    }
    std::env::temp_dir()
        .join("voicekey")
        .join("models")
        .join("llm")
}

/// Find a valid, non-truncated GGUF file on disk for the given model ID.
pub fn resolve_llm_model_path(model_id: &str) -> Option<PathBuf> {
    let preset = get_available_llm_presets()
        .into_iter()
        .find(|p| p.id == model_id)?;
    let path = get_llm_models_dir().join(&preset.filename);
    let min_bytes = preset.size_bytes / 2;
    if path.is_file()
        && fs::metadata(&path)
            .map(|m| m.len() >= min_bytes)
            .unwrap_or(false)
    {
        Some(path)
    } else {
        None
    }
}

/// Return UI-ready status for all curated built-in AI models.
pub fn get_llm_models_info(active_model_id: &str) -> Vec<LlmModelInfoDto> {
    get_available_llm_presets()
        .into_iter()
        .map(|p| {
            let is_downloaded = resolve_llm_model_path(&p.id).is_some();
            let is_recommended = p.id == "qwen2.5-0.5b";
            let is_active = p.id == active_model_id;
            LlmModelInfoDto {
                id: p.id,
                name: p.name,
                is_downloaded,
                description: p.description,
                is_active,
                is_recommended,
            }
        })
        .collect()
}

/// Request cancellation of an in-progress GGUF download.
pub fn cancel_llm_download(model_id: &str) {
    if let Ok(mut cancelled) = CANCEL_LLM_DOWNLOADS.lock() {
        cancelled.insert(model_id.to_string());
    }
}

fn is_download_cancelled(model_id: &str) -> bool {
    CANCEL_LLM_DOWNLOADS
        .lock()
        .map(|c| c.contains(model_id))
        .unwrap_or(false)
}

/// Delete a downloaded GGUF model and any partial `.download` file from disk.
pub fn delete_llm_model(model_id: &str) -> Result<(), String> {
    let preset = get_available_llm_presets()
        .into_iter()
        .find(|p| p.id == model_id)
        .ok_or_else(|| format!("Unknown AI model '{model_id}'"))?;

    let dir = get_llm_models_dir();
    let final_path = dir.join(&preset.filename);
    let tmp_path = dir.join(format!("{}.download", preset.filename));

    if final_path.exists() {
        fs::remove_file(&final_path).map_err(|e| format!("Failed to remove model file: {e}"))?;
    }
    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }
    Ok(())
}

fn emit_progress(
    app: &AppHandle,
    model_id: &str,
    percentage: f32,
    status: &str,
    error: Option<String>,
) {
    let _ = app.emit(
        "llm_download_progress",
        LlmDownloadProgress {
            model_id: model_id.to_string(),
            percentage,
            status: status.to_string(),
            error,
        },
    );
}

/// Verify the SHA-256 digest of a file on disk.
pub fn verify_file_sha256(path: &PathBuf, expected_hex: &str) -> Result<bool, String> {
    let mut file =
        File::open(path).map_err(|e| format!("Failed to open file for verification: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Read error during verification: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = format!("{:x}", hasher.finalize());
    Ok(digest.eq_ignore_ascii_case(expected_hex))
}

/// Download a curated GGUF model with HTTP Range resume and SHA-256 verification.
pub async fn download_llm_model(app: AppHandle, model_id: String) -> Result<PathBuf, String> {
    let preset = get_available_llm_presets()
        .into_iter()
        .find(|p| p.id == model_id)
        .ok_or_else(|| format!("Unknown AI model '{model_id}'"))?;

    if let Some(existing) = resolve_llm_model_path(&model_id) {
        emit_progress(&app, &model_id, 100.0, "complete", None);
        return Ok(existing);
    }

    {
        let mut active = ACTIVE_LLM_DOWNLOADS
            .lock()
            .map_err(|_| "Download lock poisoned".to_string())?;
        if active.contains(&model_id) {
            return Err("Download already in progress.".to_string());
        }
        active.insert(model_id.clone());
    }
    if let Ok(mut cancelled) = CANCEL_LLM_DOWNLOADS.lock() {
        cancelled.remove(&model_id);
    }
    let _guard = LlmDownloadGuard(model_id.clone());

    let dir = get_llm_models_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create AI models directory: {e}"))?;

    let final_path = dir.join(&preset.filename);
    let tmp_path = dir.join(format!("{}.download", preset.filename));

    let mut existing_bytes = fs::metadata(&tmp_path).map(|m| m.len()).unwrap_or(0);
    if existing_bytes > preset.size_bytes {
        let _ = fs::remove_file(&tmp_path);
        existing_bytes = 0;
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let mut req = client.get(&preset.url);
    if existing_bytes > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={existing_bytes}-"));
    }

    let resp = req.send().await.map_err(|e| {
        let msg = format!("Network error: {e}");
        emit_progress(&app, &model_id, 0.0, "error", Some(msg.clone()));
        msg
    })?;

    if !resp.status().is_success() && resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        let msg = format!("Download failed with HTTP {}", resp.status());
        emit_progress(&app, &model_id, 0.0, "error", Some(msg.clone()));
        return Err(msg);
    }

    let is_resumed = resp.status() == reqwest::StatusCode::PARTIAL_CONTENT && existing_bytes > 0;
    let total_bytes = if is_resumed {
        existing_bytes
            + resp
                .content_length()
                .unwrap_or(preset.size_bytes.saturating_sub(existing_bytes))
    } else {
        existing_bytes = 0;
        resp.content_length().unwrap_or(preset.size_bytes)
    };

    let mut file = if is_resumed {
        OpenOptions::new()
            .append(true)
            .open(&tmp_path)
            .map_err(|e| format!("Failed to resume partial file: {e}"))?
    } else {
        File::create(&tmp_path).map_err(|e| format!("Failed to create download file: {e}"))?
    };

    let mut downloaded = existing_bytes;
    let mut last_emit = Instant::now();
    let initial_pct = if total_bytes > 0 {
        (downloaded as f64 / total_bytes as f64 * 100.0) as f32
    } else {
        0.0
    };
    emit_progress(&app, &model_id, initial_pct, "downloading", None);

    let mut stream = resp.bytes_stream();
    while let Some(chunk_res) = stream.next().await {
        if is_download_cancelled(&model_id) {
            emit_progress(&app, &model_id, 0.0, "cancelled", None);
            return Err("Download cancelled.".to_string());
        }
        let chunk = chunk_res.map_err(|e| {
            let msg = format!("Download interrupted: {e}");
            emit_progress(&app, &model_id, 0.0, "error", Some(msg.clone()));
            msg
        })?;
        file.write_all(&chunk)
            .map_err(|e| format!("Disk write error: {e}"))?;
        downloaded += chunk.len() as u64;

        if last_emit.elapsed() >= Duration::from_millis(200) {
            let pct = if total_bytes > 0 {
                (downloaded as f64 / total_bytes as f64 * 100.0).min(99.5) as f32
            } else {
                0.0
            };
            emit_progress(&app, &model_id, pct, "downloading", None);
            last_emit = Instant::now();
        }
    }
    file.flush().map_err(|e| format!("File flush error: {e}"))?;
    drop(file);

    emit_progress(&app, &model_id, 99.5, "verifying", None);

    let tmp_clone = tmp_path.clone();
    let expected = preset.expected_sha256.clone();
    let verified = tokio::task::spawn_blocking(move || verify_file_sha256(&tmp_clone, &expected))
        .await
        .map_err(|e| format!("Verification task failed: {e}"))??;

    if !verified {
        let _ = fs::remove_file(&tmp_path);
        let msg = "Downloaded file failed integrity check. Please try again.".to_string();
        error!("SHA-256 mismatch for {}", preset.filename);
        emit_progress(&app, &model_id, 0.0, "error", Some(msg.clone()));
        return Err(msg);
    }

    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&tmp_path, &final_path)
        .map_err(|e| format!("Failed to finalize model file: {e}"))?;
    info!(
        "Downloaded and verified built-in AI model: {}",
        final_path.display()
    );
    emit_progress(&app, &model_id, 100.0, "complete", None);

    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_llm_presets_valid_and_plain_names() {
        let presets = get_available_llm_presets();
        assert_eq!(presets.len(), 3);
        for p in &presets {
            assert!(!p.id.is_empty());
            assert!(!p.name.is_empty());
            assert!(p.url.starts_with("https://huggingface.co/"));
            assert_eq!(p.expected_sha256.len(), 64);
            assert!(p.size_bytes > 100_000_000);
            assert!(!p.name.contains("0.5B") && !p.name.contains("1B") && !p.name.contains("1.5B"));
        }
    }
}
