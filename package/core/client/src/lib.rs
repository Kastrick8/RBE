//! RBE Package Client (`package/core/client`).
//!
//! Reads the client-side `package.rbe.json` configuration, attaches the machine's
//! permanent `IDTID` strictly **after** TLS transport validation, queries either
//! the Global RBE Registry or a user-hosted `package/core/server` domain/localhost,
//! and decodes live SSE (`text/event-stream`) catalog events.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use engine_global_idtid::{
    IdtidError, IdtidTransportPolicy, SealedMachineIdentity, HEADER_IDTID, HEADER_IDTID_META,
    HEADER_IDTID_SIG, HEADER_IDTID_TS,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, AUTHORIZATION};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

/// Default Global RBE Registry base URL when no override is configured.
pub const DEFAULT_GLOBAL_REGISTRY: &str = "https://kastrick-backend.onrender.com";

/// Per-registry entry inside client-side `package.rbe.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientRegistryTarget {
    /// Base URL of the registry (HTTPS required for remote domains).
    pub url: String,
    /// Optional environment variable holding a bearer token for private hosts.
    #[serde(default)]
    pub auth_token_env: Option<String>,
    /// Explicitly allow plain `http://` ONLY on loopback (`127.0.0.1` / `localhost` / `::1`).
    #[serde(default)]
    pub allow_insecure_loopback: bool,
}

/// Client-side `package.rbe.json` schema (simple project manifest + registry routing).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientPackageConfig {
    /// Schema format version (default `1`).
    #[serde(default = "default_format")]
    pub format: u32,
    /// Application name.
    pub name: String,
    /// Application version.
    pub version: String,
    /// Primary registry URL (defaults to Global RBE Registry).
    #[serde(default = "default_registry_target")]
    pub registry: ClientRegistryTarget,
    /// Optional additional named/scoped registries (e.g. `"@internal"` → self-hosted domain).
    #[serde(default)]
    pub scoped_registries: BTreeMap<String, ClientRegistryTarget>,
    /// Requested root packages (`name -> semver requirement`).
    #[serde(default)]
    pub packages: BTreeMap<String, serde_json::Value>,
}

fn default_format() -> u32 {
    1
}

fn default_registry_target() -> ClientRegistryTarget {
    ClientRegistryTarget {
        url: DEFAULT_GLOBAL_REGISTRY.to_string(),
        auth_token_env: None,
        allow_insecure_loopback: false,
    }
}

impl ClientPackageConfig {
    /// Loads and parses a client-side `package.rbe.json` file from disk.
    pub fn load(path: &Path) -> Result<Self, PackageClientError> {
        let raw = fs::read_to_string(path)?;
        let cfg: Self = serde_json::from_str(&raw)?;
        Ok(cfg)
    }

    /// Resolves which registry serves `package_name` (matching `@scope/...` prefixes first).
    pub fn resolve_registry_for(&self, package_name: &str) -> &ClientRegistryTarget {
        if let Some((scope, _)) = package_name.split_once('/') {
            if let Some(target) = self.scoped_registries.get(scope) {
                return target;
            }
        }
        &self.registry
    }
}

/// Lifecycle log events emitted by [`PackageClient`] (wired into `engine/crates/logger` in Phase 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientLifecycleEvent {
    /// Emitted on client startup (`"Initializing packaging client"`).
    InitializingPackagingClient { registry_url: String, idtid: String },
    /// TLS transport verified before releasing `IDTID` headers.
    TlsVerifiedForIdtid { endpoint: String },
    /// Registry index snapshot fetched.
    IndexFetched {
        revision: String,
        package_count: usize,
    },
    /// Live SSE event received from `GET /api/rpx/events`.
    SseEventReceived(RegistrySseEvent),
}

/// Live Server-Sent Event pushed by `package/core/server` (`GET /api/rpx/events`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum RegistrySseEvent {
    /// A new package version was published and sealed with SHA-256.
    PackagePublished {
        package: String,
        version: String,
        sha256: String,
        revision: String,
    },
    /// A package version was yanked on the Control Gateway.
    PackageYanked {
        package: String,
        version: String,
        revision: String,
    },
    /// General catalog revision update.
    IndexUpdated { revision: String },
}

/// Summary response returned by `GET /api/rpx/index?index-list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexListSnapshot {
    pub format: u32,
    pub revision: String,
    pub packages: BTreeMap<String, Vec<String>>,
}

/// Exact release metadata returned by `GET /api/rpx/index?package=<name>&version=<ver>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageReleaseRecord {
    pub package: String,
    pub version: String,
    pub revision: String,
    pub artifact_url: String,
    pub artifact_sha256: String,
    pub artifact_size: u64,
    pub yanked: bool,
}

/// Errors returned by [`PackageClient`].
#[derive(Debug, Error)]
pub enum PackageClientError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid registry URL {0:?}: {1}")]
    InvalidUrl(String, #[source] url::ParseError),
    #[error("IDTID transport/signing error: {0}")]
    Idtid(#[from] IdtidError),
    #[error("HTTP request error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("registry returned HTTP status {0}")]
    HttpStatus(u16),
    #[error("invalid SSE event frame: {0}")]
    InvalidSseFrame(String),
}

/// Async RBE package client with TLS-first `IDTID` authentication and SSE parsing.
#[derive(Debug, Clone)]
pub struct PackageClient {
    base: Url,
    http: Client,
    identity: SealedMachineIdentity,
    policy: IdtidTransportPolicy,
    bearer_token: Option<String>,
    lifecycle_log: Vec<ClientLifecycleEvent>,
}

impl PackageClient {
    /// Initializes the packaging client for `target` using the machine's permanent `IDTID`.
    pub fn new(
        target: &ClientRegistryTarget,
        identity: SealedMachineIdentity,
    ) -> Result<Self, PackageClientError> {
        let base = Url::parse(&target.url)
            .map_err(|e| PackageClientError::InvalidUrl(target.url.clone(), e))?;
        let policy = IdtidTransportPolicy {
            allow_insecure_loopback: target.allow_insecure_loopback,
        };
        // Enforce TLS-first before initializing client for this target.
        policy.verify_tls_before_sending(&base)?;

        let bearer_token = target
            .auth_token_env
            .as_deref()
            .and_then(|env_key| std::env::var(env_key).ok())
            .filter(|v| !v.trim().is_empty());

        let http = Client::builder()
            .https_only(!target.allow_insecure_loopback)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(45))
            .user_agent("rbe-package-client/0.1.0")
            .build()?;

        let lifecycle_log = vec![
            ClientLifecycleEvent::InitializingPackagingClient {
                registry_url: base.to_string(),
                idtid: identity.idtid.clone(),
            },
            ClientLifecycleEvent::TlsVerifiedForIdtid {
                endpoint: base.to_string(),
            },
        ];

        Ok(Self {
            base,
            http,
            identity,
            policy,
            bearer_token,
            lifecycle_log,
        })
    }

    /// Returns lifecycle events recorded by this client instance.
    pub fn lifecycle_events(&self) -> &[ClientLifecycleEvent] {
        &self.lifecycle_log
    }

    /// Builds post-TLS signed `IDTID` + optional bearer headers for a request.
    pub fn build_signed_headers(
        &self,
        endpoint: &Url,
        method: &str,
    ) -> Result<HeaderMap, PackageClientError> {
        let path_and_query = match endpoint.query() {
            Some(q) => format!("{}?{q}", endpoint.path()),
            None => endpoint.path().to_string(),
        };
        let signed =
            self.identity
                .sign_request_post_tls(endpoint, method, &path_and_query, self.policy)?;

        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static(HEADER_IDTID),
            HeaderValue::from_str(&signed.idtid).expect("valid idtid header"),
        );
        headers.insert(
            HeaderName::from_static(HEADER_IDTID_TS),
            HeaderValue::from_str(&signed.timestamp_ms.to_string()).expect("valid ts header"),
        );
        headers.insert(
            HeaderName::from_static(HEADER_IDTID_SIG),
            HeaderValue::from_str(&signed.signature_hex).expect("valid sig header"),
        );
        headers.insert(
            HeaderName::from_static(HEADER_IDTID_META),
            HeaderValue::from_str(&signed.telemetry_json).expect("valid meta header"),
        );
        if let Some(ref token) = self.bearer_token {
            if let Ok(val) = HeaderValue::from_str(&format!("Bearer {token}")) {
                headers.insert(AUTHORIZATION, val);
            }
        }
        Ok(headers)
    }

    /// Fetches `GET /api/rpx/index?index-list` over a TLS-verified `IDTID`-signed request.
    pub async fn fetch_index_list(&mut self) -> Result<IndexListSnapshot, PackageClientError> {
        let mut url = self
            .base
            .join("api/rpx/index")
            .map_err(|e| PackageClientError::InvalidUrl(self.base.to_string(), e))?;
        url.set_query(Some("index-list="));

        let headers = self.build_signed_headers(&url, "GET")?;
        let resp = self.http.get(url).headers(headers).send().await?;
        if !resp.status().is_success() {
            return Err(PackageClientError::HttpStatus(resp.status().as_u16()));
        }
        let snapshot: IndexListSnapshot = resp.json().await?;
        self.lifecycle_log.push(ClientLifecycleEvent::IndexFetched {
            revision: snapshot.revision.clone(),
            package_count: snapshot.packages.len(),
        });
        Ok(snapshot)
    }

    /// Fetches exact release metadata `GET /api/rpx/index?package=<name>&version=<ver>`.
    pub async fn fetch_package_release(
        &self,
        package: &str,
        version: &str,
    ) -> Result<PackageReleaseRecord, PackageClientError> {
        let mut url = self
            .base
            .join("api/rpx/index")
            .map_err(|e| PackageClientError::InvalidUrl(self.base.to_string(), e))?;
        url.query_pairs_mut()
            .append_pair("package", package)
            .append_pair("version", version);

        let headers = self.build_signed_headers(&url, "GET")?;
        let resp = self.http.get(url).headers(headers).send().await?;
        if !resp.status().is_success() {
            return Err(PackageClientError::HttpStatus(resp.status().as_u16()));
        }
        Ok(resp.json().await?)
    }

    /// Opens the `GET /api/rpx/events` SSE stream with post-TLS `IDTID` authentication.
    pub async fn open_sse_stream(&self) -> Result<reqwest::Response, PackageClientError> {
        let url = self
            .base
            .join("api/rpx/events")
            .map_err(|e| PackageClientError::InvalidUrl(self.base.to_string(), e))?;
        let mut headers = self.build_signed_headers(&url, "GET")?;
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        let resp = self.http.get(url).headers(headers).send().await?;
        if !resp.status().is_success() {
            return Err(PackageClientError::HttpStatus(resp.status().as_u16()));
        }
        Ok(resp)
    }
}

/// Parses a single `data: <json>` SSE frame emitted by `package/core/server`.
pub fn parse_sse_data_line(line: &str) -> Result<Option<RegistrySseEvent>, PackageClientError> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with(':') {
        return Ok(None);
    }
    if let Some(payload) = trimmed.strip_prefix("data:") {
        let event: RegistrySseEvent = serde_json::from_str(payload.trim())
            .map_err(|e| PackageClientError::InvalidSseFrame(e.to_string()))?;
        return Ok(Some(event));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_global_idtid::MachineTelemetry;

    #[test]
    fn client_config_routes_scoped_and_default_registries() {
        let raw = r#"{
			"format": 1,
			"name": "demo-app",
			"version": "1.0.0",
			"scopedRegistries": {
				"@internal": {
					"url": "https://pkg.internal.example",
					"authTokenEnv": "INTERNAL_PKG_TOKEN"
				}
			},
			"packages": {
				"advancenet": "^1.4.0",
				"@internal/auth": "^2.0.0"
			}
		}"#;
        let cfg: ClientPackageConfig = serde_json::from_str(raw).unwrap();
        assert_eq!(
            cfg.resolve_registry_for("advancenet").url,
            DEFAULT_GLOBAL_REGISTRY
        );
        assert_eq!(
            cfg.resolve_registry_for("@internal/auth").url,
            "https://pkg.internal.example"
        );
    }

    #[test]
    fn initializes_with_lifecycle_log_and_rejects_insecure_remote() {
        let id = SealedMachineIdentity::generate(Some("test"), MachineTelemetry::default());
        let insecure_remote = ClientRegistryTarget {
            url: "http://pkg.example.com".to_string(),
            auth_token_env: None,
            allow_insecure_loopback: true,
        };
        assert!(matches!(
            PackageClient::new(&insecure_remote, id.clone()),
            Err(PackageClientError::Idtid(
                IdtidError::TlsRequiredBeforeIdtid(_)
            ))
        ));

        let secure = ClientRegistryTarget {
            url: "https://pkg.example.com".to_string(),
            auth_token_env: None,
            allow_insecure_loopback: false,
        };
        let client = PackageClient::new(&secure, id).unwrap();
        assert!(matches!(
            client.lifecycle_events()[0],
            ClientLifecycleEvent::InitializingPackagingClient { .. }
        ));
    }

    #[test]
    fn parses_sse_package_published_event() {
        let line = r#"data: {"event":"package_published","package":"advancenet","version":"1.4.0","sha256":"abc123","revision":"rev-5"}"#;
        let parsed = parse_sse_data_line(line).unwrap().expect("sse event");
        assert_eq!(
            parsed,
            RegistrySseEvent::PackagePublished {
                package: "advancenet".to_string(),
                version: "1.4.0".to_string(),
                sha256: "abc123".to_string(),
                revision: "rev-5".to_string(),
            }
        );
    }
}
