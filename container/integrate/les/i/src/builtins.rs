//! Unified `builtins::script` dispatch for BOTH `.module` and `.service` units
//! inside `container`.

use les_core::{HostPlatform, LesCoreError, LesRuntimeKind};
use les_scripter::{ScripterError, ScripterExecutionPlan};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::SourceUnitKind;

/// Target execution engine resolved by `builtins::script`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BuiltinScriptTarget {
    /// Managed language runtime (`rbe.sys.nodejs`, `rbe.sys.bunjs`, `rbe.sys.python`, `rbe.sys.pypy`, `rbe.sys.codon`).
    ManagedRuntime {
        runtime: LesRuntimeKind,
        symbolic_path: String,
        args: Vec<String>,
    },
    /// OS script executed via LES → `S` (Scripter) inside `container` (`.sh`, `.bat`, `.ps1`).
    Scripter(ScripterExecutionPlan),
}

/// Complete container-bound invocation emitted by `builtins::script`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltinScriptCall {
    pub caller: String,
    pub target: BuiltinScriptTarget,
}

/// Resolves a `script.run(...)` call from either a `.module` or `.service` unit.
pub fn resolve_script_builtin(
    caller_kind: SourceUnitKind,
    symbolic_path: &str,
    args: Vec<String>,
    host: HostPlatform,
    timeout_ms: Option<u64>,
) -> Result<BuiltinScriptCall, BuiltinScriptError> {
    let caller = match caller_kind {
        SourceUnitKind::Module => "module",
        SourceUnitKind::Service => "service",
    }
    .to_string();

    let lower = symbolic_path.to_ascii_lowercase();
    if lower.ends_with(".sh")
        || lower.ends_with(".bat")
        || lower.ends_with(".cmd")
        || lower.ends_with(".ps1")
    {
        let plan = ScripterExecutionPlan::build(symbolic_path, host.os, args, timeout_ms)?;
        return Ok(BuiltinScriptCall {
            caller,
            target: BuiltinScriptTarget::Scripter(plan),
        });
    }

    let runtime = LesRuntimeKind::infer_from_extension(symbolic_path)
        .ok_or_else(|| BuiltinScriptError::UnsupportedScript(symbolic_path.to_string()))?;
    if !runtime.supports_platform(host) {
        return Err(LesCoreError::UnsupportedPlatformForRuntime {
            runtime: runtime.key().to_string(),
            host: host.slug(),
        }
        .into());
    }

    Ok(BuiltinScriptCall {
        caller,
        target: BuiltinScriptTarget::ManagedRuntime {
            runtime,
            symbolic_path: symbolic_path.to_string(),
            args,
        },
    })
}

/// Resolves an explicit `script.runPyPy(...)` or `script.runCodon(...)` call.
pub fn resolve_explicit_python_builtin(
    caller_kind: SourceUnitKind,
    runtime: LesRuntimeKind,
    symbolic_path: &str,
    args: Vec<String>,
    host: HostPlatform,
) -> Result<BuiltinScriptCall, BuiltinScriptError> {
    if !matches!(
        runtime,
        LesRuntimeKind::PyPy | LesRuntimeKind::Codon | LesRuntimeKind::Python
    ) {
        return Err(BuiltinScriptError::UnsupportedScript(
            runtime.key().to_string(),
        ));
    }
    if !runtime.supports_platform(host) {
        return Err(LesCoreError::UnsupportedPlatformForRuntime {
            runtime: runtime.key().to_string(),
            host: host.slug(),
        }
        .into());
    }
    let caller = match caller_kind {
        SourceUnitKind::Module => "module",
        SourceUnitKind::Service => "service",
    }
    .to_string();

    Ok(BuiltinScriptCall {
        caller,
        target: BuiltinScriptTarget::ManagedRuntime {
            runtime,
            symbolic_path: symbolic_path.to_string(),
            args,
        },
    })
}

#[derive(Debug, Error)]
pub enum BuiltinScriptError {
    #[error("unsupported script path or runtime {0:?}")]
    UnsupportedScript(String),
    #[error(transparent)]
    Core(#[from] LesCoreError),
    #[error(transparent)]
    Scripter(#[from] ScripterError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use les_core::{HostArch, HostOs};

    #[test]
    fn dispatches_module_and_service_scripts_to_runtime_or_scripter() {
        let linux = HostPlatform::new(HostOs::Linux, HostArch::X86_64);
        let js = resolve_script_builtin(
            SourceUnitKind::Module,
            "$$/jobs/worker.js",
            vec![],
            linux,
            None,
        )
        .unwrap();
        assert_eq!(js.caller, "module");
        assert!(matches!(
            js.target,
            BuiltinScriptTarget::ManagedRuntime {
                runtime: LesRuntimeKind::NodeJs,
                ..
            }
        ));

        let sh = resolve_script_builtin(
            SourceUnitKind::Service,
            "$$/ops/rotate.sh",
            vec![],
            linux,
            None,
        )
        .unwrap();
        assert_eq!(sh.caller, "service");
        assert!(matches!(sh.target, BuiltinScriptTarget::Scripter(_)));
    }
}
