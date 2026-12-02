//! Managed local `llama-server` background runtime on `127.0.0.1:<ephemeral_port>`.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;
use tracing::{error, info, warn};

/// Runtime status returned to the frontend.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LlmRuntimeStatus {
    pub running: bool,
    pub ready: bool,
    pub endpoint: Option<String>,
    pub model_id: Option<String>,
    pub status: String,
    pub error: Option<String>,
}

struct RuntimeAsset {
    url: &'static str,
    sha256: &'static str,
    is_zip: bool,
}

fn current_platform_asset() -> Result<RuntimeAsset, String> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        return Ok(RuntimeAsset {
            url: "https://github.com/ggml-org/llama.cpp/releases/download/b12923/llama-b12923-bin-win-cpu-x64.zip",
            sha256: "dcf8868c631de6c4895bdeebd2f0b4640ab81b96385331c80222dab9fdf9b0d4",
            is_zip: true,
        });
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        return Ok(RuntimeAsset {
            url: "https://github.com/ggml-org/llama.cpp/releases/download/b12923/llama-b12923-bin-ubuntu-x64.tar.gz",
            sha256: "b22617e5a0d1cf74c51b1c55ecaa17c74dd5952922022e67500be8b1ac5854ca",
            is_zip: false,
        });
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        return Ok(RuntimeAsset {
            url: "https://github.com/ggml-org/llama.cpp/releases/download/b12923/llama-b12923-bin-macos-arm64.tar.gz",
            sha256: "420ab4ec3c23b2515a1700521d04e94e9cd484b2a999468c8a39ec49922076e1",
            is_zip: false,
        });
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        return Ok(RuntimeAsset {
            url: "https://github.com/ggml-org/llama.cpp/releases/download/b12923/llama-b12923-bin-macos-x64.tar.gz",
            sha256: "c66ba7c1dda90fae085b4b867d380fe00fd52c59f5973afa9e4fbaee1703bfee",
            is_zip: false,
        });
    }
    #[allow(unreachable_code)]
    Err("Built-in AI runtime is not available for this OS/architecture.".to_string())
}

#[cfg(target_os = "windows")]
struct WinJobHandle(isize);

#[cfg(target_os = "windows")]
impl Drop for WinJobHandle {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0 as _);
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn assign_child_to_kill_job(child: &Child) -> Option<WinJobHandle> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            CloseHandle(job);
            return None;
        }
        if AssignProcessToJobObject(job, child.as_raw_handle() as _) == 0 {
            CloseHandle(job);
            return None;
        }
        Some(WinJobHandle(job as isize))
    }
}

struct RuntimeState {
    child: Option<Child>,
    #[cfg(target_os = "windows")]
    _job: Option<WinJobHandle>,
    port: Option<u16>,
    model_id: Option<String>,
    status: String,
    error: Option<String>,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            child: None,
            #[cfg(target_os = "windows")]
            _job: None,
            port: None,
            model_id: None,
            status: "stopped".to_string(),
            error: None,
        }
    }
}

/// Process manager for the local `llama-server` instance.
pub struct LlmRuntimeManager {
    inner: Mutex<RuntimeState>,
    lifecycle_lock: AsyncMutex<()>,
}

static GLOBAL_RUNTIME: LazyLock<LlmRuntimeManager> = LazyLock::new(LlmRuntimeManager::new);

/// Return the global `LlmRuntimeManager` singleton.
pub fn global_runtime() -> &'static LlmRuntimeManager {
    &GLOBAL_RUNTIME
}

/// Directory storing the managed `llama-server` runtime (`<data_dir>/voicekey/runtime`).
pub fn get_runtime_dir() -> PathBuf {
    if let Some(data_dir) = dirs::data_dir() {
        return data_dir.join("voicekey").join("runtime");
    }
    std::env::temp_dir().join("voicekey").join("runtime")
}

fn server_binary_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "llama-server.exe"
    }
    #[cfg(not(target_os = "windows"))]
    {
        "llama-server"
    }
}

/// Locate an existing `llama-server` binary next to the app or in the runtime directory.
pub fn find_llama_server() -> Option<PathBuf> {
    let bin = server_binary_name();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join(bin);
            if bundled.is_file() {
                return Some(bundled);
            }
        }
    }
    let managed = get_runtime_dir().join(bin);
    if managed.is_file() {
        return Some(managed);
    }
    None
}

fn pick_ephemeral_port() -> Result<u16, String> {
    let listener =
        TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Failed to bind local port: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed to read local port: {e}"))?
        .port();
    Ok(port)
}

fn extract_zip_runtime(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let file = File::open(archive_path).map_err(|e| format!("Failed to open runtime zip: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("Invalid runtime zip: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Zip entry error: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let Some(name) = Path::new(entry.name())
            .file_name()
            .map(|n| n.to_os_string())
        else {
            continue;
        };
        let name_str = name.to_string_lossy();
        if name_str == "llama-server.exe" || name_str.ends_with(".dll") {
            let out_path = dest_dir.join(&name);
            let mut out = File::create(&out_path)
                .map_err(|e| format!("Failed to extract {name_str}: {e}"))?;
            std::io::copy(&mut entry, &mut out)
                .map_err(|e| format!("Failed writing {name_str}: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn extract_targz_runtime(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    use flate2::read::GzDecoder;
    use std::os::unix::fs::PermissionsExt;
    use tar::Archive;

    let file =
        File::open(archive_path).map_err(|e| format!("Failed to open runtime archive: {e}"))?;
    let dec = GzDecoder::new(file);
    let mut archive = Archive::new(dec);
    for entry_res in archive
        .entries()
        .map_err(|e| format!("Invalid tar archive: {e}"))?
    {
        let mut entry = entry_res.map_err(|e| format!("Tar entry error: {e}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(|e| format!("Tar path error: {e}"))?;
        let Some(name) = path.file_name().map(|n| n.to_os_string()) else {
            continue;
        };
        let name_str = name.to_string_lossy();
        if name_str == "llama-server" || name_str.contains(".so") || name_str.ends_with(".dylib") {
            let out_path = dest_dir.join(&name);
            let mut out = File::create(&out_path)
                .map_err(|e| format!("Failed to extract {name_str}: {e}"))?;
            std::io::copy(&mut entry, &mut out)
                .map_err(|e| format!("Failed writing {name_str}: {e}"))?;
            if name_str == "llama-server" {
                let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(0o755));
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn extract_targz_runtime(_archive_path: &Path, _dest_dir: &Path) -> Result<(), String> {
    Err("tar.gz extraction not used on Windows".to_string())
}

impl LlmRuntimeManager {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(RuntimeState::default()),
            lifecycle_lock: AsyncMutex::new(()),
        }
    }

    /// Return current status of the managed local AI runtime.
    pub fn status(&self) -> LlmRuntimeStatus {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(child) = guard.child.as_mut() {
            if let Ok(Some(_)) = child.try_wait() {
                guard.child = None;
                guard.port = None;
                guard.status = "stopped".to_string();
            }
        }
        let running = guard.child.is_some();
        let ready = running && guard.status == "ready";
        let endpoint = guard.port.map(|p| format!("http://127.0.0.1:{p}"));
        LlmRuntimeStatus {
            running,
            ready,
            endpoint,
            model_id: guard.model_id.clone(),
            status: guard.status.clone(),
            error: guard.error.clone(),
        }
    }

    fn set_status(&self, status: &str, error: Option<String>) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.status = status.to_string();
            guard.error = error;
        }
    }

    /// Stop the managed `llama-server` process if running.
    pub fn stop(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(mut child) = guard.child.take() {
                let _ = child.kill();
                let _ = child.wait();
                info!("Stopped managed llama-server runtime.");
            }
            #[cfg(target_os = "windows")]
            {
                guard._job = None;
            }
            guard.port = None;
            guard.model_id = None;
            guard.status = "stopped".to_string();
            guard.error = None;
        }
    }

    async fn ensure_runtime_binary(&self) -> Result<PathBuf, String> {
        if let Some(existing) = find_llama_server() {
            return Ok(existing);
        }

        self.set_status("downloading_runtime", None);
        let asset = current_platform_asset()?;
        let runtime_dir = get_runtime_dir();
        fs::create_dir_all(&runtime_dir)
            .map_err(|e| format!("Failed to create runtime directory: {e}"))?;

        let archive_ext = if asset.is_zip { "zip" } else { "tar.gz" };
        let archive_path = runtime_dir.join(format!("llama-runtime.{archive_ext}.download"));

        info!(
            "Downloading official llama-server runtime from {}",
            asset.url
        );
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(|e| format!("HTTP client error: {e}"))?;
        let resp = client
            .get(asset.url)
            .send()
            .await
            .map_err(|e| format!("Failed to download AI runtime: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
                "AI runtime download failed (HTTP {})",
                resp.status()
            ));
        }

        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("Failed reading AI runtime download: {e}"))?;

        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let digest = format!("{:x}", hasher.finalize());
        if !digest.eq_ignore_ascii_case(asset.sha256) {
            return Err("AI runtime download failed integrity check.".to_string());
        }

        let mut f = File::create(&archive_path)
            .map_err(|e| format!("Failed to save runtime archive: {e}"))?;
        f.write_all(&bytes)
            .map_err(|e| format!("Failed writing runtime archive: {e}"))?;
        drop(f);

        let arch_clone = archive_path.clone();
        let dir_clone = runtime_dir.clone();
        let is_zip = asset.is_zip;
        tokio::task::spawn_blocking(move || {
            if is_zip {
                extract_zip_runtime(&arch_clone, &dir_clone)
            } else {
                extract_targz_runtime(&arch_clone, &dir_clone)
            }
        })
        .await
        .map_err(|e| format!("Runtime extraction task failed: {e}"))??;

        let _ = fs::remove_file(&archive_path);
        find_llama_server()
            .ok_or_else(|| "llama-server binary missing after extraction.".to_string())
    }

    /// Ensure `llama-server` is running on `127.0.0.1` for the given GGUF model ID.
    pub async fn ensure_started(&self, model_id: &str) -> Result<String, String> {
        let _lifecycle = self.lifecycle_lock.lock().await;

        // Reuse existing healthy process if model matches.
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(child) = guard.child.as_mut() {
                if let Ok(None) = child.try_wait() {
                    if guard.model_id.as_deref() == Some(model_id) && guard.status == "ready" {
                        if let Some(port) = guard.port {
                            return Ok(format!("http://127.0.0.1:{port}"));
                        }
                    }
                }
            }
        }

        self.stop();

        let gguf_path = crate::llm_models::resolve_llm_model_path(model_id)
            .ok_or_else(|| format!("AI model '{model_id}' is not downloaded."))?;

        let server_bin = match self.ensure_runtime_binary().await {
            Ok(p) => p,
            Err(e) => {
                self.set_status("error", Some(e.clone()));
                return Err(e);
            }
        };

        self.set_status("starting", None);
        let port = pick_ephemeral_port()?;

        let mut cmd = Command::new(&server_bin);
        cmd.arg("-m")
            .arg(&gguf_path)
            .args([
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "-c",
                "2048",
                "--no-webui",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let child = cmd.spawn().map_err(|e| {
            let msg = format!("Failed to start local AI runtime: {e}");
            self.set_status("error", Some(msg.clone()));
            msg
        })?;

        #[cfg(target_os = "windows")]
        let job = assign_child_to_kill_job(&child);

        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.child = Some(child);
            #[cfg(target_os = "windows")]
            {
                guard._job = job;
            }
            guard.port = Some(port);
            guard.model_id = Some(model_id.to_string());
        }

        let health_url = format!("http://127.0.0.1:{port}/health");
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(800))
            .build()
            .map_err(|e| format!("HTTP client error: {e}"))?;

        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            {
                let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(child) = guard.child.as_mut() {
                    if let Ok(Some(exit)) = child.try_wait() {
                        let msg = format!("Local AI runtime exited unexpectedly ({exit})");
                        error!("{msg}");
                        guard.child = None;
                        guard.port = None;
                        guard.status = "error".to_string();
                        guard.error = Some(msg.clone());
                        return Err(msg);
                    }
                }
            }

            if let Ok(resp) = client.get(&health_url).send().await {
                if resp.status().is_success() {
                    self.set_status("ready", None);
                    info!(
                        "Managed llama-server ready on 127.0.0.1:{} with model {}",
                        port, model_id
                    );
                    return Ok(format!("http://127.0.0.1:{port}"));
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }

        warn!(
            "Timed out waiting for llama-server /health on port {}",
            port
        );
        self.stop();
        let msg = "Timed out starting local AI runtime.".to_string();
        self.set_status("error", Some(msg.clone()));
        Err(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_platform_asset_defined() {
        let asset = current_platform_asset();
        assert!(asset.is_ok());
        let asset = asset.unwrap();
        assert!(asset
            .url
            .starts_with("https://github.com/ggml-org/llama.cpp/"));
        assert_eq!(asset.sha256.len(), 64);
    }

    #[test]
    fn test_ephemeral_port_binds_localhost() {
        let port = pick_ephemeral_port().expect("port");
        assert!(port > 0);
    }
}
