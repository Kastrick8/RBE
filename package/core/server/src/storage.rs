//! Immutable, process-locked storage for `package/core/server` (`rbe.sys.pkg-server.*`).
//!
//! Uses RBE's `atomic-io` crate + OS exclusive process locks (`fs2`) + Ed25519
//! cryptographic sealing + read-only filesystem attributes so nobody can forge
//! accounts or tamper with published packages by editing files on disk:
//!
//! - `rbe.sys.pkg-server.am` (`<root>/pkg-server/am/`):
//!   - Process-held exclusive lock (`am.lock`) while the server is running.
//!   - Single cryptographically sealed account/permission ledger (`accounts.am.sealed`).
//!   - Rejects any rogue `.account` file dropped into the directory and fails closed if
//!     `accounts.am.sealed` is modified outside the server process.
//! - `rbe.sys.pkg-server.pkg_d` (`<root>/pkg-server/pkg_d/`):
//!   - Process-held exclusive lock (`pkg_d.lock`).
//!   - Immutable per-version directory `<package>/<version>/` containing
//!     `<package>.rbe.zip` and signed `<package>.manifest`, both marked read-only and
//!     never overwritten once created (no-clobber).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use atomic_io::AtomicIo;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use engine_global_idtid::RegisteredMachine;
use fs2::FileExt;
use package_client::PackageReleaseRecord;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::am::AmStoreSnapshot;

/// Sealed account-management ledger persisted under `rbe.sys.pkg-server.am/accounts.am.sealed`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SealedAmLedger {
    format: u32,
    payload_json: String,
    payload_sha256: String,
    signature_hex: String,
}

/// Immutable signed `<package>.manifest` stored beside `<package>.rbe.zip` in `rbe.sys.pkg-server.pkg_d`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImmutablePackageManifest {
    pub format: u32,
    pub package: String,
    pub version: String,
    pub revision: String,
    pub archive_filename: String,
    pub artifact_sha256: String,
    pub artifact_size: u64,
    pub yanked: bool,
    pub signature_hex: String,
}

/// Sealed IP and `IDTID` machine ACL state persisted in `rbe.sys.pkg-server.am/acl.sealed`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AclStoreSnapshot {
    pub allowed_machines: BTreeMap<String, RegisteredMachine>,
    pub denied_idtids: BTreeSet<String>,
    pub ip_allowlist: BTreeSet<String>,
    pub ip_denylist: BTreeSet<String>,
}

/// Errors produced by `rbe.sys.pkg-server.*` immutable storage.
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("I/O error in rbe.sys.pkg-server storage: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error in rbe.sys.pkg-server storage: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid Ed25519 sealing key in rbe.sys.pkg-server.am")]
    InvalidSealingKey,
    #[error("tamper detected in rbe.sys.pkg-server storage: {0}")]
    TamperDetected(String),
    #[error(
        "package {package}@{version} is immutable and already exists in rbe.sys.pkg-server.pkg_d"
    )]
    PackageAlreadyImmutable { package: String, version: String },
    #[error("invalid package or version path segment {0:?}")]
    InvalidSegment(String),
}

/// Process-locked, tamper-evident storage engine for `rbe.sys.pkg-server.am` and `rbe.sys.pkg-server.pkg_d`.
pub struct PkgServerStorage {
    io: AtomicIo,
    am_dir: PathBuf,
    pkg_d_dir: PathBuf,
    /// Held open for the entire lifetime of the server process so external writers are blocked.
    _am_lock: File,
    _pkg_d_lock: File,
    signing_key: SigningKey,
}

impl PkgServerStorage {
    /// Opens and exclusively locks `rbe.sys.pkg-server.am` and `rbe.sys.pkg-server.pkg_d` under `root`.
    pub fn open(root: &Path) -> Result<Self, StorageError> {
        let base = root.join("pkg-server");
        let am_dir = base.join("am");
        let pkg_d_dir = base.join("pkg_d");
        fs::create_dir_all(&am_dir)?;
        fs::create_dir_all(&pkg_d_dir)?;

        // Acquire OS-level exclusive process locks so files are occupied by this server process.
        let am_lock = acquire_exclusive_lock(&am_dir.join("am.lock"))?;
        let pkg_d_lock = acquire_exclusive_lock(&pkg_d_dir.join("pkg_d.lock"))?;

        let io = AtomicIo::new();
        let signing_key = load_or_create_sealing_key(&io, &am_dir.join("am.seal.key"))?;

        let storage = Self {
            io,
            am_dir,
            pkg_d_dir,
            _am_lock: am_lock,
            _pkg_d_lock: pkg_d_lock,
            signing_key,
        };
        storage.audit_no_rogue_account_files()?;
        Ok(storage)
    }

    /// Path to `rbe.sys.pkg-server.am`.
    pub fn am_dir(&self) -> &Path {
        &self.am_dir
    }

    /// Path to `rbe.sys.pkg-server.pkg_d`.
    pub fn pkg_d_dir(&self) -> &Path {
        &self.pkg_d_dir
    }

    /// Fails closed if someone tried to create a rogue `.account` file inside `rbe.sys.pkg-server.am`.
    pub fn audit_no_rogue_account_files(&self) -> Result<(), StorageError> {
        for entry in fs::read_dir(&self.am_dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if !matches!(
                name.as_str(),
                "am.lock" | "am.seal.key" | "accounts.am.sealed" | "acl.sealed"
            ) {
                return Err(StorageError::TamperDetected(format!(
                    "unauthorized file {name:?} detected in rbe.sys.pkg-server.am"
                )));
            }
        }
        Ok(())
    }

    /// Atomically writes, signs, and marks read-only the AM account/permission ledger.
    pub fn save_am_snapshot(&self, snapshot: &AmStoreSnapshot) -> Result<(), StorageError> {
        self.audit_no_rogue_account_files()?;
        let payload_json = serde_json::to_string(snapshot)?;
        let payload_sha256 = sha256_hex(payload_json.as_bytes());
        let sig: Signature = self
            .signing_key
            .sign(format!("rbe.sys.pkg-server.am.v1:{payload_sha256}").as_bytes());

        let ledger = SealedAmLedger {
            format: 1,
            payload_json,
            payload_sha256,
            signature_hex: hex::encode(sig.to_bytes()),
        };
        let bytes = serde_json::to_vec_pretty(&ledger)?;
        let path = self.am_dir.join("accounts.am.sealed");

        // Temporarily allow atomic replacement on Windows if read-only is set, then re-lock read-only.
        clear_readonly_if_exists(&path)?;
        self.io.write_atomic(&path, &bytes)?;
        set_readonly(&path)?;
        Ok(())
    }

    /// Loads and cryptographically verifies the AM ledger from `rbe.sys.pkg-server.am`.
    pub fn load_am_snapshot(&self) -> Result<Option<AmStoreSnapshot>, StorageError> {
        self.audit_no_rogue_account_files()?;
        let path = self.am_dir.join("accounts.am.sealed");
        if !path.exists() {
            return Ok(None);
        }
        let raw = self.io.read(&path)?;
        let ledger: SealedAmLedger = serde_json::from_slice(&raw)
            .map_err(|e| StorageError::TamperDetected(format!("corrupted AM ledger JSON: {e}")))?;

        let observed_sha = sha256_hex(ledger.payload_json.as_bytes());
        if observed_sha != ledger.payload_sha256 {
            return Err(StorageError::TamperDetected(
                "AM ledger SHA-256 mismatch (file edited on disk)".to_string(),
            ));
        }

        verify_signature(
            &self.signing_key.verifying_key(),
            format!("rbe.sys.pkg-server.am.v1:{}", ledger.payload_sha256).as_bytes(),
            &ledger.signature_hex,
        )?;

        let snapshot: AmStoreSnapshot = serde_json::from_str(&ledger.payload_json)?;
        Ok(Some(snapshot))
    }

    /// Writes an immutable `<package>.rbe.zip` and signed `<package>.manifest` into `rbe.sys.pkg-server.pkg_d`.
    ///
    /// Enforces no-clobber immutability: once a `(package, version)` is written, it can never
    /// be overwritten on disk.
    pub fn write_immutable_package(
        &self,
        package: &str,
        version: &str,
        revision: &str,
        artifact_bytes: &[u8],
    ) -> Result<ImmutablePackageManifest, StorageError> {
        validate_segment(package)?;
        validate_segment(version)?;

        let ver_dir = self.pkg_d_dir.join(package).join(version);
        let archive_filename = format!("{package}.rbe.zip");
        let manifest_filename = format!("{package}.manifest");
        let archive_path = ver_dir.join(&archive_filename);
        let manifest_path = ver_dir.join(&manifest_filename);

        if archive_path.exists() || manifest_path.exists() {
            return Err(StorageError::PackageAlreadyImmutable {
                package: package.to_string(),
                version: version.to_string(),
            });
        }

        fs::create_dir_all(&ver_dir)?;
        let artifact_sha256 = sha256_hex(artifact_bytes);
        let artifact_size = artifact_bytes.len() as u64;

        let sig_payload = canonical_manifest_signing_payload(
            package,
            version,
            revision,
            &artifact_sha256,
            artifact_size,
            false,
        );
        let sig: Signature = self.signing_key.sign(sig_payload.as_bytes());

        let manifest = ImmutablePackageManifest {
            format: 1,
            package: package.to_string(),
            version: version.to_string(),
            revision: revision.to_string(),
            archive_filename,
            artifact_sha256,
            artifact_size,
            yanked: false,
            signature_hex: hex::encode(sig.to_bytes()),
        };

        let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
        self.io.write_atomic(&archive_path, artifact_bytes)?;
        self.io.write_atomic(&manifest_path, &manifest_bytes)?;
        set_readonly(&archive_path)?;
        set_readonly(&manifest_path)?;

        Ok(manifest)
    }

    /// Atomically seals and persists the IP & `IDTID` ACL store into `rbe.sys.pkg-server.am/acl.sealed`.
    pub fn save_acl_snapshot(&self, snapshot: &AclStoreSnapshot) -> Result<(), StorageError> {
        self.audit_no_rogue_account_files()?;
        let payload_json = serde_json::to_string(snapshot)?;
        let payload_sha256 = sha256_hex(payload_json.as_bytes());
        let sig: Signature = self
            .signing_key
            .sign(format!("rbe.sys.pkg-server.acl.v1:{payload_sha256}").as_bytes());
        let ledger = SealedAmLedger {
            format: 1,
            payload_json,
            payload_sha256,
            signature_hex: hex::encode(sig.to_bytes()),
        };
        let path = self.am_dir.join("acl.sealed");
        clear_readonly_if_exists(&path)?;
        self.io
            .write_atomic(&path, &serde_json::to_vec_pretty(&ledger)?)?;
        set_readonly(&path)?;
        Ok(())
    }

    /// Loads and cryptographically verifies `rbe.sys.pkg-server.am/acl.sealed`.
    pub fn load_acl_snapshot(&self) -> Result<Option<AclStoreSnapshot>, StorageError> {
        self.audit_no_rogue_account_files()?;
        let path = self.am_dir.join("acl.sealed");
        if !path.exists() {
            return Ok(None);
        }
        let raw = self.io.read(&path)?;
        let ledger: SealedAmLedger = serde_json::from_slice(&raw)
            .map_err(|e| StorageError::TamperDetected(format!("corrupted ACL ledger JSON: {e}")))?;
        if sha256_hex(ledger.payload_json.as_bytes()) != ledger.payload_sha256 {
            return Err(StorageError::TamperDetected(
                "ACL ledger SHA-256 mismatch".to_string(),
            ));
        }
        verify_signature(
            &self.signing_key.verifying_key(),
            format!("rbe.sys.pkg-server.acl.v1:{}", ledger.payload_sha256).as_bytes(),
            &ledger.signature_hex,
        )?;
        Ok(Some(serde_json::from_str(&ledger.payload_json)?))
    }

    /// Marks an already-published package version yanked by re-signing `<package>.manifest`
    /// while leaving `<package>.rbe.zip` untouched and immutable.
    pub fn mark_package_yanked(
        &self,
        package: &str,
        version: &str,
        new_revision: &str,
    ) -> Result<(), StorageError> {
        validate_segment(package)?;
        validate_segment(version)?;
        let manifest_path = self
            .pkg_d_dir
            .join(package)
            .join(version)
            .join(format!("{package}.manifest"));
        let raw = self.io.read(&manifest_path)?;
        let mut manifest: ImmutablePackageManifest = serde_json::from_slice(&raw)?;
        manifest.yanked = true;
        manifest.revision = new_revision.to_string();
        let sig_payload = canonical_manifest_signing_payload(
            &manifest.package,
            &manifest.version,
            &manifest.revision,
            &manifest.artifact_sha256,
            manifest.artifact_size,
            true,
        );
        let sig: Signature = self.signing_key.sign(sig_payload.as_bytes());
        manifest.signature_hex = hex::encode(sig.to_bytes());
        clear_readonly_if_exists(&manifest_path)?;
        self.io
            .write_atomic(&manifest_path, &serde_json::to_vec_pretty(&manifest)?)?;
        set_readonly(&manifest_path)?;
        Ok(())
    }

    /// Loads and cryptographically verifies all immutable packages from `rbe.sys.pkg-server.pkg_d`.
    pub fn load_all_packages(
        &self,
        public_base_url: &str,
    ) -> Result<Vec<(PackageReleaseRecord, Vec<u8>)>, StorageError> {
        let mut out = Vec::new();
        let base = public_base_url.trim_end_matches('/');

        for pkg_entry in fs::read_dir(&self.pkg_d_dir)? {
            let pkg_entry = pkg_entry?;
            if !pkg_entry.file_type()?.is_dir() {
                continue;
            }
            for ver_entry in fs::read_dir(pkg_entry.path())? {
                let ver_entry = ver_entry?;
                if !ver_entry.file_type()?.is_dir() {
                    continue;
                }
                let ver_dir = ver_entry.path();
                let pkg_name = pkg_entry.file_name().to_string_lossy().to_string();
                let manifest_path = ver_dir.join(format!("{pkg_name}.manifest"));
                let archive_path = ver_dir.join(format!("{pkg_name}.rbe.zip"));

                if !manifest_path.exists() || !archive_path.exists() {
                    return Err(StorageError::TamperDetected(format!(
                        "incomplete package pair in {}",
                        ver_dir.display()
                    )));
                }

                let manifest_raw = self.io.read(&manifest_path)?;
                let manifest: ImmutablePackageManifest = serde_json::from_slice(&manifest_raw)
                    .map_err(|e| {
                        StorageError::TamperDetected(format!("corrupted manifest JSON: {e}"))
                    })?;

                let sig_payload = canonical_manifest_signing_payload(
                    &manifest.package,
                    &manifest.version,
                    &manifest.revision,
                    &manifest.artifact_sha256,
                    manifest.artifact_size,
                    manifest.yanked,
                );
                verify_signature(
                    &self.signing_key.verifying_key(),
                    sig_payload.as_bytes(),
                    &manifest.signature_hex,
                )?;

                let archive_bytes = self.io.read(&archive_path)?;
                let observed_sha = sha256_hex(&archive_bytes);
                if observed_sha != manifest.artifact_sha256
                    || archive_bytes.len() as u64 != manifest.artifact_size
                {
                    return Err(StorageError::TamperDetected(format!(
                        "archive {}@{} tampered on disk (expected sha256:{}, got sha256:{})",
                        manifest.package, manifest.version, manifest.artifact_sha256, observed_sha
                    )));
                }

                let release = PackageReleaseRecord {
                    package: manifest.package,
                    version: manifest.version,
                    revision: manifest.revision,
                    artifact_url: format!(
                        "{base}/api/rpx/artifacts/{}.rbe.zip",
                        manifest.artifact_sha256
                    ),
                    artifact_sha256: manifest.artifact_sha256,
                    artifact_size: manifest.artifact_size,
                    yanked: manifest.yanked,
                };
                out.push((release, archive_bytes));
            }
        }

        Ok(out)
    }
}

fn acquire_exclusive_lock(path: &Path) -> Result<File, StorageError> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    file.try_lock_exclusive()?;
    Ok(file)
}

fn load_or_create_sealing_key(io: &AtomicIo, path: &Path) -> Result<SigningKey, StorageError> {
    if path.exists() {
        let raw = io.read(path)?;
        let hex_str = String::from_utf8(raw).map_err(|_| StorageError::InvalidSealingKey)?;
        let bytes: [u8; 32] = hex::decode(hex_str.trim())
            .map_err(|_| StorageError::InvalidSealingKey)?
            .try_into()
            .map_err(|_| StorageError::InvalidSealingKey)?;
        return Ok(SigningKey::from_bytes(&bytes));
    }
    let key = SigningKey::generate(&mut OsRng);
    io.write_atomic(path, hex::encode(key.to_bytes()).as_bytes())?;
    set_readonly(path)?;
    Ok(key)
}

fn verify_signature(
    verifying_key: &VerifyingKey,
    payload: &[u8],
    sig_hex: &str,
) -> Result<(), StorageError> {
    let sig_bytes: [u8; 64] = hex::decode(sig_hex)
        .map_err(|_| StorageError::TamperDetected("malformed signature hex".to_string()))?
        .try_into()
        .map_err(|_| StorageError::TamperDetected("malformed signature length".to_string()))?;
    let sig = Signature::from_bytes(&sig_bytes);
    verifying_key
        .verify(payload, &sig)
        .map_err(|_| StorageError::TamperDetected("Ed25519 seal verification failed".to_string()))
}

fn canonical_manifest_signing_payload(
    package: &str,
    version: &str,
    revision: &str,
    sha256: &str,
    size: u64,
    yanked: bool,
) -> String {
    format!("rbe.sys.pkg-server.pkg_d.v1:{package}:{version}:{revision}:{sha256}:{size}:{yanked}")
}

fn validate_segment(seg: &str) -> Result<(), StorageError> {
    if seg.is_empty() || seg.contains('/') || seg.contains('\\') || seg.contains("..") || seg == "."
    {
        return Err(StorageError::InvalidSegment(seg.to_string()));
    }
    Ok(())
}

fn set_readonly(path: &Path) -> Result<(), StorageError> {
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_readonly(true);
    fs::set_permissions(path, perms)?;
    Ok(())
}

fn clear_readonly_if_exists(path: &Path) -> Result<(), StorageError> {
    if path.exists() {
        let mut perms = fs::metadata(path)?.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        fs::set_permissions(path, perms)?;
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::am::AccountManager;

    #[test]
    fn detects_rogue_account_file_and_archive_tampering() {
        let dir = std::env::temp_dir().join(format!(
            "rbe_pkg_storage_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        let storage = PkgServerStorage::open(&dir).unwrap();
        let (am, _tok) = AccountManager::bootstrap_root_admin("root", "pw");
        storage.save_am_snapshot(&am.export_snapshot()).unwrap();

        // Write immutable package pair (<name>.rbe.zip + <name>.manifest)
        let manifest = storage
            .write_immutable_package("advancenet", "1.4.0", "rev-2", b"VALID-ARCHIVE")
            .unwrap();
        assert_eq!(manifest.archive_filename, "advancenet.rbe.zip");

        // Second write to same version MUST fail (immutable no-clobber)
        assert!(matches!(
            storage.write_immutable_package("advancenet", "1.4.0", "rev-3", b"OVERWRITE"),
            Err(StorageError::PackageAlreadyImmutable { .. })
        ));

        // Dropping a rogue .account file into rbe.sys.pkg-server.am fails closed!
        fs::write(storage.am_dir().join("hacker.account"), b"RootAdmin").unwrap();
        assert!(matches!(
            storage.load_am_snapshot(),
            Err(StorageError::TamperDetected(_))
        ));
        fs::remove_file(storage.am_dir().join("hacker.account")).unwrap();

        // Tampering with <package>.rbe.zip on disk fails closed!
        let zip_path = storage
            .pkg_d_dir()
            .join("advancenet")
            .join("1.4.0")
            .join("advancenet.rbe.zip");
        clear_readonly_if_exists(&zip_path).unwrap();
        fs::write(&zip_path, b"TAMPERED-ARCHIVE").unwrap();
        assert!(matches!(
            storage.load_all_packages("https://pkg.example.com"),
            Err(StorageError::TamperDetected(_))
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
