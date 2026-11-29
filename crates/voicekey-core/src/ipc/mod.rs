//! Cross-platform Unix Domain Socket and Windows Named Pipe IPC for instant hotkey triggers.

#[cfg(unix)]
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
#[cfg(any(unix, windows))]
use std::time::Duration;

use crate::error::CoreError;
use serde::{Deserialize, Serialize};

#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};

const MAX_IPC_LINE_BYTES: u64 = 64 * 1024;

/// Available IPC commands for controlling VoiceKey dictation.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IpcCommand {
    Toggle,
    Start,
    Stop,
    Cancel,
    Status,
}

/// Server response to an IPC command.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IpcResponse {
    Ok,
    State(String),
    Error(String),
}

/// Resolve the default IPC socket/endpoint path.
pub fn get_socket_path() -> PathBuf {
    if let Some(sock) = std::env::var_os("VOICEKEY_SOCK") {
        return PathBuf::from(sock);
    }

    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(runtime_dir).join("voicekey.sock");
    }

    if let Some(state_dir) = dirs::state_dir() {
        return state_dir.join("voicekey").join("daemon.sock");
    }

    #[cfg(unix)]
    {
        let uid = unsafe {
            extern "C" {
                fn getuid() -> u32;
            }
            getuid()
        };
        PathBuf::from(format!("/tmp/voicekey-{uid}/daemon.sock"))
    }

    #[cfg(not(unix))]
    std::env::temp_dir().join("voicekey").join("daemon.sock")
}

#[cfg(windows)]
fn windows_pipe_name(socket_path: &Path) -> String {
    let raw = socket_path.to_string_lossy();
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in raw.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!(r"\\.\pipe\voicekey-{hash:016x}")
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Send an IPC command to a specific socket path (or pipe identifier on Windows).
pub fn send_ipc_command_to<P: AsRef<Path>>(
    socket_path: P,
    cmd: IpcCommand,
) -> Result<IpcResponse, CoreError> {
    let socket_path = socket_path.as_ref();

    #[cfg(unix)]
    {
        if !socket_path.exists() {
            return Err(CoreError::Ipc(format!(
                "VoiceKey IPC socket does not exist at {}. Is the daemon running?",
                socket_path.display()
            )));
        }

        let mut stream = UnixStream::connect(socket_path)
            .map_err(|e| CoreError::Ipc(format!("Failed to connect to IPC socket: {e}")))?;
        let timeout = Duration::from_secs(2);
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));

        let req_json = serde_json::to_string(&cmd)
            .map_err(|e| CoreError::Ipc(format!("Serialization error: {e}")))?;
        writeln!(stream, "{req_json}")
            .map_err(|e| CoreError::Ipc(format!("Failed to write to IPC socket: {e}")))?;

        let mut reader = BufReader::new(stream.take(MAX_IPC_LINE_BYTES));
        let mut resp_str = String::new();
        reader
            .read_line(&mut resp_str)
            .map_err(|e| CoreError::Ipc(format!("Failed to read from IPC socket: {e}")))?;

        let resp: IpcResponse = serde_json::from_str(resp_str.trim())
            .map_err(|e| CoreError::Ipc(format!("Invalid response from IPC socket: {e}")))?;

        Ok(resp)
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
        use windows_sys::Win32::System::Pipes::WaitNamedPipeW;

        let pipe_name = windows_pipe_name(socket_path);
        let wide_name = to_wide_null(&pipe_name);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);

        let mut file = loop {
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&pipe_name)
            {
                Ok(file) => break file,
                Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                    if remaining.is_zero() {
                        return Err(CoreError::Ipc(format!(
                            "VoiceKey IPC named pipe {} timed out waiting for an available instance.",
                            pipe_name
                        )));
                    }
                    let wait_ms = remaining.as_millis().clamp(1, 2000) as u32;
                    let wait_ok = unsafe { WaitNamedPipeW(wide_name.as_ptr(), wait_ms) };
                    if wait_ok == 0 {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                Err(err) => {
                    return Err(CoreError::Ipc(format!(
                        "VoiceKey IPC named pipe {} is unavailable. Is the daemon running? ({err})",
                        pipe_name
                    )));
                }
            }
        };

        let req_json = serde_json::to_string(&cmd)
            .map_err(|e| CoreError::Ipc(format!("Serialization error: {e}")))?;
        writeln!(file, "{req_json}")
            .map_err(|e| CoreError::Ipc(format!("Failed to write to IPC pipe: {e}")))?;
        let _ = file.flush();

        let mut reader = BufReader::new(file.take(MAX_IPC_LINE_BYTES));
        let mut resp_str = String::new();
        reader
            .read_line(&mut resp_str)
            .map_err(|e| CoreError::Ipc(format!("Failed to read from IPC pipe: {e}")))?;

        let resp: IpcResponse = serde_json::from_str(resp_str.trim())
            .map_err(|e| CoreError::Ipc(format!("Invalid response from IPC pipe: {e}")))?;

        Ok(resp)
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (socket_path, cmd);
        Err(CoreError::Ipc(
            "IPC is not supported on this platform".into(),
        ))
    }
}

/// Send an IPC command to a running VoiceKey daemon or desktop application on default path.
pub fn send_ipc_command(cmd: IpcCommand) -> Result<IpcResponse, CoreError> {
    send_ipc_command_to(get_socket_path(), cmd)
}

#[cfg(unix)]
fn is_shared_runtime_parent(parent: &Path) -> bool {
    if parent == std::env::temp_dir()
        || parent == Path::new("/tmp")
        || parent == Path::new("/var/tmp")
    {
        return true;
    }
    if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR") {
        if Path::new(&xdg) == parent {
            return true;
        }
    }
    false
}

/// An active local IPC server receiving commands and dispatching actions.
pub struct IpcServer {
    socket_path: PathBuf,
    is_running: Arc<AtomicBool>,
}

impl IpcServer {
    /// Bind and start an IPC server on a custom socket path.
    pub fn bind_at<P, F>(socket_path: P, handler: F) -> Result<Self, CoreError>
    where
        P: AsRef<Path>,
        F: Fn(IpcCommand) -> IpcResponse + Send + Sync + 'static,
    {
        let socket_path = socket_path.as_ref().to_path_buf();
        let is_running = Arc::new(AtomicBool::new(true));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            if let Some(parent) = socket_path.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                    // Never chmod shared directories like /tmp or $XDG_RUNTIME_DIR.
                    if !is_shared_runtime_parent(parent) {
                        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
                    }
                }
            }
            if fs::symlink_metadata(&socket_path).is_ok() {
                let _ = fs::remove_file(&socket_path);
            }

            let listener = UnixListener::bind(&socket_path)
                .map_err(|e| CoreError::Ipc(format!("Failed to bind IPC socket: {e}")))?;

            // Restrict socket file permissions strictly to current user.
            let _ = fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600));

            let is_running_clone = Arc::clone(&is_running);
            let handler = Arc::new(handler);

            thread::spawn(move || {
                for stream in listener.incoming() {
                    if !is_running_clone.load(Ordering::Relaxed) {
                        break;
                    }

                    if let Ok(mut stream) = stream {
                        let timeout = Duration::from_secs(2);
                        let _ = stream.set_read_timeout(Some(timeout));
                        let _ = stream.set_write_timeout(Some(timeout));

                        let mut reader = BufReader::new((&stream).take(MAX_IPC_LINE_BYTES));
                        let mut line = String::new();
                        if reader.read_line(&mut line).is_ok() && !line.trim().is_empty() {
                            let resp = match serde_json::from_str::<IpcCommand>(line.trim()) {
                                Ok(cmd) => handler(cmd),
                                Err(e) => IpcResponse::Error(format!("Malformed command: {e}")),
                            };
                            if let Ok(resp_json) = serde_json::to_string(&resp) {
                                let _ = writeln!(stream, "{resp_json}");
                                let _ = stream.flush();
                            }
                        }
                    }
                }
            });
        }

        #[cfg(windows)]
        {
            use std::os::windows::io::FromRawHandle;
            use windows_sys::Win32::Foundation::{
                CloseHandle, GetLastError, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
            };
            use windows_sys::Win32::Storage::FileSystem::{FlushFileBuffers, PIPE_ACCESS_DUPLEX};
            use windows_sys::Win32::System::Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
                PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
            };

            struct RawPipeHandle(HANDLE);
            unsafe impl Send for RawPipeHandle {}
            impl RawPipeHandle {
                fn into_raw(self) -> HANDLE {
                    self.0
                }
            }

            let pipe_name = windows_pipe_name(&socket_path);
            let wide_name = to_wide_null(&pipe_name);

            let first_handle = unsafe {
                CreateNamedPipeW(
                    wide_name.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    65536,
                    65536,
                    0,
                    std::ptr::null(),
                )
            };
            if first_handle == INVALID_HANDLE_VALUE {
                return Err(CoreError::Ipc(format!(
                    "Failed to create Windows named pipe {}",
                    pipe_name
                )));
            }

            let is_running_clone = Arc::clone(&is_running);
            let handler = Arc::new(handler);
            let pipe_handle = RawPipeHandle(first_handle);

            thread::spawn(move || {
                let handle = pipe_handle.into_raw();

                loop {
                    if !is_running_clone.load(Ordering::Relaxed) {
                        break;
                    }

                    let connected = unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) };
                    let ok = connected != 0 || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
                    if !is_running_clone.load(Ordering::Relaxed) {
                        if ok {
                            unsafe {
                                DisconnectNamedPipe(handle);
                            }
                        }
                        break;
                    }
                    if !ok {
                        unsafe {
                            DisconnectNamedPipe(handle);
                        }
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    }

                    {
                        // Borrow handle via ManuallyDrop so CloseHandle is deferred until server shutdown.
                        let pipe_file = std::mem::ManuallyDrop::new(unsafe {
                            std::fs::File::from_raw_handle(handle as _)
                        });
                        let mut reader = BufReader::new((&*pipe_file).take(MAX_IPC_LINE_BYTES));
                        let mut line = String::new();
                        if reader.read_line(&mut line).is_ok() && !line.trim().is_empty() {
                            let resp = match serde_json::from_str::<IpcCommand>(line.trim()) {
                                Ok(cmd) => handler(cmd),
                                Err(e) => IpcResponse::Error(format!("Malformed command: {e}")),
                            };
                            if let Ok(resp_json) = serde_json::to_string(&resp) {
                                let _ = writeln!(&*pipe_file, "{resp_json}");
                                let _ = (&*pipe_file).flush();
                            }
                        }
                    }

                    unsafe {
                        FlushFileBuffers(handle);
                        DisconnectNamedPipe(handle);
                    }
                }

                unsafe {
                    CloseHandle(handle);
                }
            });
        }

        #[cfg(not(any(unix, windows)))]
        let _ = handler;

        Ok(Self {
            socket_path,
            is_running,
        })
    }

    /// Bind and start an IPC server on the default socket path.
    pub fn start<F>(handler: F) -> Result<Self, CoreError>
    where
        F: Fn(IpcCommand) -> IpcResponse + Send + Sync + 'static,
    {
        Self::bind_at(get_socket_path(), handler)
    }

    /// Path of the active socket on disk.
    pub fn socket_path(&self) -> &PathBuf {
        &self.socket_path
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.is_running.store(false, Ordering::Relaxed);
        #[cfg(unix)]
        {
            let _ = UnixStream::connect(&self.socket_path);
            let _ = fs::remove_file(&self.socket_path);
        }
        #[cfg(windows)]
        {
            let pipe_name = windows_pipe_name(&self.socket_path);
            let _ = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(pipe_name);
        }
    }
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;

    #[test]
    fn test_ipc_roundtrip() {
        let test_sock =
            std::env::temp_dir().join(format!("voicekey_ipc_test_{}.sock", std::process::id()));
        let server = IpcServer::bind_at(&test_sock, |cmd| match cmd {
            IpcCommand::Toggle => IpcResponse::Ok,
            IpcCommand::Status => IpcResponse::State("idle".into()),
            _ => IpcResponse::Ok,
        })
        .unwrap();

        let resp = send_ipc_command_to(&test_sock, IpcCommand::Toggle).unwrap();
        assert_eq!(resp, IpcResponse::Ok);

        let resp_status = send_ipc_command_to(&test_sock, IpcCommand::Status).unwrap();
        assert_eq!(resp_status, IpcResponse::State("idle".into()));

        drop(server);
    }
}
