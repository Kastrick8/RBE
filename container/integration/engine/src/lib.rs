//! Container ↔ Backend Controller integration (`container/integration/engine`).
//!
//! Coordinates the RBE `backend` Controller with `container` and LES:
//! 1. **Auto-detect & clean relaunch**: Scans `.module` and `.service` source texts.
//!    If LES is disabled (`les.enable == false`) and `les.autoDetect == true`, detects
//!    Node.js / Bun / Python / PyPy / Codon usage, updates the `settings.json` `les` group
//!    in memory, and returns [`SettingsSyncOutcome::RelaunchRequired`] so `backend` can
//!    persist `settings.json` and relaunch itself cleanly.
//! 2. **LES startup hydration task**: When `les.enable == true`, builds a deterministic
//!    [`LesStartupTaskPlan`] that downloads/caches every language listed in
//!    `les.scripter.language-to-have` (including generation-rolling specs like
//!    `"nodejs:24.x.x^^"`) under `rbe.sys.les` and prepares `rbe.sys.les.lc.<lang>`
//!    warm caches for all bound services/modules.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use container_les_integration::{
    evaluate_auto_enable, AutoEnableDecision, LanguageCachePlan, LanguageSpec, LesConfigError,
    LesSettings, SourceUnitKind,
};
use container_service_integration::{
    plan_service_dispatch, ServiceContainerBinding, ServiceDispatchPlan, ServiceIntegrationError,
};
use les_core::HostPlatform;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Result of inspecting project `.module` and `.service` sources against `settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SettingsSyncOutcome {
    /// LES is already enabled; proceed directly to the LES startup task.
    AlreadyEnabled,
    /// LES is disabled and either `autoDetect` is off or no script usage was detected.
    RemainsDisabled,
    /// Auto-detection found LES script usage in `.module` or `.service` units.
    /// `settings` has been updated (`enable = true` + detected languages added);
    /// `backend` should write `settings.json` to disk and relaunch cleanly.
    RelaunchRequired {
        /// Detected language keys added to `les.scripter.language-to-have`.
        detected_languages: Vec<String>,
    },
}

/// Complete startup task plan executed by the `backend` Controller before opening traffic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LesStartupTaskPlan {
    /// Root directory for managed LES runtimes (`rbe.sys.les`).
    pub runtime_cache_root: PathBuf,
    /// Root directory for Language Caches (`rbe.sys.les.lc`).
    pub language_cache_root: PathBuf,
    /// Parsed language + version specs (e.g. `nodejs:24.x.x^^`, `python`, `cython`).
    pub languages_to_hydrate: Vec<LanguageSpec>,
    /// Container dispatch plans for each registered `.service` / `.module` binding.
    pub service_plans: Vec<ServiceDispatchPlan>,
    /// Deduplicated `rbe.sys.les.lc.<lang>` cache plans to warm before serving requests.
    pub warm_language_caches: Vec<LanguageCachePlan>,
    /// Whether `container` should keep warm pooled workers alive for `<1ms` dispatch.
    pub warm_workers_enabled: bool,
}

/// Errors returned by the `backend` ↔ `container` LES controller.
#[derive(Debug, Error)]
pub enum BackendIntegrationError {
    /// Invalid language or version entry in `les.scripter.language-to-have`.
    #[error("invalid LES configuration: {0}")]
    Config(#[from] LesConfigError),
    /// Failed to plan a bound `.service` or `.module` script dispatch.
    #[error("service integration error: {0}")]
    Service(#[from] ServiceIntegrationError),
}

/// Inspects `.module` and `.service` source bodies against `settings.json` `les` settings.
///
/// If auto-detection triggers, mutates `settings` in place (`enable = true` and appends any
/// newly detected language keys to `scripter.language_to_have`) and returns
/// [`SettingsSyncOutcome::RelaunchRequired`].
pub fn inspect_and_sync_les_settings(
    settings: &mut LesSettings,
    sources: &[(SourceUnitKind, &str)],
) -> SettingsSyncOutcome {
    match evaluate_auto_enable(settings, sources) {
        AutoEnableDecision::AlreadyEnabled => SettingsSyncOutcome::AlreadyEnabled,
        AutoEnableDecision::NotNeeded => SettingsSyncOutcome::RemainsDisabled,
        AutoEnableDecision::EnableAndRelaunch { detected } => {
            settings.enable = true;
            let mut added = Vec::new();
            for lang in detected {
                let key = lang.cache_key().to_string();
                if !settings
                    .scripter
                    .language_to_have
                    .iter()
                    .any(|existing| existing.starts_with(&key))
                {
                    settings.scripter.language_to_have.push(key.clone());
                }
                added.push(key);
            }
            SettingsSyncOutcome::RelaunchRequired {
                detected_languages: added,
            }
        }
    }
}

/// Builds the `backend` Controller's LES startup task plan when `les.enable == true`.
///
/// Returns `Ok(None)` when `les.enable == false` so `backend` skips LES hydration completely.
pub fn build_les_startup_task(
    settings: &LesSettings,
    rbe_sys_root: &Path,
    host: HostPlatform,
    bindings: &[ServiceContainerBinding],
) -> Result<Option<LesStartupTaskPlan>, BackendIntegrationError> {
    if !settings.enable {
        return Ok(None);
    }

    let languages_to_hydrate = settings
        .scripter
        .language_to_have
        .iter()
        .map(|raw| LanguageSpec::parse(raw))
        .collect::<Result<Vec<_>, _>>()?;
    let runtime_cache_root = rbe_sys_root.join("les");
    let language_cache_root = runtime_cache_root.join("lc");

    let mut service_plans = Vec::with_capacity(bindings.len());
    let mut warm_language_caches = Vec::new();

    for binding in bindings {
        let plan = plan_service_dispatch(
            binding,
            rbe_sys_root,
            host,
            settings.language_cache.v8_compile_cache,
        )?;
        if let Some(ref cache) = plan.language_cache {
            if !warm_language_caches
                .iter()
                .any(|c: &LanguageCachePlan| c.cache_id == cache.cache_id)
            {
                warm_language_caches.push(cache.clone());
            }
        }
        service_plans.push(plan);
    }

    Ok(Some(LesStartupTaskPlan {
        runtime_cache_root,
        language_cache_root,
        languages_to_hydrate,
        service_plans,
        warm_language_caches,
        warm_workers_enabled: settings.language_cache.warm_workers,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use container_les_integration::{RequestedLanguage, VersionSpec};
    use les_core::{HostArch, HostOs};

    #[test]
    fn auto_detect_from_module_flips_settings_and_requests_relaunch() {
        let mut settings = LesSettings::default();
        assert!(!settings.enable);

        let sources = vec![(
            SourceUnitKind::Module,
            r#"builtins::script.run("src/modules/pricing/calc.js")"#,
        )];

        let outcome = inspect_and_sync_les_settings(&mut settings, &sources);
        assert_eq!(
            outcome,
            SettingsSyncOutcome::RelaunchRequired {
                detected_languages: vec!["nodejs".to_string()],
            }
        );
        assert!(settings.enable);
        assert_eq!(settings.scripter.language_to_have, vec!["nodejs"]);
    }

    #[test]
    fn startup_task_parses_generation_specs_and_deduplicates_language_caches() {
        let host = HostPlatform {
            os: HostOs::Linux,
            arch: HostArch::X86_64,
        };
        let mut settings = LesSettings {
            enable: true,
            ..Default::default()
        };
        settings.scripter.language_to_have = vec![
            "nodejs:24.x.x^^".to_string(),
            "python".to_string(),
            "cython".to_string(),
        ];

        let shared_pkg = br#"{"name":"shared","dependencies":{"hono":"4.6.0"}}"#.to_vec();
        let bindings = vec![
            ServiceContainerBinding {
                service_name: "auth.service".to_string(),
                unit_kind: SourceUnitKind::Service,
                script_entry: "services/auth/index.js".to_string(),
                script_args: Vec::new(),
                timeout_ms: None,
                package_json_bytes: Some(shared_pkg.clone()),
                python_manifest_bytes: None,
                docker_profile: None,
            },
            ServiceContainerBinding {
                service_name: "billing.module".to_string(),
                unit_kind: SourceUnitKind::Module,
                script_entry: "modules/billing/index.js".to_string(),
                script_args: Vec::new(),
                timeout_ms: None,
                package_json_bytes: Some(shared_pkg),
                python_manifest_bytes: None,
                docker_profile: None,
            },
        ];

        let plan = build_les_startup_task(&settings, Path::new("/rbe.sys"), host, &bindings)
            .unwrap()
            .expect("startup task plan");

        assert_eq!(plan.languages_to_hydrate.len(), 3);
        assert_eq!(
            plan.languages_to_hydrate[0],
            LanguageSpec {
                language: RequestedLanguage::NodeJs,
                version: VersionSpec::GenerationLatest { major: 24 },
            }
        );
        assert_eq!(plan.service_plans.len(), 2);
        // Identical package.json deduplicates to 1 warm rbe.sys.les.lc.nodejs cache
        assert_eq!(plan.warm_language_caches.len(), 1);
        assert!(plan.warm_workers_enabled);
    }

    #[test]
    fn disabled_les_skips_startup_task() {
        let host = HostPlatform {
            os: HostOs::Linux,
            arch: HostArch::X86_64,
        };
        let settings = LesSettings::default();
        let plan = build_les_startup_task(&settings, Path::new("/rbe.sys"), host, &[]).unwrap();
        assert!(plan.is_none());
    }
}
