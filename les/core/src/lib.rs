//! Core runtime registry and host-compatibility rules for RBE's **Language Executor System (LES)**.
//!
//! `les-core` is intentionally pure and side-effect free: it performs no network I/O,
//! no filesystem mutation, and no `PATH` probing. It defines:
//! - Managed LES runtime identities (`rbe.sys.nodejs`, `rbe.sys.bunjs`, `rbe.sys.python`,
//!   `rbe.sys.pypy`, `rbe.sys.codon`, `rbe.sys.git`) — `rbe.sys.rust` is intentionally removed.
//! - Host `(os, arch)` capability checks so Node.js and Bun.js can run any version
//!   explicitly supported on the active OS and CPU architecture.
//! - Deterministic cache path planning under `.cache/rbe/sys/<runtime>/<version>/<host>/`.

#![forbid(unsafe_code)]

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Canonical LES runtime identity constants.
pub const LES_NODEJS: &str = "rbe.sys.nodejs";
pub const LES_BUNJS: &str = "rbe.sys.bunjs";
pub const LES_PYTHON: &str = "rbe.sys.python";
pub const LES_PYPY: &str = "rbe.sys.pypy";
pub const LES_CODON: &str = "rbe.sys.codon";
pub const LES_GIT: &str = "rbe.sys.git";

/// Supported host operating systems for LES runtime admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostOs {
    Linux,
    Windows,
    MacOs,
}

impl HostOs {
    /// Detects the compiled target operating system.
    pub const fn current() -> Option<Self> {
        if cfg!(target_os = "linux") {
            Some(Self::Linux)
        } else if cfg!(target_os = "windows") {
            Some(Self::Windows)
        } else if cfg!(target_os = "macos") {
            Some(Self::MacOs)
        } else {
            None
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Windows => "windows",
            Self::MacOs => "macos",
        }
    }
}

/// Supported CPU architectures for LES runtime admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostArch {
    X86_64,
    Aarch64,
}

impl HostArch {
    /// Detects the compiled target CPU architecture.
    pub const fn current() -> Option<Self> {
        if cfg!(target_arch = "x86_64") {
            Some(Self::X86_64)
        } else if cfg!(target_arch = "aarch64") {
            Some(Self::Aarch64)
        } else {
            None
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }
}

/// Concrete `(os, arch)` pair identifying the running host hardware and OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HostPlatform {
    pub os: HostOs,
    pub arch: HostArch,
}

impl HostPlatform {
    pub const fn new(os: HostOs, arch: HostArch) -> Self {
        Self { os, arch }
    }

    /// Resolves the running binary's `(os, arch)` pair, failing closed on unknown targets.
    pub fn current() -> Result<Self, LesCoreError> {
        let os = HostOs::current().ok_or(LesCoreError::UnsupportedHostPlatform)?;
        let arch = HostArch::current().ok_or(LesCoreError::UnsupportedHostPlatform)?;
        Ok(Self { os, arch })
    }

    /// Canonical host cache slug, e.g. `linux-x86_64` or `windows-x86_64`.
    pub fn slug(self) -> String {
        format!("{}-{}", self.os.as_str(), self.arch.as_str())
    }
}

/// Managed language runtimes owned by LES.
///
/// Note: `rbe.sys.rust` is intentionally absent; RBE itself is compiled Rust and
/// does not treat Rust compilation as a managed script runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LesRuntimeKind {
    NodeJs,
    BunJs,
    Python,
    PyPy,
    Codon,
    Git,
}

/// Version admission policy per LES runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionPolicy {
    /// Any valid version is permitted as long as the verified manifest declares
    /// support for the active `(os, arch)` platform (used for Node.js & Bun.js).
    AnySupportedOnHost,
    /// Must match the pinned version from the project's verified runtime manifest.
    PinnedManifest,
}

impl LesRuntimeKind {
    /// Canonical `rbe.sys.*` identity key.
    pub const fn key(self) -> &'static str {
        match self {
            Self::NodeJs => LES_NODEJS,
            Self::BunJs => LES_BUNJS,
            Self::Python => LES_PYTHON,
            Self::PyPy => LES_PYPY,
            Self::Codon => LES_CODON,
            Self::Git => LES_GIT,
        }
    }

    /// Directory component under `.cache/rbe/sys/<component>/`.
    pub const fn cache_component(self) -> &'static str {
        match self {
            Self::NodeJs => "nodejs",
            Self::BunJs => "bunjs",
            Self::Python => "python",
            Self::PyPy => "pypy",
            Self::Codon => "codon",
            Self::Git => "git",
        }
    }

    /// Version admission policy for this runtime.
    pub const fn version_policy(self) -> VersionPolicy {
        match self {
            Self::NodeJs | Self::BunJs => VersionPolicy::AnySupportedOnHost,
            Self::Python | Self::PyPy | Self::Codon | Self::Git => VersionPolicy::PinnedManifest,
        }
    }

    /// Parses a `rbe.sys.*` identity key, rejecting removed or unknown identities.
    pub fn from_key(key: &str) -> Result<Self, LesCoreError> {
        match key {
            LES_NODEJS => Ok(Self::NodeJs),
            LES_BUNJS => Ok(Self::BunJs),
            LES_PYTHON => Ok(Self::Python),
            LES_PYPY => Ok(Self::PyPy),
            LES_CODON => Ok(Self::Codon),
            LES_GIT => Ok(Self::Git),
            "rbe.sys.rust" => Err(LesCoreError::RemovedRuntime(key.to_string())),
            other => Err(LesCoreError::UnknownRuntime(other.to_string())),
        }
    }

    /// Infers the default LES runtime from a script filename extension.
    pub fn infer_from_extension(path: &str) -> Option<Self> {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs") {
            Some(Self::NodeJs)
        } else if lower.ends_with(".ts") || lower.ends_with(".mts") || lower.ends_with(".cts") {
            Some(Self::BunJs)
        } else if lower.ends_with(".py") {
            Some(Self::Python)
        } else {
            None
        }
    }

    /// Returns whether this runtime is supported on the given `(os, arch)` pair.
    pub const fn supports_platform(self, platform: HostPlatform) -> bool {
        match self {
            // Node.js, Bun, Python, PyPy, and Git support all 3 desktop/server OSes.
            Self::NodeJs | Self::BunJs | Self::Python | Self::PyPy | Self::Git => true,
            // Codon prebuilt toolchains target Linux and macOS (x86_64 / aarch64).
            Self::Codon => matches!(platform.os, HostOs::Linux | HostOs::MacOs),
        }
    }
}

impl fmt::Display for LesRuntimeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

/// Validated LES runtime admission request ready for `install-runtime` / `container-runtime`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LesRuntimeRequest {
    pub runtime: LesRuntimeKind,
    pub version: String,
    pub host: HostPlatform,
}

impl LesRuntimeRequest {
    /// Builds and validates a runtime admission request against OS/hardware rules.
    pub fn new(
        runtime: LesRuntimeKind,
        version: impl Into<String>,
        host: HostPlatform,
    ) -> Result<Self, LesCoreError> {
        let version = version.into().trim().to_string();
        if !is_safe_version_string(&version) {
            return Err(LesCoreError::InvalidVersion(version));
        }
        if !runtime.supports_platform(host) {
            return Err(LesCoreError::UnsupportedPlatformForRuntime {
                runtime: runtime.key().to_string(),
                host: host.slug(),
            });
        }
        Ok(Self {
            runtime,
            version,
            host,
        })
    }

    /// Resolves the deterministic cache directory under `<cache_root>/sys/<runtime>/<version>/<host>`.
    pub fn cache_dir(&self, rbe_cache_root: &Path) -> PathBuf {
        rbe_cache_root
            .join("sys")
            .join(self.runtime.cache_component())
            .join(&self.version)
            .join(self.host.slug())
    }
}

/// Ensures a requested runtime version contains only safe semver characters (no path traversal).
fn is_safe_version_string(version: &str) -> bool {
    if version.is_empty() || version.len() > 64 {
        return false;
    }
    if version.contains("..") || version.starts_with('.') || version.ends_with('.') {
        return false;
    }
    version
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LesCoreError {
    #[error("runtime {0:?} has been removed from LES; RBE does not compile Rust scripts as managed runtimes")]
    RemovedRuntime(String),
    #[error("unknown LES runtime identity {0:?}")]
    UnknownRuntime(String),
    #[error("invalid LES runtime version {0:?}")]
    InvalidVersion(String),
    #[error("unsupported host OS/architecture for LES")]
    UnsupportedHostPlatform,
    #[error("LES runtime {runtime:?} is not supported on host platform {host:?}")]
    UnsupportedPlatformForRuntime { runtime: String, host: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_removed_rust_runtime() {
        assert_eq!(
            LesRuntimeKind::from_key("rbe.sys.rust"),
            Err(LesCoreError::RemovedRuntime("rbe.sys.rust".to_string()))
        );
    }

    #[test]
    fn nodejs_and_bunjs_allow_any_host_supported_version() {
        let win = HostPlatform::new(HostOs::Windows, HostArch::X86_64);
        assert_eq!(
            LesRuntimeKind::NodeJs.version_policy(),
            VersionPolicy::AnySupportedOnHost
        );
        assert_eq!(
            LesRuntimeKind::BunJs.version_policy(),
            VersionPolicy::AnySupportedOnHost
        );
        let req = LesRuntimeRequest::new(LesRuntimeKind::NodeJs, "22.14.0", win).unwrap();
        assert!(req
            .cache_dir(Path::new("/project/.cache/rbe"))
            .ends_with("sys/nodejs/22.14.0/windows-x86_64"));
    }

    #[test]
    fn codon_rejects_unsupported_windows_host_cleanly() {
        let win = HostPlatform::new(HostOs::Windows, HostArch::X86_64);
        let linux = HostPlatform::new(HostOs::Linux, HostArch::X86_64);
        assert!(LesRuntimeRequest::new(LesRuntimeKind::Codon, "0.18.0", win).is_err());
        assert!(LesRuntimeRequest::new(LesRuntimeKind::Codon, "0.18.0", linux).is_ok());
    }
}
