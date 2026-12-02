//! Permanent per-OS-install machine identity (`IDTID`) for RBE (`package/core/idtid`).
//!
//! Every machine running RBE generates a single permanent `IDTID` once and seals its
//! Ed25519 keypair locally. It is never regenerated unless the OS installation itself
//! is wiped. Both the **Global Registry** and **Private self-hosted registries** use
//! `IDTID` so SSE streams, connection sizing, and private machine authorization work cleanly.
//!
//! Security model (TLS-first):
//! - `IDTID` carries network telemetry (`ipv4`, `ipv6`, `network_route_hint`,
//!   `recorded_os_bandwidth_bps`), which is sensitive on public networks.
//! - [`IdtidTransportPolicy`] strictly blocks transmitting `IDTID` headers or telemetry
//!   until an encrypted HTTPS/TLS connection is established (with an explicit loopback-only
//!   override for `127.0.0.1` / `localhost` / `::1` during local development).
//! - Every post-TLS request signs `(idtid || timestamp_ms || method || path)` with the
//!   machine's sealed Ed25519 private key so copying the `x-package-intruder` header
//!   string alone cannot spoof a machine identity.

#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use url::Url;

/// Default header carrying the permanent machine `IDTID`.
pub const HEADER_IDTID: &str = "x-package-intruder";
/// Header carrying the millisecond UNIX timestamp covered by the Ed25519 signature.
pub const HEADER_IDTID_TS: &str = "x-package-intruder-ts";
/// Header carrying the hex-encoded Ed25519 signature over `(idtid || ts || method || path)`.
pub const HEADER_IDTID_SIG: &str = "x-package-intruder-sig";
/// Header carrying the JSON-encoded machine telemetry (ONLY transmitted post-TLS).
pub const HEADER_IDTID_META: &str = "x-package-intruder-meta";

/// Maximum clock skew / replay window accepted by servers (30 seconds).
pub const DEFAULT_REPLAY_WINDOW_MS: u64 = 30_000;

/// Network and OS speed telemetry attached to a machine's `IDTID`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineTelemetry {
    /// Detected or configured IPv4 address (if present).
    pub ipv4: Option<String>,
    /// Detected or configured IPv6 address (if present).
    pub ipv6: Option<String>,
    /// Network routing hint (e.g. `"lan:192.168.1.0/24"`, `"wan"`, `"loopback"`).
    pub network_route_hint: String,
    /// Recorded OS-level throughput in bytes/sec (used to tune SSE/download chunk buffers).
    pub recorded_os_bandwidth_bps: u64,
    /// Operating system family (e.g. `"windows"`, `"linux"`, `"macos"`).
    pub os: String,
    /// CPU architecture (e.g. `"x86_64"`, `"aarch64"`).
    pub arch: String,
}

impl Default for MachineTelemetry {
    fn default() -> Self {
        Self {
            ipv4: None,
            ipv6: None,
            network_route_hint: "auto".to_string(),
            recorded_os_bandwidth_bps: 10 * 1024 * 1024, // 10 MiB/s conservative default
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
        }
    }
}

/// Sealed on-disk permanent `IDTID` record created once per OS installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SealedMachineIdentity {
    /// Schema format version.
    pub format: u32,
    /// Permanent deterministic `IDTID` string (`idtid_<32-hex>`).
    pub idtid: String,
    /// Hex-encoded 32-byte Ed25519 public key registered with Global/Private registries.
    pub public_key_hex: String,
    /// Hex-encoded 32-byte Ed25519 private signing key (sealed on disk; never transmitted).
    pub secret_key_hex: String,
    /// UNIX epoch milliseconds when this machine identity was originally created.
    pub created_at_ms: u64,
    /// Live OS network & throughput telemetry updated in place without changing `idtid`.
    pub telemetry: MachineTelemetry,
}

/// Public registration record stored on a Global or Private registry server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisteredMachine {
    /// Permanent machine `IDTID`.
    pub idtid: String,
    /// Hex-encoded Ed25519 public key used to verify signed requests.
    pub public_key_hex: String,
    /// Human-readable label (e.g. `"kate-dev-win11"`).
    pub label: String,
    /// Last observed telemetry sent over TLS.
    pub last_telemetry: Option<MachineTelemetry>,
}

/// Signed request headers emitted by the client ONLY after TLS is verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedIdtidHeaders {
    pub idtid: String,
    pub timestamp_ms: u64,
    pub signature_hex: String,
    pub telemetry_json: String,
}

/// Enforces that `IDTID` and machine telemetry never cross an unencrypted channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdtidTransportPolicy {
    /// Allows plain `http://` ONLY for loopback (`127.0.0.1`, `localhost`, `::1`).
    pub allow_insecure_loopback: bool,
}

impl Default for IdtidTransportPolicy {
    fn default() -> Self {
        Self {
            allow_insecure_loopback: false,
        }
    }
}

impl IdtidTransportPolicy {
    /// Validates that `endpoint` has an encrypted TLS transport before releasing `IDTID`.
    pub fn verify_tls_before_sending(&self, endpoint: &Url) -> Result<(), IdtidError> {
        match endpoint.scheme() {
            "https" => Ok(()),
            "http" if self.allow_insecure_loopback && is_loopback_host(endpoint.host_str()) => {
                Ok(())
            }
            _ => Err(IdtidError::TlsRequiredBeforeIdtid(endpoint.to_string())),
        }
    }
}

fn is_loopback_host(host: Option<&str>) -> bool {
    matches!(host, Some("localhost" | "127.0.0.1" | "::1" | "[::1]"))
}

/// Errors produced during `IDTID` generation, persistence, transport gating, or verification.
#[derive(Debug, Error)]
pub enum IdtidError {
    #[error("TLS encrypted connection is required before transmitting IDTID to {0}")]
    TlsRequiredBeforeIdtid(String),
    #[error("I/O error accessing sealed IDTID store: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error parsing sealed IDTID store: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid Ed25519 key material")]
    InvalidKeyMaterial,
    #[error("invalid IDTID signature")]
    InvalidSignature,
    #[error("IDTID timestamp {observed_ms} outside allowed ±{window_ms}ms replay window")]
    TimestampOutsideWindow { observed_ms: u64, window_ms: u64 },
}

impl SealedMachineIdentity {
    /// Loads an existing sealed `IDTID` from `path`, or generates and persists one ONCE.
    ///
    /// If `path` already exists, it is NEVER overwritten or regenerated.
    pub fn load_or_create_once(
        path: &Path,
        os_machine_seed: Option<&str>,
        initial_telemetry: MachineTelemetry,
    ) -> Result<Self, IdtidError> {
        if path.exists() {
            let raw = fs::read_to_string(path)?;
            let loaded: Self = serde_json::from_str(&raw)?;
            return Ok(loaded);
        }

        let identity = Self::generate(os_machine_seed, initial_telemetry);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let serialized = serde_json::to_string_pretty(&identity)?;
        fs::write(path, serialized)?;
        Ok(identity)
    }

    /// Generates a fresh permanent `IDTID` + Ed25519 keypair.
    pub fn generate(os_machine_seed: Option<&str>, telemetry: MachineTelemetry) -> Self {
        let signing_key = SigningKey::generate(&mut OsRng);
        let verifying_key = signing_key.verifying_key();
        let public_bytes = verifying_key.to_bytes();

        let mut hasher = Sha256::new();
        hasher.update(b"rbe.idtid.v1:");
        if let Some(seed) = os_machine_seed {
            hasher.update(seed.as_bytes());
        }
        hasher.update(public_bytes);
        let digest = hasher.finalize();
        let idtid = format!("idtid_{}", hex::encode(&digest[..16]));

        Self {
            format: 1,
            idtid,
            public_key_hex: hex::encode(public_bytes),
            secret_key_hex: hex::encode(signing_key.to_bytes()),
            created_at_ms: now_unix_ms(),
            telemetry,
        }
    }

    /// Updates live OS bandwidth/network telemetry without ever changing `idtid` or keys.
    pub fn update_recorded_speed(&mut self, bytes_per_sec: u64) {
        if bytes_per_sec > 0 {
            self.telemetry.recorded_os_bandwidth_bps = bytes_per_sec;
        }
    }

    /// Computes the recommended download/SSE chunk size (16 KiB .. 1 MiB) from OS speed.
    pub fn recommended_chunk_bytes(&self) -> usize {
        let bps = self.telemetry.recorded_os_bandwidth_bps;
        if bps >= 100 * 1024 * 1024 {
            512 * 1024
        } else if bps >= 20 * 1024 * 1024 {
            128 * 1024
        } else if bps >= 5 * 1024 * 1024 {
            64 * 1024
        } else {
            16 * 1024
        }
    }

    /// Returns the public registration record safe to register on Global or Private servers.
    pub fn to_registered(&self, label: impl Into<String>) -> RegisteredMachine {
        RegisteredMachine {
            idtid: self.idtid.clone(),
            public_key_hex: self.public_key_hex.clone(),
            label: label.into(),
            last_telemetry: Some(self.telemetry.clone()),
        }
    }

    /// Signs an HTTP/SSE request for `endpoint` AFTER verifying TLS transport policy.
    pub fn sign_request_post_tls(
        &self,
        endpoint: &Url,
        method: &str,
        path_and_query: &str,
        policy: IdtidTransportPolicy,
    ) -> Result<SignedIdtidHeaders, IdtidError> {
        policy.verify_tls_before_sending(endpoint)?;
        let secret_bytes: [u8; 32] = hex::decode(&self.secret_key_hex)
            .map_err(|_| IdtidError::InvalidKeyMaterial)?
            .try_into()
            .map_err(|_| IdtidError::InvalidKeyMaterial)?;
        let signing_key = SigningKey::from_bytes(&secret_bytes);

        let timestamp_ms = now_unix_ms();
        let payload = canonical_signing_payload(&self.idtid, timestamp_ms, method, path_and_query);
        let sig: Signature = signing_key.sign(payload.as_bytes());
        let telemetry_json = serde_json::to_string(&self.telemetry)?;

        Ok(SignedIdtidHeaders {
            idtid: self.idtid.clone(),
            timestamp_ms,
            signature_hex: hex::encode(sig.to_bytes()),
            telemetry_json,
        })
    }
}

/// Verifies a signed `IDTID` request against a server-registered machine public key.
pub fn verify_signed_request(
    registered: &RegisteredMachine,
    idtid_header: &str,
    timestamp_ms: u64,
    signature_hex: &str,
    method: &str,
    path_and_query: &str,
    replay_window_ms: u64,
) -> Result<(), IdtidError> {
    if registered.idtid != idtid_header {
        return Err(IdtidError::InvalidSignature);
    }

    let now = now_unix_ms();
    let delta = now.abs_diff(timestamp_ms);
    if delta > replay_window_ms {
        return Err(IdtidError::TimestampOutsideWindow {
            observed_ms: timestamp_ms,
            window_ms: replay_window_ms,
        });
    }

    let pub_bytes: [u8; 32] = hex::decode(&registered.public_key_hex)
        .map_err(|_| IdtidError::InvalidKeyMaterial)?
        .try_into()
        .map_err(|_| IdtidError::InvalidKeyMaterial)?;
    let verifying_key =
        VerifyingKey::from_bytes(&pub_bytes).map_err(|_| IdtidError::InvalidKeyMaterial)?;

    let sig_bytes: [u8; 64] = hex::decode(signature_hex)
        .map_err(|_| IdtidError::InvalidSignature)?
        .try_into()
        .map_err(|_| IdtidError::InvalidSignature)?;
    let signature = Signature::from_bytes(&sig_bytes);

    let payload = canonical_signing_payload(idtid_header, timestamp_ms, method, path_and_query);
    verifying_key
        .verify(payload.as_bytes(), &signature)
        .map_err(|_| IdtidError::InvalidSignature)
}

fn canonical_signing_payload(
    idtid: &str,
    timestamp_ms: u64,
    method: &str,
    path_and_query: &str,
) -> String {
    format!(
        "{idtid}\n{timestamp_ms}\n{}\n{path_and_query}",
        method.to_ascii_uppercase()
    )
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idtid_persists_once_and_never_regenerates() {
        let dir = std::env::temp_dir().join(format!("rbe_idtid_test_{}", now_unix_ms()));
        let path = dir.join("machine.idtid.json");

        let first = SealedMachineIdentity::load_or_create_once(
            &path,
            Some("win-machine-guid-123"),
            MachineTelemetry::default(),
        )
        .unwrap();
        let second = SealedMachineIdentity::load_or_create_once(
            &path,
            Some("different-seed-ignored"),
            MachineTelemetry::default(),
        )
        .unwrap();

        assert_eq!(first.idtid, second.idtid);
        assert_eq!(first.public_key_hex, second.public_key_hex);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocks_plaintext_http_and_verifies_post_tls_signature() {
        let mut telemetry = MachineTelemetry::default();
        telemetry.ipv4 = Some("192.168.1.50".to_string());
        telemetry.ipv6 = Some("2001:db8::1".to_string());
        telemetry.recorded_os_bandwidth_bps = 150 * 1024 * 1024;

        let id = SealedMachineIdentity::generate(Some("os-seed"), telemetry);
        assert_eq!(id.recommended_chunk_bytes(), 512 * 1024);

        // Plain HTTP to public domain MUST fail closed
        let insecure = Url::parse("http://pkg.example.com/api/rpx/events").unwrap();
        assert!(matches!(
            id.sign_request_post_tls(
                &insecure,
                "GET",
                "/api/rpx/events",
                IdtidTransportPolicy::default()
            ),
            Err(IdtidError::TlsRequiredBeforeIdtid(_))
        ));

        // HTTPS succeeds and verifies cleanly
        let secure = Url::parse("https://pkg.example.com/api/rpx/events").unwrap();
        let headers = id
            .sign_request_post_tls(
                &secure,
                "GET",
                "/api/rpx/events",
                IdtidTransportPolicy::default(),
            )
            .unwrap();
        let registered = id.to_registered("dev-node");
        verify_signed_request(
            &registered,
            &headers.idtid,
            headers.timestamp_ms,
            &headers.signature_hex,
            "GET",
            "/api/rpx/events",
            DEFAULT_REPLAY_WINDOW_MS,
        )
        .unwrap();

        // Tampered path fails verification
        assert!(verify_signed_request(
            &registered,
            &headers.idtid,
            headers.timestamp_ms,
            &headers.signature_hex,
            "GET",
            "/api/rpx/index",
            DEFAULT_REPLAY_WINDOW_MS,
        )
        .is_err());
    }
}
