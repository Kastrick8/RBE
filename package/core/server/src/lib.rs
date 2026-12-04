//! Self-hosted RBE Package Server (`package/core/server`).
//!
//! Runs a dual-port architecture driven by `package.host` and backed by immutable,
//! process-locked `rbe.sys.pkg-server.*` storage:
//! - **Distribution Plane (`port`, e.g. `8080`)**: Read-only package index
//!   (`GET /api/rpx/index`), resumable `Range` downloads (`GET /api/rpx/artifacts/{sha256}`),
//!   and live SSE event streaming (`GET /api/rpx/events`).
//! - **Control Gateway (`port + 1`, e.g. `8081`, bound to `127.0.0.1` by default)**:
//!   Package publishing with automatic SHA-256 sealing into `rbe.sys.pkg-server.pkg_d`,
//!   version yanking, IP/`IDTID` ACL management, DNS planning/sync, and hardcoded
//!   `AuthN → AuthZ` Account Management (`rbe.sys.pkg-server.am`) with `TRUSTED-USER`
//!   login elevation.

#![forbid(unsafe_code)]

pub mod am;
pub mod dns;
pub mod host_config;
pub mod storage;

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use engine_global_idtid::{
    verify_signed_request, MachineTelemetry, RegisteredMachine, HEADER_IDTID_META,
    HEADER_IDTID_SIG, HEADER_IDTID_TS,
};
use package_client::{IndexListSnapshot, PackageReleaseRecord, RegistrySseEvent};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

use crate::am::{AccountManager, AmError, AuthenticatedPrincipal, Permissions, RolePreset};
use crate::dns::{build_domain_link_plan, CloudflareDnsClient};
use crate::host_config::DnsProviderKind;
use crate::host_config::{HostVisibility, PackageHostConfig};
use crate::storage::{AclStoreSnapshot, PkgServerStorage, StorageError};

/// Shared runtime state backing both the Distribution Plane and Control Gateway.
#[derive(Clone)]
pub struct PackageHostState {
    pub config: Arc<PackageHostConfig>,
    storage: Arc<PkgServerStorage>,
    inner: Arc<RwLock<HostMutableState>>,
    sse_tx: broadcast::Sender<RegistrySseEvent>,
}

struct HostMutableState {
    revision_counter: u64,
    /// `package -> (version -> release record)`
    releases: BTreeMap<String, BTreeMap<String, PackageReleaseRecord>>,
    /// Content-addressed `.rbe.zip` bytes keyed by lowercase SHA-256 hex.
    artifacts: BTreeMap<String, Vec<u8>>,
    /// Registered machines approved to authenticate via `IDTID`.
    allowed_machines: BTreeMap<String, RegisteredMachine>,
    /// Explicitly revoked `IDTID`s (always denied).
    denied_idtids: BTreeSet<String>,
    /// Runtime-editable IP allowlist / denylist seeded from `package.host`.
    ip_allowlist: BTreeSet<String>,
    ip_denylist: BTreeSet<String>,
    /// Hardcoded AuthN→AuthZ Account Manager (sealed to `rbe.sys.pkg-server.am`).
    am: AccountManager,
}

impl PackageHostState {
    /// Opens immutable `rbe.sys.pkg-server.*` storage under `config.storage.data_dir`,
    /// restores any previously sealed AM ledger and immutable packages, or bootstraps
    /// a fresh `RootAdmin` account if this is first boot.
    ///
    /// Returns `(state, Option<bootstrap_root_token>)`.
    pub fn open_or_bootstrap(
        config: PackageHostConfig,
        root_username: &str,
        root_password: &str,
    ) -> Result<(Self, Option<String>), StorageError> {
        let storage = PkgServerStorage::open(&config.storage.data_dir)?;

        let (am, bootstrap_token) = if let Some(snapshot) = storage.load_am_snapshot()? {
            (AccountManager::from_snapshot(snapshot), None)
        } else {
            let (fresh_am, tok) =
                AccountManager::bootstrap_root_admin(root_username, root_password);
            storage.save_am_snapshot(&fresh_am.export_snapshot())?;
            (fresh_am, Some(tok))
        };

        let mut releases: BTreeMap<String, BTreeMap<String, PackageReleaseRecord>> =
            BTreeMap::new();
        let mut artifacts = BTreeMap::new();
        let mut max_rev = 1u64;

        for (rec, bytes) in storage.load_all_packages(&config.public_base_url)? {
            if let Some(num) = rec
                .revision
                .strip_prefix("rev-")
                .and_then(|s| s.parse::<u64>().ok())
            {
                max_rev = max_rev.max(num);
            }
            artifacts.insert(rec.artifact_sha256.clone(), bytes);
            releases
                .entry(rec.package.clone())
                .or_default()
                .insert(rec.version.clone(), rec);
        }

        let persisted_acl = storage.load_acl_snapshot()?.unwrap_or_default();
        let mut ip_allowlist: BTreeSet<String> =
            config.security.ip_allowlist.iter().cloned().collect();
        ip_allowlist.extend(persisted_acl.ip_allowlist);
        let mut ip_denylist: BTreeSet<String> =
            config.security.ip_denylist.iter().cloned().collect();
        ip_denylist.extend(persisted_acl.ip_denylist);
        let (sse_tx, _) = broadcast::channel(256);

        let state = Self {
            config: Arc::new(config),
            storage: Arc::new(storage),
            inner: Arc::new(RwLock::new(HostMutableState {
                revision_counter: max_rev,
                releases,
                artifacts,
                allowed_machines: persisted_acl.allowed_machines,
                denied_idtids: persisted_acl.denied_idtids,
                ip_allowlist,
                ip_denylist,
                am,
            })),
            sse_tx,
        };
        Ok((state, bootstrap_token))
    }

    /// Registers an approved machine `IDTID` directly (useful in startup/tests).
    pub fn register_machine(&self, machine: RegisteredMachine) {
        let mut guard = self.inner.write().expect("host state lock");
        guard.denied_idtids.remove(&machine.idtid);
        guard
            .allowed_machines
            .insert(machine.idtid.clone(), machine);
    }

    /// Subscribes to live SSE registry events.
    pub fn subscribe_sse(&self) -> broadcast::Receiver<RegistrySseEvent> {
        self.sse_tx.subscribe()
    }
}

/// Builds the **Distribution Plane** router (`port`, e.g. `8080`).
pub fn distribution_router(state: PackageHostState) -> Router {
    Router::new()
        .route("/api/rpx/index", get(handle_index_query))
        .route("/api/rpx/artifacts/{sha256}", get(handle_artifact_download))
        .route("/api/rpx/events", get(handle_sse_events))
        .with_state(state)
}

/// Builds the **Control Gateway** router (`port + 1`, e.g. `8081`, `127.0.0.1` by default).
pub fn control_gateway_router(state: PackageHostState) -> Router {
    let prefix = state
        .config
        .control_gateway
        .prefix
        .trim_end_matches('/')
        .to_string();
    let sub = Router::new()
        .route("/health", get(handle_control_health))
        .route("/packages/publish", post(handle_control_publish))
        .route("/packages/yank", post(handle_control_yank))
        .route("/acl/machine", post(handle_control_acl_machine))
        .route("/acl/ip", post(handle_control_acl_ip))
        .route("/am/elevate-trusted", post(handle_control_elevate_trusted))
        .route("/am/accounts", post(handle_control_create_account))
        .route("/dns/plan", post(handle_control_dns_plan))
        .route("/dns/sync", post(handle_control_dns_sync))
        .with_state(state);

    Router::new().nest(&prefix, sub)
}

#[derive(Debug, Deserialize)]
struct IndexQuery {
    #[serde(rename = "index-list")]
    index_list: Option<String>,
    package: Option<String>,
    version: Option<String>,
}

/// Enforces IP ACL + signed `IDTID` + optional private `PKG_READ` AuthN→AuthZ on Distribution Plane.
fn guard_distribution_request(
    state: &PackageHostState,
    headers: &HeaderMap,
    peer_ip: Option<&str>,
    method: &str,
    path_and_query: &str,
) -> Result<(), (StatusCode, String)> {
    let mut guard = state.inner.write().expect("host state lock");

    if let Some(ip) = peer_ip {
        if guard.ip_denylist.contains(ip) {
            return Err((StatusCode::FORBIDDEN, format!("IP {ip} is denied")));
        }
        if !guard.ip_allowlist.is_empty() && !guard.ip_allowlist.contains(ip) {
            return Err((
                StatusCode::FORBIDDEN,
                format!("IP {ip} is not in allowlist"),
            ));
        }
    }

    let idtid_header_name = state.config.security.idtid_header.as_str();
    let presented_idtid = headers
        .get(idtid_header_name)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    if let Some(ref idtid) = presented_idtid {
        if guard.denied_idtids.contains(idtid) {
            return Err((StatusCode::FORBIDDEN, "IDTID is revoked".to_string()));
        }
    }

    if state.config.security.require_idtid
        || state.config.security.visibility == HostVisibility::Private
    {
        let idtid = presented_idtid.as_deref().ok_or((
            StatusCode::UNAUTHORIZED,
            format!("missing required {idtid_header_name} header"),
        ))?;
        let ts: u64 = headers
            .get(HEADER_IDTID_TS)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse().ok())
            .ok_or((
                StatusCode::UNAUTHORIZED,
                "missing/invalid IDTID timestamp".to_string(),
            ))?;
        let sig = headers
            .get(HEADER_IDTID_SIG)
            .and_then(|v| v.to_str().ok())
            .ok_or((
                StatusCode::UNAUTHORIZED,
                "missing IDTID signature".to_string(),
            ))?;

        let registered = guard.allowed_machines.get(idtid).cloned().ok_or((
            StatusCode::FORBIDDEN,
            format!("unregistered machine IDTID {idtid}"),
        ))?;

        verify_signed_request(
            &registered,
            idtid,
            ts,
            sig,
            method,
            path_and_query,
            state.config.security.replay_window_ms,
        )
        .map_err(|e| (StatusCode::UNAUTHORIZED, e.to_string()))?;

        if let Some(meta_raw) = headers.get(HEADER_IDTID_META).and_then(|v| v.to_str().ok()) {
            if let Ok(telemetry) = serde_json::from_str::<MachineTelemetry>(meta_raw) {
                if let Some(slot) = guard.allowed_machines.get_mut(idtid) {
                    slot.last_telemetry = Some(telemetry);
                }
            }
        }
    }

    if let Some(token) = extract_bearer(headers) {
        guard
            .am
            .authenticate_and_authorize(token, presented_idtid.as_deref(), Permissions::PKG_READ)
            .map_err(map_am_error)?;
    }

    Ok(())
}

async fn handle_index_query(
    State(state): State<PackageHostState>,
    headers: HeaderMap,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Query(q): Query<IndexQuery>,
) -> Response {
    let path_and_query = if q.index_list.is_some() {
        "/api/rpx/index?index-list=".to_string()
    } else if let (Some(ref p), Some(ref v)) = (&q.package, &q.version) {
        format!("/api/rpx/index?package={p}&version={v}")
    } else {
        "/api/rpx/index".to_string()
    };

    if let Err((status, msg)) = guard_distribution_request(
        &state,
        &headers,
        Some(&addr.ip().to_string()),
        "GET",
        &path_and_query,
    ) {
        return (status, msg).into_response();
    }

    let guard = state.inner.read().expect("host state lock");
    if q.index_list.is_some() {
        let mut packages = BTreeMap::new();
        for (name, versions) in &guard.releases {
            let active: Vec<String> = versions
                .iter()
                .filter(|(_, rec)| !rec.yanked)
                .map(|(v, _)| v.clone())
                .collect();
            if !active.is_empty() {
                packages.insert(name.clone(), active);
            }
        }
        return Json(IndexListSnapshot {
            format: 1,
            revision: format!("rev-{}", guard.revision_counter),
            packages,
        })
        .into_response();
    }

    if let (Some(pkg), Some(ver)) = (q.package, q.version) {
        if let Some(rec) = guard.releases.get(&pkg).and_then(|m| m.get(&ver)) {
            return Json(rec.clone()).into_response();
        }
        return (
            StatusCode::NOT_FOUND,
            format!("package {pkg}@{ver} not found"),
        )
            .into_response();
    }

    (
        StatusCode::BAD_REQUEST,
        "specify ?index-list or ?package=<name>&version=<ver>",
    )
        .into_response()
}

async fn handle_artifact_download(
    State(state): State<PackageHostState>,
    headers: HeaderMap,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    AxumPath(sha256): AxumPath<String>,
) -> Response {
    let path = format!("/api/rpx/artifacts/{sha256}");
    if let Err((status, msg)) =
        guard_distribution_request(&state, &headers, Some(&addr.ip().to_string()), "GET", &path)
    {
        return (status, msg).into_response();
    }

    let key = sha256.trim_end_matches(".rbe.zip").to_ascii_lowercase();
    let bytes = {
        let guard = state.inner.read().expect("host state lock");
        guard.artifacts.get(&key).cloned()
    };

    let Some(data) = bytes else {
        return (StatusCode::NOT_FOUND, "artifact not found").into_response();
    };
    let total = data.len();

    if let Some(range_hdr) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        if let Some(rest) = range_hdr.strip_prefix("bytes=") {
            if let Some((start_str, end_str)) = rest.split_once('-') {
                if let Ok(start) = start_str.parse::<usize>() {
                    let end = if end_str.is_empty() {
                        total.saturating_sub(1)
                    } else {
                        end_str.parse::<usize>().unwrap_or(total.saturating_sub(1))
                    };
                    if start < total && start <= end {
                        let clamped_end = end.min(total - 1);
                        let slice = data[start..=clamped_end].to_vec();
                        let mut resp =
                            (StatusCode::PARTIAL_CONTENT, Bytes::from(slice)).into_response();
                        resp.headers_mut().insert(
                            header::CONTENT_RANGE,
                            HeaderValue::from_str(&format!("bytes {start}-{clamped_end}/{total}"))
                                .expect("valid content-range"),
                        );
                        resp.headers_mut()
                            .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                        return resp;
                    }
                    return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
                }
            }
        }
    }

    let mut resp = (StatusCode::OK, Bytes::from(data)).into_response();
    resp.headers_mut()
        .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    resp
}

async fn handle_sse_events(
    State(state): State<PackageHostState>,
    headers: HeaderMap,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
) -> Response {
    if let Err((status, msg)) = guard_distribution_request(
        &state,
        &headers,
        Some(&addr.ip().to_string()),
        "GET",
        "/api/rpx/events",
    ) {
        return (status, msg).into_response();
    }

    let rx = state.subscribe_sse();
    let stream = BroadcastStream::new(rx).filter_map(|msg| match msg {
        Ok(event) => {
            let json = serde_json::to_string(&event).unwrap_or_default();
            Some(Ok::<Event, Infallible>(Event::default().data(json)))
        }
        Err(_) => None,
    });

    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

// ============================================================================
// Control Gateway Handlers (`port + 1`, `127.0.0.1` by default)
// ============================================================================

fn guard_control_request(
    state: &PackageHostState,
    headers: &HeaderMap,
    required: Permissions,
) -> Result<AuthenticatedPrincipal, (StatusCode, String)> {
    let token = extract_bearer(headers)
        .ok_or((StatusCode::UNAUTHORIZED, "missing Bearer token".to_string()))?;
    let presented_idtid = headers
        .get(state.config.security.idtid_header.as_str())
        .and_then(|v| v.to_str().ok());

    let guard = state.inner.read().expect("host state lock");
    guard
        .am
        .authenticate_and_authorize(token, presented_idtid, required)
        .map_err(map_am_error)
}

async fn handle_control_health(State(state): State<PackageHostState>) -> impl IntoResponse {
    let guard = state.inner.read().expect("host state lock");
    Json(serde_json::json!({
        "ok": true,
        "revision": format!("rev-{}", guard.revision_counter),
        "packages": guard.releases.len(),
        "approvedMachines": guard.allowed_machines.len(),
        "amNamespace": "rbe.sys.pkg-server.am",
        "pkgNamespace": "rbe.sys.pkg-server.pkg_d",
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishRequest {
    package: String,
    version: String,
    /// Hex-encoded `.rbe.zip` payload bytes (server auto-computes SHA-256 & seals immutable pair).
    artifact_hex: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishResponse {
    pub ok: bool,
    pub release: PackageReleaseRecord,
}

async fn handle_control_publish(
    State(state): State<PackageHostState>,
    headers: HeaderMap,
    Json(req): Json<PublishRequest>,
) -> Response {
    if let Err(err) = guard_control_request(&state, &headers, Permissions::PKG_PUBLISH) {
        return err.into_response();
    }

    let Ok(bytes) = hex::decode(&req.artifact_hex) else {
        return (StatusCode::BAD_REQUEST, "invalid artifactHex payload").into_response();
    };
    if bytes.len() as u64 > state.config.storage.max_artifact_bytes {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "artifact exceeds maxArtifactBytes",
        )
            .into_response();
    }

    let release = {
        let mut guard = state.inner.write().expect("host state lock");
        let next_rev = guard.revision_counter + 1;
        let revision = format!("rev-{next_rev}");

        // Persist immutable `<package>.rbe.zip` + signed `<package>.manifest` to `rbe.sys.pkg-server.pkg_d`.
        let manifest = match state.storage.write_immutable_package(
            &req.package,
            &req.version,
            &revision,
            &bytes,
        ) {
            Ok(m) => m,
            Err(StorageError::PackageAlreadyImmutable { package, version }) => {
                return (
                    StatusCode::CONFLICT,
                    format!("package {package}@{version} is immutable and already exists"),
                )
                    .into_response();
            }
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        };

        guard.revision_counter = next_rev;
        let base = state.config.public_base_url.trim_end_matches('/');
        let artifact_url = format!(
            "{base}/api/rpx/artifacts/{}.rbe.zip",
            manifest.artifact_sha256
        );

        let rec = PackageReleaseRecord {
            package: manifest.package,
            version: manifest.version,
            revision: manifest.revision,
            artifact_url,
            artifact_sha256: manifest.artifact_sha256.clone(),
            artifact_size: manifest.artifact_size,
            yanked: false,
        };

        guard.artifacts.insert(manifest.artifact_sha256, bytes);
        guard
            .releases
            .entry(req.package)
            .or_default()
            .insert(req.version, rec.clone());
        rec
    };

    let _ = state.sse_tx.send(RegistrySseEvent::PackagePublished {
        package: release.package.clone(),
        version: release.version.clone(),
        sha256: release.artifact_sha256.clone(),
        revision: release.revision.clone(),
    });

    Json(PublishResponse { ok: true, release }).into_response()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct YankRequest {
    package: String,
    version: String,
}

async fn handle_control_yank(
    State(state): State<PackageHostState>,
    headers: HeaderMap,
    Json(req): Json<YankRequest>,
) -> Response {
    if let Err(err) = guard_control_request(&state, &headers, Permissions::PKG_YANK) {
        return err.into_response();
    }

    let revision = {
        let mut guard = state.inner.write().expect("host state lock");
        let next_rev = guard.revision_counter + 1;
        let Some(rec) = guard
            .releases
            .get_mut(&req.package)
            .and_then(|m| m.get_mut(&req.version))
        else {
            return (StatusCode::NOT_FOUND, "package version not found").into_response();
        };
        let rev_str = format!("rev-{next_rev}");
        if let Err(e) = state
            .storage
            .mark_package_yanked(&req.package, &req.version, &rev_str)
        {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
        rec.yanked = true;
        rec.revision = rev_str.clone();
        guard.revision_counter = next_rev;
        rev_str
    };

    let _ = state.sse_tx.send(RegistrySseEvent::PackageYanked {
        package: req.package,
        version: req.version,
        revision: revision.clone(),
    });

    Json(serde_json::json!({ "ok": true, "revision": revision })).into_response()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MachineAclRequest {
    action: String,
    machine: RegisteredMachine,
}

async fn handle_control_acl_machine(
    State(state): State<PackageHostState>,
    headers: HeaderMap,
    Json(req): Json<MachineAclRequest>,
) -> Response {
    if let Err(err) = guard_control_request(&state, &headers, Permissions::NET_ACL) {
        return err.into_response();
    }
    let mut guard = state.inner.write().expect("host state lock");
    match req.action.as_str() {
        "allow" => {
            guard.denied_idtids.remove(&req.machine.idtid);
            guard
                .allowed_machines
                .insert(req.machine.idtid.clone(), req.machine);
        }
        "deny" => {
            guard.allowed_machines.remove(&req.machine.idtid);
            guard.denied_idtids.insert(req.machine.idtid);
        }
        _ => return (StatusCode::BAD_REQUEST, "action must be 'allow' or 'deny'").into_response(),
    }
    let snap = AclStoreSnapshot {
        allowed_machines: guard.allowed_machines.clone(),
        denied_idtids: guard.denied_idtids.clone(),
        ip_allowlist: guard.ip_allowlist.clone(),
        ip_denylist: guard.ip_denylist.clone(),
    };
    if let Err(e) = state.storage.save_acl_snapshot(&snap) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(serde_json::json!({ "ok": true })).into_response()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IpAclRequest {
    action: String,
    ip: String,
}

async fn handle_control_acl_ip(
    State(state): State<PackageHostState>,
    headers: HeaderMap,
    Json(req): Json<IpAclRequest>,
) -> Response {
    if let Err(err) = guard_control_request(&state, &headers, Permissions::NET_ACL) {
        return err.into_response();
    }
    let mut guard = state.inner.write().expect("host state lock");
    match req.action.as_str() {
        "allow" => {
            guard.ip_denylist.remove(&req.ip);
            guard.ip_allowlist.insert(req.ip);
        }
        "deny" => {
            guard.ip_allowlist.remove(&req.ip);
            guard.ip_denylist.insert(req.ip);
        }
        _ => return (StatusCode::BAD_REQUEST, "action must be 'allow' or 'deny'").into_response(),
    }
    let snap = AclStoreSnapshot {
        allowed_machines: guard.allowed_machines.clone(),
        denied_idtids: guard.denied_idtids.clone(),
        ip_allowlist: guard.ip_allowlist.clone(),
        ip_denylist: guard.ip_denylist.clone(),
    };
    if let Err(e) = state.storage.save_acl_snapshot(&snap) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(serde_json::json!({ "ok": true })).into_response()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ElevateTrustedRequest {
    username: String,
    password: String,
    pinned_idtid: Option<String>,
}

/// Elevates a `RootAdmin` via login credentials into an internal `TRUSTED-USER` session.
async fn handle_control_elevate_trusted(
    State(state): State<PackageHostState>,
    Json(req): Json<ElevateTrustedRequest>,
) -> Response {
    let mut guard = state.inner.write().expect("host state lock");
    let token =
        match guard
            .am
            .login_elevate_trusted_user(&req.username, &req.password, req.pinned_idtid)
        {
            Ok(t) => t,
            Err(e) => return map_am_error(e).into_response(),
        };
    if let Err(e) = state.storage.save_am_snapshot(&guard.am.export_snapshot()) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(serde_json::json!({
        "ok": true,
        "role": "trusted-user",
        "trustedToken": token,
    }))
    .into_response()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateAccountRequest {
    username: String,
    password: String,
    role: RolePreset,
    pinned_idtid: Option<String>,
}

async fn handle_control_create_account(
    State(state): State<PackageHostState>,
    headers: HeaderMap,
    Json(req): Json<CreateAccountRequest>,
) -> Response {
    let principal = match guard_control_request(
        &state,
        &headers,
        Permissions::AM_MANAGE.union(Permissions::TRUSTED_INTERNAL),
    ) {
        Ok(p) => p,
        Err(err) => return err.into_response(),
    };

    let mut guard = state.inner.write().expect("host state lock");
    if let Err(e) = guard.am.create_account(
        &principal,
        &req.username,
        &req.password,
        req.role,
        req.pinned_idtid,
    ) {
        return map_am_error(e).into_response();
    }
    if let Err(e) = state.storage.save_am_snapshot(&guard.am.export_snapshot()) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(serde_json::json!({ "ok": true, "username": req.username })).into_response()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DnsPlanRequest {
    verification_token: String,
}

async fn handle_control_dns_plan(
    State(state): State<PackageHostState>,
    headers: HeaderMap,
    Json(req): Json<DnsPlanRequest>,
) -> Response {
    if let Err(err) = guard_control_request(&state, &headers, Permissions::DNS_MANAGE) {
        return err.into_response();
    }
    let Some(ref domain) = state.config.domain else {
        return (
            StatusCode::BAD_REQUEST,
            "no domain configured in package.host",
        )
            .into_response();
    };
    match build_domain_link_plan(domain, &req.verification_token) {
        Ok(plan) => Json(plan).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Executes live Cloudflare DNS record creation for the configured `package.host` domain.
async fn handle_control_dns_sync(
    State(state): State<PackageHostState>,
    headers: HeaderMap,
    Json(req): Json<DnsPlanRequest>,
) -> Response {
    if let Err(err) = guard_control_request(&state, &headers, Permissions::DNS_MANAGE) {
        return err.into_response();
    }
    let Some(ref domain) = state.config.domain else {
        return (
            StatusCode::BAD_REQUEST,
            "no domain configured in package.host",
        )
            .into_response();
    };
    if domain.dns_provider != DnsProviderKind::Cloudflare {
        return (
            StatusCode::BAD_REQUEST,
            "dnsProvider must be 'cloudflare' for /dns/sync",
        )
            .into_response();
    }
    let Some(ref cf) = domain.cloudflare else {
        return (
            StatusCode::BAD_REQUEST,
            "missing domain.cloudflare configuration",
        )
            .into_response();
    };
    let plan = match build_domain_link_plan(domain, &req.verification_token) {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    let client = CloudflareDnsClient::default();
    for rec in &plan.records {
        if let Err(e) = client.create_dns_record(cf, rec).await {
            return (StatusCode::BAD_GATEWAY, e.to_string()).into_response();
        }
    }
    Json(serde_json::json!({ "ok": true, "syncedRecords": plan.records.len() })).into_response()
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn map_am_error(err: AmError) -> (StatusCode, String) {
    match err {
        AmError::Unauthenticated | AmError::AccountDisabled(_) | AmError::IdtidPinMismatch => {
            (StatusCode::UNAUTHORIZED, err.to_string())
        }
        AmError::Forbidden { .. }
        | AmError::TrustedElevationDenied
        | AmError::CannotCreateTrustedUser => (StatusCode::FORBIDDEN, err.to_string()),
        AmError::AccountAlreadyExists(_) => (StatusCode::CONFLICT, err.to_string()),
        AmError::AccountNotFound(_) => (StatusCode::NOT_FOUND, err.to_string()),
    }
}

/// Generate a one-time high-entropy (192-bit) bootstrap password when neither
/// `RBE_PKG_ROOT_PASS` nor `RBE_ADMIN_PASSWORD` is configured, preventing weak
/// hardcoded default credentials on first boot.
pub fn generate_ephemeral_bootstrap_password() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_config::{HostMode, HostStorageConfig};
    use engine_global_idtid::{IdtidTransportPolicy, SealedMachineIdentity};
    use package_client::{ClientRegistryTarget, PackageClient};
    use rbe_package_downloader::{DownloadPhase, DownloadRequest, PackageDownloader};
    use tokio::net::TcpListener;
    use url::Url;

    #[tokio::test]
    async fn end_to_end_dual_port_immutable_storage_trusted_user_and_download() {
        let dist_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dist_addr = dist_listener.local_addr().unwrap();
        let ctrl_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ctrl_addr = ctrl_listener.local_addr().unwrap();

        let data_dir = std::env::temp_dir().join(format!("rbe_e2e_host_{}", dist_addr.port()));
        let cfg = PackageHostConfig {
            format: 1,
            mode: HostMode::Local,
            bind: "127.0.0.1".to_string(),
            port: dist_addr.port(),
            public_base_url: format!("http://127.0.0.1:{}", dist_addr.port()),
            control_gateway: Default::default(),
            domain: None,
            security: Default::default(),
            storage: HostStorageConfig {
                data_dir: data_dir.clone(),
                max_artifact_bytes: 10 * 1024 * 1024,
            },
        };

        let (state, bootstrap_opt) =
            PackageHostState::open_or_bootstrap(cfg.clone(), "admin", "pw").unwrap();
        let root_token = bootstrap_opt.expect("initial bootstrap token");
        let mut sse_rx = state.subscribe_sse();

        let dist_app = distribution_router(state.clone());
        let ctrl_app = control_gateway_router(state.clone());

        tokio::spawn(async move {
            axum::serve(
                dist_listener,
                dist_app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        tokio::spawn(async move {
            axum::serve(ctrl_listener, ctrl_app).await.unwrap();
        });

        let http = reqwest::Client::new();

        // Base RootAdmin token cannot create accounts before TRUSTED-USER elevation
        let denied = http
            .post(format!(
                "http://127.0.0.1:{}/rbe/control/am/accounts",
                ctrl_addr.port()
            ))
            .bearer_auth(&root_token)
            .json(&serde_json::json!({
                "username": "dev1",
                "password": "pw1",
                "role": "publisher"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);

        // Elevate RootAdmin via login to TRUSTED-USER
        let elev: serde_json::Value = http
            .post(format!(
                "http://127.0.0.1:{}/rbe/control/am/elevate-trusted",
                ctrl_addr.port()
            ))
            .json(&serde_json::json!({ "username": "admin", "password": "pw" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let trusted_token = elev["trustedToken"].as_str().unwrap().to_string();

        // Now AM account creation succeeds and seals to rbe.sys.pkg-server.am
        let created = http
            .post(format!(
                "http://127.0.0.1:{}/rbe/control/am/accounts",
                ctrl_addr.port()
            ))
            .bearer_auth(&trusted_token)
            .json(&serde_json::json!({
                "username": "dev1",
                "password": "pw1",
                "role": "publisher"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::OK);

        // Register machine IDTID
        let machine_id =
            SealedMachineIdentity::generate(Some("e2e-host"), MachineTelemetry::default());
        let acl_resp = http
            .post(format!(
                "http://127.0.0.1:{}/rbe/control/acl/machine",
                ctrl_addr.port()
            ))
            .bearer_auth(&root_token)
            .json(&serde_json::json!({
                "action": "allow",
                "machine": machine_id.to_registered("kate-local")
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(acl_resp.status(), StatusCode::OK);

        // Publish immutable package pair (<pkg>.rbe.zip + <pkg>.manifest) into rbe.sys.pkg-server.pkg_d
        let payload = b"RBE-PACKAGE-BINARY-PAYLOAD-1234567890".to_vec();
        let pub_resp: PublishResponse = http
            .post(format!(
                "http://127.0.0.1:{}/rbe/control/packages/publish",
                ctrl_addr.port()
            ))
            .bearer_auth(&root_token)
            .json(&serde_json::json!({
                "package": "advancenet",
                "version": "1.4.0",
                "artifactHex": hex::encode(&payload)
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(pub_resp.ok);
        assert!(data_dir
            .join("pkg-server/pkg_d/advancenet/1.4.0/advancenet.rbe.zip")
            .exists());
        assert!(data_dir
            .join("pkg-server/pkg_d/advancenet/1.4.0/advancenet.manifest")
            .exists());

        // SSE broadcast fired
        let sse_event = sse_rx.recv().await.unwrap();
        assert!(matches!(
            sse_event,
            RegistrySseEvent::PackagePublished { .. }
        ));

        // Fetch + download via PackageClient & PackageDownloader
        let target = ClientRegistryTarget {
            url: format!("http://127.0.0.1:{}", dist_addr.port()),
            auth_token_env: None,
            allow_insecure_loopback: true,
        };
        let client = PackageClient::new(&target, machine_id.clone()).unwrap();
        let release = client
            .fetch_package_release("advancenet", "1.4.0")
            .await
            .unwrap();

        let cache_dir = std::env::temp_dir().join(format!("rbe_e2e_dl_{}", dist_addr.port()));
        let downloader = PackageDownloader::new(
            cache_dir.clone(),
            machine_id,
            IdtidTransportPolicy {
                allow_insecure_loopback: true,
            },
        )
        .unwrap();

        let mut saw_promoted = false;
        let outcome = downloader
            .download_verified(
                &DownloadRequest {
                    package: release.package,
                    version: release.version,
                    artifact_url: Url::parse(&release.artifact_url).unwrap(),
                    expected_sha256: release.artifact_sha256,
                    expected_size: release.artifact_size,
                    bearer_token: None,
                },
                |frame| {
                    if frame.phase == DownloadPhase::Promoted {
                        saw_promoted = true;
                    }
                },
            )
            .await
            .unwrap();

        assert!(saw_promoted);
        assert_eq!(std::fs::read(&outcome.final_path).unwrap(), payload);
        let _ = std::fs::remove_dir_all(&cache_dir);
        let _ = std::fs::remove_dir_all(&data_dir);
    }
}

#[test]
fn ephemeral_bootstrap_password_is_high_entropy_and_unique() {
    let a = generate_ephemeral_bootstrap_password();
    let b = generate_ephemeral_bootstrap_password();
    assert_eq!(a.len(), 48);
    assert_ne!(a, "change-me");
    assert_ne!(a, b);
}
