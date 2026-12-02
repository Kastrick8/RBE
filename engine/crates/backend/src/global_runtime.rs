//! Backend integration helpers for `pm-global` (`process_manager_global`) and
//! `ipc-global` (`SessionSeed` bootstrap for managed child processes).

#![allow(dead_code)]

use std::path::PathBuf;
use std::time::Duration;

use ipc_global::SessionSeed;
use process_manager_global::{PmError, ProcessManager, ProcessSpec, DEFAULT_STOP_GRACE};

/// Spawn a managed child process with a fresh 256-bit `ipc-global` [`SessionSeed`]
/// piped once over inherited stdin, returning `(pid, seed)` so `backend` can
/// open an [`ipc_global::EncryptedChannel`] to the child.
pub async fn spawn_managed_with_ipc(
    pm: &mut ProcessManager,
    id: impl Into<String>,
    program: impl Into<PathBuf>,
    args: &[&str],
) -> Result<(u32, SessionSeed), PmError> {
    let seed = SessionSeed::generate();
    let spec =
        ProcessSpec::new_with_args(program, args.iter().copied()).with_ipc_seed(seed.clone());
    let pid = pm.start(id, spec).await?;
    Ok((pid, seed))
}

/// Gracefully stop all managed child processes owned by `pm`.
pub async fn shutdown_managed_processes(pm: &mut ProcessManager, grace: Option<Duration>) {
    pm.stop_all(grace.unwrap_or(DEFAULT_STOP_GRACE)).await;
}
