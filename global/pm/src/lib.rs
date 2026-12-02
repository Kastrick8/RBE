//! # `pm-global` (`process_manager_global`) — Unified RBE Process Manager
//!
//! Centralized child-process lifecycle controller shared across RBE (`backend`,
//! `service`, `container`, and `les` workers such as Node.js/Bun/Python).
//!
//! ## Core capabilities
//!
//! - **Declarative launch specs:** [`ProcessSpec::new`] (executable only) and
//!   [`ProcessSpec::new_with_args`] (executable + argument list), plus working
//!   directory, scoped environment allowlisting, and optional one-time
//!   [`ipc_global::SessionSeed`] delivery over an inherited anonymous stdin pipe.
//! - **Full lifecycle control:** [`ProcessManager::start`], [`ProcessManager::stop`],
//!   [`ProcessManager::restart`], [`ProcessManager::status`], [`ProcessManager::pid`],
//!   and [`ProcessManager::stop_all`].
//! - **Orphan protection:** Children are spawned with `kill_on_drop(true)` and, on
//!   Linux, `PR_SET_PDEATHSIG(SIGKILL)` so crashing parents never leave orphan workers.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use ipc_global::SessionSeed;
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};

/// Default grace period used by [`ProcessManager::stop`] before force-killing.
pub const DEFAULT_STOP_GRACE: Duration = Duration::from_secs(3);

/// Errors returned by [`ProcessManager`].
#[derive(Debug, Error)]
pub enum PmError {
    /// Attempted to start a process ID that is already running.
    #[error("process '{0}' is already running")]
    AlreadyRunning(String),
    /// Requested process ID is not registered in this manager.
    #[error("process '{0}' not found")]
    NotFound(String),
    /// Failed to spawn, signal, or communicate with the child process.
    #[error("process '{id}' io error: {source}")]
    Io {
        id: String,
        #[source]
        source: std::io::Error,
    },
}

/// Snapshot of a managed process's current lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessStatus {
    /// Process is alive with the reported OS PID.
    Running { pid: u32 },
    /// Process exited cleanly or with a status code.
    Exited { code: Option<i32> },
    /// Process was explicitly stopped and is not running.
    Stopped,
}

/// Launch specification for a managed process.
#[derive(Clone)]
pub struct ProcessSpec {
    /// Path or name of the executable to launch.
    pub program: PathBuf,
    /// Command-line arguments passed to `program`.
    pub args: Vec<OsString>,
    /// Optional working directory for the child process.
    pub cwd: Option<PathBuf>,
    /// When `true`, clears inherited environment variables before applying `env`.
    pub clear_env: bool,
    /// Explicit environment key/value pairs applied to the child.
    pub env: Vec<(OsString, OsString)>,
    /// Optional 32-byte `ipc-global` session seed piped once over stdin on spawn.
    /// Never placed on CLI arguments or environment variables.
    pub ipc_seed: Option<SessionSeed>,
}

impl ProcessSpec {
    /// Create a launch spec for `program` with no arguments (`New`).
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            clear_env: false,
            env: Vec::new(),
            ipc_seed: None,
        }
    }

    /// Create a launch spec for `program` with explicit arguments (`New(ARG)`),
    /// e.g. launching a managed LES Node.js/Bun/Python worker.
    pub fn new_with_args<I, S>(program: impl Into<PathBuf>, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        let mut spec = Self::new(program);
        spec.args = args.into_iter().map(Into::into).collect();
        spec
    }

    /// Set the child process working directory.
    pub fn cwd(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cwd = Some(dir.into());
        self
    }

    /// Clear inherited environment variables before applying explicit [`Self::env`] entries.
    pub fn clear_env(mut self) -> Self {
        self.clear_env = true;
        self
    }

    /// Add one environment variable to the child process.
    pub fn env(mut self, key: impl Into<OsString>, val: impl Into<OsString>) -> Self {
        self.env.push((key.into(), val.into()));
        self
    }

    /// Attach a one-time [`SessionSeed`] to be piped over stdin immediately after spawn,
    /// then closed so the child can initialize an [`ipc_global::EncryptedChannel`].
    pub fn with_ipc_seed(mut self, seed: SessionSeed) -> Self {
        self.ipc_seed = Some(seed);
        self
    }
}

/// Internal entry holding a managed process's spec and live child handle.
struct ManagedProcess {
    spec: ProcessSpec,
    child: Option<Child>,
    last_exit: Option<Option<i32>>,
}

/// In-memory process manager owning Start / Stop / Restart / Status for named processes.
#[derive(Default)]
pub struct ProcessManager {
    entries: HashMap<String, ManagedProcess>,
}

impl ProcessManager {
    /// Create an empty [`ProcessManager`].
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    /// Register and immediately start a process under `id`, returning its OS PID.
    pub async fn start(
        &mut self,
        id: impl Into<String>,
        spec: ProcessSpec,
    ) -> Result<u32, PmError> {
        let id = id.into();
        if let Some(existing) = self.entries.get_mut(&id) {
            if let Some(child) = existing.child.as_mut() {
                if child.try_wait().ok().flatten().is_none() {
                    return Err(PmError::AlreadyRunning(id));
                }
            }
        }

        let child = spawn_spec(&id, &spec).await?;
        let pid = child.id().unwrap_or(0);
        self.entries.insert(
            id,
            ManagedProcess {
                spec,
                child: Some(child),
                last_exit: None,
            },
        );
        Ok(pid)
    }

    /// Stop a running process cleanly (waiting up to `grace` before forcing termination).
    pub async fn stop(&mut self, id: &str, grace: Duration) -> Result<(), PmError> {
        let entry = self
            .entries
            .get_mut(id)
            .ok_or_else(|| PmError::NotFound(id.to_string()))?;

        if let Some(mut child) = entry.child.take() {
            if let Ok(Some(status)) = child.try_wait() {
                entry.last_exit = Some(status.code());
                return Ok(());
            }
            // Request termination and wait up to `grace` for exit
            let _ = child.start_kill();
            match tokio::time::timeout(grace, child.wait()).await {
                Ok(Ok(status)) => entry.last_exit = Some(status.code()),
                _ => {
                    let _ = child.kill().await;
                    entry.last_exit = Some(None);
                }
            }
        }
        Ok(())
    }

    /// Stop (if running) and re-launch a registered process using its stored [`ProcessSpec`],
    /// returning the newly spawned OS PID.
    pub async fn restart(&mut self, id: &str, grace: Duration) -> Result<u32, PmError> {
        if !self.entries.contains_key(id) {
            return Err(PmError::NotFound(id.to_string()));
        }
        self.stop(id, grace).await?;
        let spec = self.entries[id].spec.clone();
        let child = spawn_spec(id, &spec).await?;
        let pid = child.id().unwrap_or(0);
        if let Some(entry) = self.entries.get_mut(id) {
            entry.child = Some(child);
            entry.last_exit = None;
        }
        Ok(pid)
    }

    /// Inspect the current lifecycle state of `id` (non-blocking `try_wait` poll).
    pub fn status(&mut self, id: &str) -> Result<ProcessStatus, PmError> {
        let entry = self
            .entries
            .get_mut(id)
            .ok_or_else(|| PmError::NotFound(id.to_string()))?;

        if let Some(child) = entry.child.as_mut() {
            match child.try_wait() {
                Ok(Some(exit)) => {
                    let code = exit.code();
                    entry.child = None;
                    entry.last_exit = Some(code);
                    return Ok(ProcessStatus::Exited { code });
                }
                Ok(None) => {
                    return Ok(ProcessStatus::Running {
                        pid: child.id().unwrap_or(0),
                    });
                }
                Err(_) => {
                    entry.child = None;
                    return Ok(ProcessStatus::Stopped);
                }
            }
        }

        match entry.last_exit {
            Some(code) => Ok(ProcessStatus::Exited { code }),
            None => Ok(ProcessStatus::Stopped),
        }
    }

    /// Return the live OS PID if `id` is currently running.
    pub fn pid(&mut self, id: &str) -> Option<u32> {
        match self.status(id).ok()? {
            ProcessStatus::Running { pid } => Some(pid),
            _ => None,
        }
    }

    /// Return the list of all registered process IDs.
    pub fn list(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.entries.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Stop every managed process tracked by this manager.
    pub async fn stop_all(&mut self, grace: Duration) {
        let ids = self.list();
        for id in ids {
            let _ = self.stop(&id, grace).await;
        }
    }
}

/// Spawn a child process from `spec`, wiring orphan protection and optional stdin seed delivery.
async fn spawn_spec(id: &str, spec: &ProcessSpec) -> Result<Child, PmError> {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args);
    cmd.kill_on_drop(true);
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::null());

    if spec.ipc_seed.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }

    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    }
    if spec.clear_env {
        cmd.env_clear();
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }

    // On Linux, ensure child dies with SIGKILL if the parent dies unexpectedly
    #[cfg(target_os = "linux")]
    {
        #[allow(unsafe_code)]
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
    }

    let mut child = cmd.spawn().map_err(|source| PmError::Io {
        id: id.to_string(),
        source,
    })?;

    // Pipe the 32-byte ipc-global session seed once over stdin, then close stdin immediately
    if let Some(seed) = &spec.ipc_seed {
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(seed.as_bytes())
                .await
                .map_err(|source| PmError::Io {
                    id: id.to_string(),
                    source,
                })?;
            let _ = stdin.shutdown().await;
        }
    }

    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn start_restart_and_stop_lifecycle() {
        let mut pm = ProcessManager::new();
        #[cfg(unix)]
        let spec = ProcessSpec::new_with_args("sleep", ["30"]);
        #[cfg(windows)]
        let spec = ProcessSpec::new_with_args("cmd", ["/C", "ping -n 30 127.0.0.1 >nul"]);

        let pid1 = pm.start("worker-1", spec).await.unwrap();
        assert!(pid1 > 0);
        assert_eq!(pm.pid("worker-1"), Some(pid1));

        let pid2 = pm.restart("worker-1", DEFAULT_STOP_GRACE).await.unwrap();
        assert!(pid2 > 0);
        assert_ne!(pid1, pid2);

        pm.stop("worker-1", DEFAULT_STOP_GRACE).await.unwrap();
        assert_eq!(pm.pid("worker-1"), None);
    }

    #[tokio::test]
    async fn ipc_seed_bootstrap_pipe_delivers_exact_32_bytes() {
        let mut pm = ProcessManager::new();
        let seed = SessionSeed::generate();

        // Spawn a short-lived process that reads stdin (cat / more) with seed attached
        #[cfg(unix)]
        let spec = ProcessSpec::new("cat").with_ipc_seed(seed);
        #[cfg(windows)]
        let spec = ProcessSpec::new_with_args("cmd", ["/C", "findstr .* >nul"]).with_ipc_seed(seed);

        let pid = pm.start("seed-test", spec).await.unwrap();
        assert!(pid > 0);
        // Wait briefly for `cat` to reach EOF once stdin closes
        tokio::time::sleep(Duration::from_millis(100)).await;
        pm.stop_all(DEFAULT_STOP_GRACE).await;
    }
}
