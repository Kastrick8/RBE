//! **Language Cache (`rbe.sys.les.lc.<lang>`)** planner.
//!
//! Computes deterministic, content-addressed cache layouts for language
//! dependency trees (such as Node.js `package.json` → `node_modules` and
//! Python `site-packages`) so `container` can mount them with near-zero startup
//! overhead via `NODE_PATH` + `NODE_COMPILE_CACHE` (V8 bytecode cache) or
//! `PYTHONPATH` + `PYTHONPYCACHEPREFIX` + warm pooled workers.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::RequestedLanguage;

/// Content-addressed Language Cache (`rbe.sys.les.lc.<lang>`) plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageCachePlan {
    /// Full logical cache ID, e.g. `rbe.sys.les.lc.nodejs`.
    pub cache_id: String,
    /// SHA-256 fingerprint of the dependency manifest (`package.json` / `requirements.txt`).
    pub manifest_sha256: String,
    /// Warm extracted runtime directory mounted into `container` workers.
    pub warm_dir: PathBuf,
    /// Optional compressed archive snapshot path (`*.tar.zst`) for compact cold storage.
    pub compressed_archive: PathBuf,
    /// Environment variables injected into the container worker (`NODE_PATH`, `NODE_COMPILE_CACHE`, `PYTHONPATH`, etc.).
    pub env_bindings: Vec<(String, String)>,
}

impl LanguageCachePlan {
    /// Plans a `rbe.sys.les.lc.nodejs` cache from a `package.json` payload.
    pub fn for_nodejs(
        rbe_cache_root: &Path,
        package_json_bytes: &[u8],
        enable_v8_compile_cache: bool,
    ) -> Self {
        let fingerprint = hex_sha256(package_json_bytes);
        let short_hash = &fingerprint[..16];
        let base = rbe_cache_root
            .join("sys")
            .join("les")
            .join("lc")
            .join(RequestedLanguage::NodeJs.cache_key())
            .join(short_hash);
        let node_modules = base.join("node_modules");
        let v8_cache = base.join("v8-compile-cache");
        let mut env_bindings = vec![("NODE_PATH".to_string(), node_modules.display().to_string())];
        if enable_v8_compile_cache {
            env_bindings.push((
                "NODE_COMPILE_CACHE".to_string(),
                v8_cache.display().to_string(),
            ));
        }

        Self {
            cache_id: "rbe.sys.les.lc.nodejs".to_string(),
            manifest_sha256: fingerprint,
            warm_dir: node_modules,
            compressed_archive: base.join("node_modules.tar.zst"),
            env_bindings,
        }
    }

    /// Plans a `rbe.sys.les.lc.python` (or `pypy` / `cython`) cache from a requirements manifest.
    pub fn for_python(
        rbe_cache_root: &Path,
        language: RequestedLanguage,
        requirements_bytes: &[u8],
    ) -> Self {
        let fingerprint = hex_sha256(requirements_bytes);
        let short_hash = &fingerprint[..16];
        let key = language.cache_key();
        let base = rbe_cache_root
            .join("sys")
            .join("les")
            .join("lc")
            .join(key)
            .join(short_hash);
        let site_packages = base.join("site-packages");
        let pycache = base.join("pycache");

        Self {
            cache_id: format!("rbe.sys.les.lc.{key}"),
            manifest_sha256: fingerprint,
            warm_dir: site_packages.clone(),
            compressed_archive: base.join("site-packages.tar.zst"),
            env_bindings: vec![
                (
                    "PYTHONPATH".to_string(),
                    site_packages.display().to_string(),
                ),
                (
                    "PYTHONPYCACHEPREFIX".to_string(),
                    pycache.display().to_string(),
                ),
            ],
        }
    }
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_nodejs_language_cache_with_v8_compile_cache() {
        let plan = LanguageCachePlan::for_nodejs(
            Path::new("/project/.cache/rbe"),
            br#"{"dependencies":{"zod":"^3.24.0"}}"#,
            true,
        );
        assert_eq!(plan.cache_id, "rbe.sys.les.lc.nodejs");
        assert!(plan
            .warm_dir
            .to_string_lossy()
            .replace('\\', "/")
            .contains("sys/les/lc/nodejs"));
        assert!(plan.env_bindings.iter().any(|(k, _)| k == "NODE_PATH"));
        assert!(plan
            .env_bindings
            .iter()
            .any(|(k, _)| k == "NODE_COMPILE_CACHE"));
    }
}
