//! `package.host` JSON configuration schema for `package/core/server`.
//!
//! Defines the dual-port server topology (`port` for package distribution +
//! `port + 1` on `127.0.0.1` for the Control Gateway), optional custom domain
//! & Cloudflare DNS settings, and IP/`IDTID` access control policies.

use std::fs;
use std::path::{Path, PathBuf};

use engine_global_idtid::{DEFAULT_REPLAY_WINDOW_MS, HEADER_IDTID};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Operating mode of a self-hosted RBE package server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostMode {
    /// Localhost or internal LAN hosting without public DNS/TLS requirements.
    Local,
    /// Public or private custom-domain hosting (manual DNS or Cloudflare API).
    Domain,
}

/// Package visibility policy on the Distribution Plane (`port`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostVisibility {
    /// Requires authorized machine `IDTID` (and/or `PKG_READ` bearer token) to read/download.
    Private,
    /// Allows public reads/downloads while still accepting post-TLS `IDTID` telemetry.
    Public,
}

/// DNS provider mode for custom-domain setups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DnsProviderKind {
    /// Print exact `A`/`AAAA` and `TXT` records for the operator to configure manually.
    Manual,
    /// Automate DNS + ACME DNS-01 TXT records via Cloudflare's Zones DNS API.
    Cloudflare,
}

/// Control Gateway configuration (always defaults to `port + 1` bound strictly to `127.0.0.1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlGatewayConfig {
    /// Offset added to `port` (default `1`, e.g. `8080` → `8081`).
    #[serde(default = "default_port_offset")]
    pub port_offset: u16,
    /// Bind address for the Control Gateway (default `"127.0.0.1"` — local machine only).
    #[serde(default = "default_control_bind")]
    pub bind: String,
    /// URL prefix for control endpoints (default `"/rbe/control"`).
    #[serde(default = "default_control_prefix")]
    pub prefix: String,
    /// Explicitly allow non-loopback remote admin access (default `false`).
    #[serde(default)]
    pub allow_remote_admin: bool,
}

impl Default for ControlGatewayConfig {
    fn default() -> Self {
        Self {
            port_offset: default_port_offset(),
            bind: default_control_bind(),
            prefix: default_control_prefix(),
            allow_remote_admin: false,
        }
    }
}

/// Cloudflare DNS API configuration (token is always read from an environment variable).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudflareDnsConfig {
    /// Cloudflare Zone ID for the target domain.
    pub zone_id: String,
    /// Name of the environment variable holding a scoped `Zone:DNS:Edit` API token.
    pub api_token_env: String,
    /// Whether to enable Cloudflare orange-cloud proxy on the `A`/`AAAA` record.
    #[serde(default = "default_true")]
    pub proxied: bool,
}

/// Custom domain + TLS configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainConfig {
    /// Target hostname (e.g. `"pkg.example.com"`).
    pub hostname: String,
    /// Public IPv4 of the VM/host (used for `A` record generation/sync).
    #[serde(default)]
    pub public_ipv4: Option<String>,
    /// Public IPv6 of the VM/host (used for `AAAA` record generation/sync).
    #[serde(default)]
    pub public_ipv6: Option<String>,
    /// DNS automation mode (`manual` or `cloudflare`).
    pub dns_provider: DnsProviderKind,
    /// Optional Cloudflare settings (required when `dns_provider == Cloudflare`).
    #[serde(default)]
    pub cloudflare: Option<CloudflareDnsConfig>,
    /// TLS strategy (`"acme-dns01"`, `"acme-http01"`, or `"reverse-proxy"`).
    #[serde(default = "default_tls_mode")]
    pub tls: String,
}

/// Access control & `IDTID` security policy for the Distribution Plane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostSecurityConfig {
    /// `private` (default) or `public`.
    #[serde(default = "default_visibility")]
    pub visibility: HostVisibility,
    /// Require valid signed `IDTID` headers on distribution requests.
    #[serde(default = "default_true")]
    pub require_idtid: bool,
    /// Header name carrying the machine `IDTID` (default `"x-package-intruder"`).
    #[serde(default = "default_idtid_header")]
    pub idtid_header: String,
    /// Allowed client IP addresses (empty = allow any non-denied IP).
    #[serde(default)]
    pub ip_allowlist: Vec<String>,
    /// Explicitly blocked client IP addresses (always evaluated first).
    #[serde(default)]
    pub ip_denylist: Vec<String>,
    /// Maximum replay window in milliseconds for signed `IDTID` timestamps.
    #[serde(default = "default_replay_window")]
    pub replay_window_ms: u64,
}

impl Default for HostSecurityConfig {
    fn default() -> Self {
        Self {
            visibility: default_visibility(),
            require_idtid: true,
            idtid_header: default_idtid_header(),
            ip_allowlist: Vec::new(),
            ip_denylist: Vec::new(),
            replay_window_ms: DEFAULT_REPLAY_WINDOW_MS,
        }
    }
}

/// Storage settings for `.rbe.zip` archives and catalog metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStorageConfig {
    /// Directory storing content-addressed `.rbe.zip` archives and metadata.
    pub data_dir: PathBuf,
    /// Maximum upload size in bytes (default 128 MiB).
    #[serde(default = "default_max_artifact_bytes")]
    pub max_artifact_bytes: u64,
}

/// Root `package.host` JSON configuration file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageHostConfig {
    /// Schema version (must be `1`).
    #[serde(default = "default_format")]
    pub format: u32,
    /// `local` or `domain`.
    pub mode: HostMode,
    /// Bind IP for the Distribution Plane (e.g. `"127.0.0.1"` or `"0.0.0.0"`).
    #[serde(default = "default_dist_bind")]
    pub bind: String,
    /// Distribution Plane port (e.g. `8080`). Control Gateway uses `port + port_offset`.
    pub port: u16,
    /// Public base URL used in generated `artifact_url` fields.
    pub public_base_url: String,
    /// Control Gateway settings (`port + 1`, `127.0.0.1` by default).
    #[serde(default)]
    pub control_gateway: ControlGatewayConfig,
    /// Optional custom domain & Cloudflare DNS configuration.
    #[serde(default)]
    pub domain: Option<DomainConfig>,
    /// IP & `IDTID` security policy.
    #[serde(default)]
    pub security: HostSecurityConfig,
    /// Package artifact storage settings.
    pub storage: HostStorageConfig,
}

fn default_format() -> u32 {
    1
}
fn default_port_offset() -> u16 {
    1
}
fn default_control_bind() -> String {
    "127.0.0.1".to_string()
}
fn default_control_prefix() -> String {
    "/rbe/control".to_string()
}
fn default_dist_bind() -> String {
    "127.0.0.1".to_string()
}
fn default_true() -> bool {
    true
}
fn default_visibility() -> HostVisibility {
    HostVisibility::Private
}
fn default_idtid_header() -> String {
    HEADER_IDTID.to_string()
}
fn default_replay_window() -> u64 {
    DEFAULT_REPLAY_WINDOW_MS
}
fn default_tls_mode() -> String {
    "acme-dns01".to_string()
}
fn default_max_artifact_bytes() -> u64 {
    128 * 1024 * 1024
}

/// Validation errors for `package.host`.
#[derive(Debug, Error)]
pub enum HostConfigError {
    #[error("I/O error reading package.host: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid JSON in package.host: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported package.host format version {0}")]
    UnsupportedFormat(u32),
    #[error("control gateway port overflow: {port} + {offset} exceeds 65535")]
    ControlPortOverflow { port: u16, offset: u16 },
    #[error("control gateway cannot bind non-loopback {0:?} unless allowRemoteAdmin is true")]
    UnsafeControlBind(String),
    #[error("domain mode requires a `domain` configuration block")]
    MissingDomainBlock,
    #[error("cloudflare DNS provider requires a `domain.cloudflare` block")]
    MissingCloudflareBlock,
}

impl PackageHostConfig {
    /// Loads and validates a `package.host` JSON file from disk.
    pub fn load(path: &Path) -> Result<Self, HostConfigError> {
        let raw = fs::read_to_string(path)?;
        let cfg: Self = serde_json::from_str(&raw)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Computes the Control Gateway port (`port + port_offset`, default `port + 1`).
    pub fn control_port(&self) -> Result<u16, HostConfigError> {
        self.port
            .checked_add(self.control_gateway.port_offset)
            .ok_or(HostConfigError::ControlPortOverflow {
                port: self.port,
                offset: self.control_gateway.port_offset,
            })
    }

    /// Validates security and topology invariants.
    pub fn validate(&self) -> Result<(), HostConfigError> {
        if self.format != 1 {
            return Err(HostConfigError::UnsupportedFormat(self.format));
        }
        let _ = self.control_port()?;

        let is_loopback = matches!(
            self.control_gateway.bind.as_str(),
            "127.0.0.1" | "::1" | "localhost"
        );
        if !is_loopback && !self.control_gateway.allow_remote_admin {
            return Err(HostConfigError::UnsafeControlBind(
                self.control_gateway.bind.clone(),
            ));
        }

        if self.mode == HostMode::Domain {
            let domain = self
                .domain
                .as_ref()
                .ok_or(HostConfigError::MissingDomainBlock)?;
            if domain.dns_provider == DnsProviderKind::Cloudflare && domain.cloudflare.is_none() {
                return Err(HostConfigError::MissingCloudflareBlock);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_package_host_and_computes_port_plus_one_control_gateway() {
        let raw = r#"{
			"format": 1,
			"mode": "domain",
			"bind": "0.0.0.0",
			"port": 8080,
			"publicBaseUrl": "https://pkg.example.com",
			"domain": {
				"hostname": "pkg.example.com",
				"publicIpv4": "203.0.113.10",
				"dnsProvider": "cloudflare",
				"cloudflare": {
					"zoneId": "zone-123",
					"apiTokenEnv": "RBE_CF_DNS_TOKEN",
					"proxied": true
				}
			},
			"storage": {
				"dataDir": "./data/pkg-host"
			}
		}"#;
        let cfg: PackageHostConfig = serde_json::from_str(raw).unwrap();
        cfg.validate().unwrap();
        assert_eq!(cfg.control_port().unwrap(), 8081);
        assert_eq!(cfg.control_gateway.bind, "127.0.0.1");
        assert_eq!(cfg.security.visibility, HostVisibility::Private);
    }

    #[test]
    fn rejects_public_control_gateway_bind_without_explicit_opt_in() {
        let raw = r#"{
			"format": 1,
			"mode": "local",
			"port": 8080,
			"publicBaseUrl": "http://127.0.0.1:8080",
			"controlGateway": {
				"bind": "0.0.0.0",
				"allowRemoteAdmin": false
			},
			"storage": {
				"dataDir": "./data/pkg-host"
			}
		}"#;
        let cfg: PackageHostConfig = serde_json::from_str(raw).unwrap();
        assert!(matches!(
            cfg.validate(),
            Err(HostConfigError::UnsafeControlBind(_))
        ));
    }
}
