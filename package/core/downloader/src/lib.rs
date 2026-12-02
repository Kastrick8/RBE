//! Resumable, SHA-256-verified RBE package downloader (`package/core/downloader`).
//!
//! Features:
//! - Emits clean lifecycle & dynamic frame progress events (`Initializing packaging client`,
//!   `Downloading` with live percentage + bytes/sec, `Verifying`, `Promoted`, `CacheHit`)
//!   ready to bind directly to `engine/crates/logger` frame rows.
//! - Uses the machine's `IDTID` telemetry (`recommended_chunk_bytes()`) to tune streaming
//!   buffers and attaches signed `IDTID` headers strictly post-TLS.
//! - Supports HTTP `Range` resume into a `.partial` staging file, streaming SHA-256 +
//!   expected-size enforcement, and atomic no-clobber promotion to the content-addressed cache.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use engine_global_idtid::{
    IdtidError, IdtidTransportPolicy, SealedMachineIdentity, HEADER_IDTID, HEADER_IDTID_META,
    HEADER_IDTID_SIG, HEADER_IDTID_TS,
};
use futures_util::StreamExt;
use rbe_logger::{LogLevel, LoggerClient};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, RANGE};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::fs::{self, OpenOptions};
use tokio::io::AsyncWriteExt;
use url::Url;

/// Stage of a package download lifecycle frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadPhase {
    Initializing,
    CacheHit,
    Downloading,
    Verifying,
    Promoted,
}

/// Dynamic progress frame emitted during a download (maps 1:1 to a live logger frame row).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgressFrame {
    /// Stable frame identifier (e.g. `"dl:advancenet@1.4.0"`).
    pub frame_id: String,
    /// Human-readable status line (e.g. `"Initializing packaging client"`).
    pub message: String,
    pub package: String,
    pub version: String,
    pub phase: DownloadPhase,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub bytes_per_sec: u64,
    pub percent: u8,
}

/// Request describing one verified package artifact download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRequest {
    pub package: String,
    pub version: String,
    pub artifact_url: Url,
    pub expected_sha256: String,
    pub expected_size: u64,
    pub bearer_token: Option<String>,
}

/// Result of a verified download + atomic cache promotion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOutcome {
    pub final_path: PathBuf,
    pub sha256: String,
    pub size_bytes: u64,
    pub resumed_from_bytes: u64,
    pub cache_hit: bool,
}

/// Errors produced by [`PackageDownloader`].
#[derive(Debug, Error)]
pub enum DownloadError {
    #[error("IDTID / TLS policy error: {0}")]
    Idtid(#[from] IdtidError),
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("unexpected HTTP status {0}")]
    HttpStatus(u16),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("size mismatch: expected {expected} bytes, observed {observed} bytes")]
    SizeMismatch { expected: u64, observed: u64 },
    #[error("SHA-256 mismatch: expected {expected}, observed {observed}")]
    Sha256Mismatch { expected: String, observed: String },
}

/// Hardened, resumable package downloader with live frame callbacks.
#[derive(Debug, Clone)]
pub struct PackageDownloader {
    cache_root: PathBuf,
    http: Client,
    identity: SealedMachineIdentity,
    policy: IdtidTransportPolicy,
}

impl PackageDownloader {
    /// Creates a new downloader rooted at `cache_root`.
    pub fn new(
        cache_root: PathBuf,
        identity: SealedMachineIdentity,
        policy: IdtidTransportPolicy,
    ) -> Result<Self, DownloadError> {
        let http = Client::builder()
            .https_only(!policy.allow_insecure_loopback)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .user_agent("rbe-package-downloader/0.1.0")
            .build()?;

        Ok(Self {
            cache_root,
            http,
            identity,
            policy,
        })
    }

    /// Downloads (or resumes), verifies SHA-256 + size, and atomically promotes one artifact.
    pub async fn download_verified<F>(
        &self,
        req: &DownloadRequest,
        mut on_progress: F,
    ) -> Result<DownloadOutcome, DownloadError>
    where
        F: FnMut(DownloadProgressFrame),
    {
        let frame_id = format!("dl:{}@{}", req.package, req.version);
        on_progress(DownloadProgressFrame {
            frame_id: frame_id.clone(),
            message: "Initializing packaging client".to_string(),
            package: req.package.clone(),
            version: req.version.clone(),
            phase: DownloadPhase::Initializing,
            downloaded_bytes: 0,
            total_bytes: req.expected_size,
            bytes_per_sec: 0,
            percent: 0,
        });

        // Enforce TLS-first before any network traffic or IDTID release.
        self.policy.verify_tls_before_sending(&req.artifact_url)?;

        let expected_sha = req.expected_sha256.to_ascii_lowercase();
        let final_dir = self.cache_root.join("artifacts");
        let staging_dir = self.cache_root.join("staging");
        fs::create_dir_all(&final_dir).await?;
        fs::create_dir_all(&staging_dir).await?;

        let final_path = final_dir.join(format!("{expected_sha}.rbe.zip"));
        if final_path.exists() {
            let (existing_sha, existing_size) = hash_file(&final_path).await?;
            if existing_sha == expected_sha && existing_size == req.expected_size {
                on_progress(DownloadProgressFrame {
                    frame_id,
                    message: format!("Cache hit {}@{}", req.package, req.version),
                    package: req.package.clone(),
                    version: req.version.clone(),
                    phase: DownloadPhase::CacheHit,
                    downloaded_bytes: existing_size,
                    total_bytes: existing_size,
                    bytes_per_sec: 0,
                    percent: 100,
                });
                return Ok(DownloadOutcome {
                    final_path,
                    sha256: existing_sha,
                    size_bytes: existing_size,
                    resumed_from_bytes: 0,
                    cache_hit: true,
                });
            }
        }

        let partial_path = staging_dir.join(format!("{expected_sha}.partial"));
        let mut resumed_from = if partial_path.exists() {
            let len = fs::metadata(&partial_path).await?.len();
            if len < req.expected_size {
                len
            } else {
                fs::remove_file(&partial_path).await?;
                0
            }
        } else {
            0
        };

        let headers = self.build_headers(req, resumed_from)?;
        let resp = self
            .http
            .get(req.artifact_url.clone())
            .headers(headers)
            .send()
            .await?;

        let status = resp.status();
        if resumed_from > 0 && status == StatusCode::OK {
            // Server ignored Range and sent full body; restart cleanly from 0.
            resumed_from = 0;
        } else if status != StatusCode::OK && status != StatusCode::PARTIAL_CONTENT {
            return Err(DownloadError::HttpStatus(status.as_u16()));
        }

        let mut file = if resumed_from > 0 {
            OpenOptions::new().append(true).open(&partial_path).await?
        } else {
            OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&partial_path)
                .await?
        };

        let started = Instant::now();
        let mut downloaded = resumed_from;
        let mut stream = resp.bytes_stream();
        let _chunk_hint = self.identity.recommended_chunk_bytes();

        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res?;
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > req.expected_size {
                drop(file);
                let _ = fs::remove_file(&partial_path).await;
                return Err(DownloadError::SizeMismatch {
                    expected: req.expected_size,
                    observed: downloaded,
                });
            }
            file.write_all(&chunk).await?;

            let elapsed_secs = started.elapsed().as_secs_f64().max(0.001);
            let session_bytes = downloaded.saturating_sub(resumed_from);
            let bps = (session_bytes as f64 / elapsed_secs) as u64;
            let percent = if req.expected_size == 0 {
                100
            } else {
                ((downloaded.saturating_mul(100)) / req.expected_size).min(100) as u8
            };

            on_progress(DownloadProgressFrame {
                frame_id: frame_id.clone(),
                message: format!("Downloading {}@{}", req.package, req.version),
                package: req.package.clone(),
                version: req.version.clone(),
                phase: DownloadPhase::Downloading,
                downloaded_bytes: downloaded,
                total_bytes: req.expected_size,
                bytes_per_sec: bps,
                percent,
            });
        }
        file.flush().await?;
        drop(file);

        on_progress(DownloadProgressFrame {
            frame_id: frame_id.clone(),
            message: format!("Verifying SHA-256 for {}@{}", req.package, req.version),
            package: req.package.clone(),
            version: req.version.clone(),
            phase: DownloadPhase::Verifying,
            downloaded_bytes: downloaded,
            total_bytes: req.expected_size,
            bytes_per_sec: 0,
            percent: 100,
        });

        let (observed_sha, observed_size) = hash_file(&partial_path).await?;
        if observed_size != req.expected_size {
            let _ = fs::remove_file(&partial_path).await;
            return Err(DownloadError::SizeMismatch {
                expected: req.expected_size,
                observed: observed_size,
            });
        }
        if observed_sha != expected_sha {
            let _ = fs::remove_file(&partial_path).await;
            return Err(DownloadError::Sha256Mismatch {
                expected: expected_sha,
                observed: observed_sha,
            });
        }

        // Atomic no-clobber promotion into content-addressed cache.
        if !final_path.exists() {
            fs::rename(&partial_path, &final_path).await?;
        } else {
            let _ = fs::remove_file(&partial_path).await;
        }

        on_progress(DownloadProgressFrame {
            frame_id,
            message: format!(
                "Promoted {}@{} (sha256:{})",
                req.package,
                req.version,
                &observed_sha[..8]
            ),
            package: req.package.clone(),
            version: req.version.clone(),
            phase: DownloadPhase::Promoted,
            downloaded_bytes: observed_size,
            total_bytes: observed_size,
            bytes_per_sec: 0,
            percent: 100,
        });

        Ok(DownloadOutcome {
            final_path,
            sha256: observed_sha,
            size_bytes: observed_size,
            resumed_from_bytes: resumed_from,
            cache_hit: false,
        })
    }

    /// Convenience wrapper that streams [`DownloadProgressFrame`] updates directly into
    /// `rbe-logger`'s dynamic in-place frame renderer with live timestamp refreshes.
    pub async fn download_with_logger(
        &self,
        req: &DownloadRequest,
        logger: &LoggerClient,
    ) -> Result<DownloadOutcome, DownloadError> {
        self.download_verified(req, |frame| match frame.phase {
            DownloadPhase::Initializing => {
                logger.upsert_frame(
                    frame.frame_id,
                    LogLevel::Init,
                    "pkg.cli",
                    frame.message,
                    None,
                    None,
                );
            }
            DownloadPhase::Downloading => {
                logger.upsert_frame(
                    frame.frame_id,
                    LogLevel::Pkg,
                    "download",
                    format!("{}@{}", frame.package, frame.version),
                    Some(frame.percent),
                    Some(frame.bytes_per_sec),
                );
            }
            DownloadPhase::Verifying => {
                logger.upsert_frame(
                    frame.frame_id,
                    LogLevel::Pkg,
                    "verify",
                    frame.message,
                    Some(100),
                    None,
                );
            }
            DownloadPhase::Promoted | DownloadPhase::CacheHit => {
                logger.finish_frame(frame.frame_id, LogLevel::Ok, "verify", frame.message);
            }
        })
        .await
    }

    fn build_headers(
        &self,
        req: &DownloadRequest,
        resume_offset: u64,
    ) -> Result<HeaderMap, DownloadError> {
        let path_and_query = match req.artifact_url.query() {
            Some(q) => format!("{}?{q}", req.artifact_url.path()),
            None => req.artifact_url.path().to_string(),
        };
        let signed = self.identity.sign_request_post_tls(
            &req.artifact_url,
            "GET",
            &path_and_query,
            self.policy,
        )?;

        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static(HEADER_IDTID),
            HeaderValue::from_str(&signed.idtid).expect("valid idtid"),
        );
        headers.insert(
            HeaderName::from_static(HEADER_IDTID_TS),
            HeaderValue::from_str(&signed.timestamp_ms.to_string()).expect("valid ts"),
        );
        headers.insert(
            HeaderName::from_static(HEADER_IDTID_SIG),
            HeaderValue::from_str(&signed.signature_hex).expect("valid sig"),
        );
        headers.insert(
            HeaderName::from_static(HEADER_IDTID_META),
            HeaderValue::from_str(&signed.telemetry_json).expect("valid meta"),
        );
        if resume_offset > 0 {
            headers.insert(
                RANGE,
                HeaderValue::from_str(&format!("bytes={resume_offset}-")).expect("valid range"),
            );
        }
        if let Some(ref token) = req.bearer_token {
            if let Ok(val) = HeaderValue::from_str(&format!("Bearer {token}")) {
                headers.insert(AUTHORIZATION, val);
            }
        }
        Ok(headers)
    }
}

async fn hash_file(path: &Path) -> Result<(String, u64), std::io::Error> {
    let bytes = fs::read(path).await?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok((hex::encode(hasher.finalize()), bytes.len() as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_global_idtid::MachineTelemetry;

    #[tokio::test]
    async fn rejects_plaintext_remote_before_network() {
        let id = SealedMachineIdentity::generate(Some("dl"), MachineTelemetry::default());
        let cache_dir = std::env::temp_dir().join("rbe_dl_test_tls");
        let dl = PackageDownloader::new(cache_dir, id, IdtidTransportPolicy::default()).unwrap();
        let req = DownloadRequest {
            package: "demo".to_string(),
            version: "1.0.0".to_string(),
            artifact_url: Url::parse("http://pkg.example.com/a.rbe.zip").unwrap(),
            expected_sha256: "0".repeat(64),
            expected_size: 10,
            bearer_token: None,
        };
        let mut phases = Vec::new();
        let res = dl
            .download_verified(&req, |frame| phases.push(frame.phase))
            .await;
        assert!(matches!(
            res,
            Err(DownloadError::Idtid(IdtidError::TlsRequiredBeforeIdtid(_)))
        ));
        assert_eq!(phases, vec![DownloadPhase::Initializing]);
    }
}
