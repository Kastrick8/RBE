//! Container ↔ Service integration (`container/integrate/service/i`).
//!
//! Bridges RBE `*.service` units (and shared `*.module` parity) into the standalone
//! `container` runtime. Services execute their actual script/runtime logic inside
//! `container` workers while `backend` stays the Controller that wires them up.
//!
//! Responsibilities:
//! - Bind a `.service` (or `.module`) unit to its `builtins::script` dispatch target via
//!   `container-les-integration`.
//! - Attach the unit's Language Cache (`rbe.sys.les.lc.<lang>`) plan when a
//!   `package.json` or Python dependency manifest is present.
//! - Track optional `.rbe.docker` isolation intent (implemented in a later phase;
//!   see `todo.md`) so the service boundary stays ready for dedicated containers.

#![forbid(unsafe_code)]

use std::path::Path;

use container_les_integration::{
    resolve_script_builtin, BuiltinScriptCall, BuiltinScriptError, LanguageCachePlan,
    RequestedLanguage, SourceUnitKind,
};
use les_core::HostPlatform;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Metadata describing an RBE `.service` (or `.module`) unit bound to `container`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceContainerBinding {
    /// Logical unit name (e.g. `"auth.service"` or `"pricing.module"`).
    pub service_name: String,
    /// Source unit kind (`Service` or `Module` for shared parity).
    pub unit_kind: SourceUnitKind,
    /// Symbolic path to the script entrypoint invoked via `builtins::script`.
    pub script_entry: String,
    /// CLI arguments forwarded to the script entrypoint.
    pub script_args: Vec<String>,
    /// Optional per-call timeout in milliseconds.
    pub timeout_ms: Option<u64>,
    /// Optional `package.json` bytes used to compute the `rbe.sys.les.lc.nodejs` cache key.
    pub package_json_bytes: Option<Vec<u8>>,
    /// Optional Python dependency manifest bytes (`requirements.txt` / `pyproject.toml`).
    pub python_manifest_bytes: Option<Vec<u8>>,
    /// Optional `.rbe.docker` isolation tag (reserved for future Admin-gated VM/Docker mode).
    pub docker_profile: Option<String>,
}

/// Container-ready execution plan for a single `.service` (or `.module`) script call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceDispatchPlan {
    /// Logical unit name.
    pub service_name: String,
    /// Resolved `builtins::script` call targeting either a managed LES runtime or LES → `S`.
    pub script_call: BuiltinScriptCall,
    /// Optional Language Cache (`rbe.sys.les.lc.<lang>`) plan for warm worker reuse.
    pub language_cache: Option<LanguageCachePlan>,
    /// Environment variables injected into the container worker process.
    pub worker_env: Vec<(String, String)>,
}

/// Errors produced while preparing a `.service` container dispatch plan.
#[derive(Debug, Error)]
pub enum ServiceIntegrationError {
    /// Failed to resolve `builtins::script` for the unit's entrypoint.
    #[error("builtin script resolution failed for '{service}': {source}")]
    ScriptResolution {
        /// Service or module name.
        service: String,
        /// Underlying `container-les-integration` error.
        #[source]
        source: BuiltinScriptError,
    },
}

/// Plans how `container` should execute a `.service` (or `.module`) script via `builtins::script`.
///
/// When `package_json_bytes` or `python_manifest_bytes` are supplied, this also attaches the
/// deterministic `rbe.sys.les.lc.<lang>` cache plan and propagates its environment bindings
/// (`NODE_PATH`, `NODE_COMPILE_CACHE`, `PYTHONPATH`, `PYTHONPYCACHEPREFIX`) to `worker_env`.
pub fn plan_service_dispatch(
    binding: &ServiceContainerBinding,
    rbe_sys_root: &Path,
    host: HostPlatform,
    enable_v8_compile_cache: bool,
) -> Result<ServiceDispatchPlan, ServiceIntegrationError> {
    let script_call = resolve_script_builtin(
        binding.unit_kind,
        &binding.script_entry,
        binding.script_args.clone(),
        host,
        binding.timeout_ms,
    )
    .map_err(|source| ServiceIntegrationError::ScriptResolution {
        service: binding.service_name.clone(),
        source,
    })?;

    let language_cache = if let Some(pkg) = binding.package_json_bytes.as_deref() {
        Some(LanguageCachePlan::for_nodejs(
            rbe_sys_root,
            pkg,
            enable_v8_compile_cache,
        ))
    } else if let Some(py_manifest) = binding.python_manifest_bytes.as_deref() {
        Some(LanguageCachePlan::for_python(
            rbe_sys_root,
            RequestedLanguage::Python,
            py_manifest,
        ))
    } else {
        None
    };

    let mut worker_env = vec![
        ("RBE_UNIT_NAME".to_string(), binding.service_name.clone()),
        (
            "RBE_UNIT_KIND".to_string(),
            match binding.unit_kind {
                SourceUnitKind::Service => "service".to_string(),
                SourceUnitKind::Module => "module".to_string(),
            },
        ),
    ];

    if let Some(ref cache) = language_cache {
        worker_env.extend(cache.env_bindings.clone());
    }

    if let Some(ref profile) = binding.docker_profile {
        worker_env.push(("RBE_DOCKER_PROFILE".to_string(), profile.clone()));
    }

    Ok(ServiceDispatchPlan {
        service_name: binding.service_name.clone(),
        script_call,
        language_cache,
        worker_env,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use container_les_integration::BuiltinScriptTarget;
    use les_core::{HostArch, HostOs};

    #[test]
    fn service_nodejs_dispatch_attaches_language_cache_and_env() {
        let host = HostPlatform {
            os: HostOs::Linux,
            arch: HostArch::X86_64,
        };
        let binding = ServiceContainerBinding {
            service_name: "auth.service".to_string(),
            unit_kind: SourceUnitKind::Service,
            script_entry: "services/auth/index.js".to_string(),
            script_args: vec!["--verify".to_string()],
            timeout_ms: Some(5_000),
            package_json_bytes: Some(
                br#"{"name":"auth","dependencies":{"zod":"3.24.0"}}"#.to_vec(),
            ),
            python_manifest_bytes: None,
            docker_profile: Some("auth.rbe.docker".to_string()),
        };

        let plan =
            plan_service_dispatch(&binding, Path::new("/cache/rbe.sys"), host, true).unwrap();
        assert_eq!(plan.service_name, "auth.service");
        assert!(matches!(
            plan.script_call.target,
            BuiltinScriptTarget::ManagedRuntime { .. }
        ));

        let lc = plan.language_cache.expect("nodejs language cache plan");
        assert!(lc.cache_id.starts_with("rbe.sys.les.lc.nodejs"));
        assert!(plan.worker_env.iter().any(|(k, _)| k == "NODE_PATH"));
        assert!(plan
            .worker_env
            .iter()
            .any(|(k, _)| k == "NODE_COMPILE_CACHE"));
        assert!(plan
            .worker_env
            .iter()
            .any(|(k, v)| k == "RBE_DOCKER_PROFILE" && v == "auth.rbe.docker"));
    }

    #[test]
    fn module_shell_script_dispatch_works_without_package_cache() {
        let host = HostPlatform {
            os: HostOs::Linux,
            arch: HostArch::X86_64,
        };
        let binding = ServiceContainerBinding {
            service_name: "deploy.module".to_string(),
            unit_kind: SourceUnitKind::Module,
            script_entry: "$$/ops/rotate.sh".to_string(),
            script_args: Vec::new(),
            timeout_ms: Some(10_000),
            package_json_bytes: None,
            python_manifest_bytes: None,
            docker_profile: None,
        };

        let plan =
            plan_service_dispatch(&binding, Path::new("/cache/rbe.sys"), host, true).unwrap();
        assert!(matches!(
            plan.script_call.target,
            BuiltinScriptTarget::Scripter(_)
        ));
        assert!(plan.language_cache.is_none());
        assert!(plan
            .worker_env
            .iter()
            .any(|(k, v)| k == "RBE_UNIT_KIND" && v == "module"));
    }
}
