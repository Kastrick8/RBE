//! **LES → `S` (Scripter)** — safe OS script planning for RBE's `container-runtime`.
//!
//! Supports `.sh`, `.bat`/`.cmd`, and `.ps1` scripts under strict fail-closed rules:
//! - Rejects path traversal (`..`), null bytes, and raw OS-root paths.
//! - Verifies that the requested script shell is compatible with the target `HostOs`.
//! - Emits a serializable `ScripterExecutionPlan` consumed exclusively by
//!   `container-runtime` (`container-bin` + `sandbox-primitives`) — this crate
//!   never spawns `std::process::Command` directly.

#![forbid(unsafe_code)]

use les_core::HostOs;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Default bounded script execution timeout in milliseconds (30 seconds).
pub const DEFAULT_SCRIPTER_TIMEOUT_MS: u64 = 30_000;
/// Maximum allowed bounded script timeout in milliseconds (10 minutes).
pub const MAX_SCRIPTER_TIMEOUT_MS: u64 = 600_000;

/// Supported OS script shells under LES → `S` (Scripter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScriptShellKind {
    /// POSIX shell scripts (`.sh`) — Linux and macOS.
    Sh,
    /// Windows batch scripts (`.bat`, `.cmd`) — Windows only.
    Bat,
    /// PowerShell scripts (`.ps1`) — Windows, Linux, and macOS.
    Ps1,
}

impl ScriptShellKind {
    /// Infers the shell kind from a symbolic workspace script path.
    pub fn infer(path: &str) -> Result<Self, ScripterError> {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".sh") {
            Ok(Self::Sh)
        } else if lower.ends_with(".bat") || lower.ends_with(".cmd") {
            Ok(Self::Bat)
        } else if lower.ends_with(".ps1") {
            Ok(Self::Ps1)
        } else {
            Err(ScripterError::UnsupportedExtension(path.to_string()))
        }
    }

    /// Returns whether this script shell is supported on the given host OS.
    pub const fn supports_os(self, os: HostOs) -> bool {
        match self {
            Self::Sh => matches!(os, HostOs::Linux | HostOs::MacOs),
            Self::Bat => matches!(os, HostOs::Windows),
            Self::Ps1 => true,
        }
    }
}

/// Validated, container-bound execution plan emitted by LES → `S` (Scripter).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScripterExecutionPlan {
    /// Symbolic RBE path (`$$/...` or `??/...`), never an arbitrary host path.
    pub symbolic_path: String,
    /// Resolved shell interpreter kind.
    pub shell: ScriptShellKind,
    /// Target operating system verified at planning time.
    pub target_os: HostOs,
    /// Explicit positional arguments forwarded to the script inside `container-runtime`.
    pub args: Vec<String>,
    /// Hard execution timeout enforced by `container-runtime`.
    pub timeout_ms: u64,
    /// Always true: Scripter plans must execute inside `container-runtime` isolation.
    pub require_container_sandbox: bool,
}

impl ScripterExecutionPlan {
    /// Validates a symbolic script path and target OS, producing a container-ready plan.
    pub fn build(
        symbolic_path: impl Into<String>,
        target_os: HostOs,
        args: Vec<String>,
        timeout_ms: Option<u64>,
    ) -> Result<Self, ScripterError> {
        let symbolic_path = symbolic_path.into().trim().to_string();
        validate_symbolic_script_path(&symbolic_path)?;
        let shell = ScriptShellKind::infer(&symbolic_path)?;
        if !shell.supports_os(target_os) {
            return Err(ScripterError::IncompatibleOs {
                shell,
                os: target_os.as_str(),
            });
        }

        let timeout_ms = timeout_ms.unwrap_or(DEFAULT_SCRIPTER_TIMEOUT_MS);
        if timeout_ms == 0 || timeout_ms > MAX_SCRIPTER_TIMEOUT_MS {
            return Err(ScripterError::InvalidTimeout(timeout_ms));
        }

        Ok(Self {
            symbolic_path,
            shell,
            target_os,
            args,
            timeout_ms,
            require_container_sandbox: true,
        })
    }
}

/// Ensures script paths stay within RBE's symbolic `$$/` or `??/` namespaces with no traversal.
fn validate_symbolic_script_path(path: &str) -> Result<(), ScripterError> {
    let relative = path
        .strip_prefix("$$/")
        .or_else(|| path.strip_prefix("??/"))
        .ok_or_else(|| ScripterError::InvalidSymbolicRoot(path.to_string()))?;

    if relative.is_empty() || relative.contains(['\0', '\\']) {
        return Err(ScripterError::UnsafePath(path.to_string()));
    }
    if relative
        .split('/')
        .any(|part| part.is_empty() || matches!(part, "." | ".."))
    {
        return Err(ScripterError::UnsafePath(path.to_string()));
    }
    Ok(())
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ScripterError {
    #[error("script path {0:?} must begin with symbolic root `$$/` or `??/`")]
    InvalidSymbolicRoot(String),
    #[error("script path {0:?} contains unsafe or traversal segments")]
    UnsafePath(String),
    #[error("unsupported Scripter extension in {0:?}; expected .sh, .bat, .cmd, or .ps1")]
    UnsupportedExtension(String),
    #[error("script shell {shell:?} is not supported on host OS {os:?}")]
    IncompatibleOs {
        shell: ScriptShellKind,
        os: &'static str,
    },
    #[error("invalid Scripter timeout {0} ms (must be 1..={MAX_SCRIPTER_TIMEOUT_MS})")]
    InvalidTimeout(u64),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_sh_bat_and_ps1_with_os_guards() {
        let sh = ScripterExecutionPlan::build("$$/scripts/deploy.sh", HostOs::Linux, vec![], None);
        assert!(sh.is_ok());

        let bat_on_linux =
            ScripterExecutionPlan::build("$$/scripts/build.bat", HostOs::Linux, vec![], None);
        assert!(matches!(
            bat_on_linux,
            Err(ScripterError::IncompatibleOs { .. })
        ));

        let bat_on_win =
            ScripterExecutionPlan::build("$$/scripts/build.bat", HostOs::Windows, vec![], None);
        assert!(bat_on_win.is_ok());

        let ps1_on_linux = ScripterExecutionPlan::build(
            "??/tmp/check.ps1",
            HostOs::Linux,
            vec!["--fast".into()],
            Some(5_000),
        );
        assert!(ps1_on_linux.is_ok());
    }

    #[test]
    fn rejects_path_traversal_and_raw_os_paths() {
        assert!(
            ScripterExecutionPlan::build("/etc/passwd.sh", HostOs::Linux, vec![], None).is_err()
        );
        assert!(
            ScripterExecutionPlan::build("$$/../escape.sh", HostOs::Linux, vec![], None).is_err()
        );
    }
}
