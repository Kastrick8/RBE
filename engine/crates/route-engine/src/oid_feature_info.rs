//! Replaceable OID cache telemetry sidecar.
//!
//! The index remains authoritative. This file is an atomically written
//! observation snapshot and can always be rebuilt from the current cache.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use atomic_io::AtomicIo;
use serde::{Deserialize, Serialize};

use crate::service_oid::{
    OidCache, OidIndex, OID_PACKAGE_END, OID_PACKAGE_START, OID_RBE_CORE_END, OID_RBE_CORE_START,
    OID_RBE_RESERVED_END, OID_RBE_RESERVED_START, OID_REL_END, OID_REL_START,
};

pub const OID_FEATURE_INFO_SCHEMA_VERSION: u16 = 1;
pub const OID_FEATURE_INFO_FILE: &str = "feature.info";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OidFeatureTarget {
    pub os: String,
    pub arch: String,
    pub abi: String,
    pub pointer_width: u8,
    pub little_endian: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OidClassCapacity {
    pub total: u64,
    pub allocated: u64,
    pub free: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OidCacheUsage {
    pub index_bytes: u64,
    pub record_bytes: u64,
    pub materialized_records: u64,
    pub unreadable_records: u64,
    pub records_by_kind: BTreeMap<String, u64>,
    /// None until the Service artifact store exposes a stable accounting API.
    pub assembled_service_artifact_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OidFeatureInfo {
    pub schema_version: u16,
    pub oid_index_format_version: u16,
    pub oid_native_abi_version: u16,
    pub oid_width_bits: u8,
    pub oid_compiler_abi: String,
    pub index_generation: u64,
    pub index_generation_high_water: u64,
    pub target: OidFeatureTarget,
    pub writer_version: String,
    /// UTC Unix epoch milliseconds; monotonic clocks are intentionally not persisted.
    pub last_observed_at_unix_ms: u64,
    pub fixed_slot_classes: BTreeMap<String, u64>,
    pub package_oids: OidClassCapacity,
    pub linked_rel_oids: OidClassCapacity,
    /// These are unavailable until the Runtime Image/worker lease registry is exposed.
    pub active_runtime_image_pins: Option<u64>,
    pub active_native_service_worker_leases: Option<u64>,
    /// Current materialized record inventory, not a cumulative event counter.
    pub cache_usage: OidCacheUsage,
    pub records_updated_since_epoch: Option<u64>,
    pub records_retired_since_epoch: Option<u64>,
    pub records_reclaimed_since_epoch: Option<u64>,
    pub last_allocation_at_unix_ms: Option<u64>,
    pub last_cache_rebuild_at_unix_ms: Option<u64>,
}

impl OidFeatureInfo {
    pub fn matches_index(&self, index: &OidIndex) -> bool {
        self.schema_version == OID_FEATURE_INFO_SCHEMA_VERSION
            && self.oid_index_format_version == index.format_version
            && self.oid_native_abi_version == index.native_abi_version
            && self.oid_compiler_abi == index.compiler_abi
            && self.index_generation == index.generation
            && self.target.os == index.target.os
            && self.target.arch == index.target.arch
            && self.target.abi == index.target.abi
            && self.target.pointer_width == index.target.pointer_width
            && self.target.little_endian == index.target.little_endian
    }
}

#[derive(Debug)]
pub enum OidFeatureInfoError {
    Io(std::io::Error),
    Json(serde_json::Error),
}

impl fmt::Display for OidFeatureInfoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "OID feature.info I/O failed: {error}"),
            Self::Json(error) => write!(formatter, "OID feature.info JSON failed: {error}"),
        }
    }
}

impl std::error::Error for OidFeatureInfoError {}

impl From<std::io::Error> for OidFeatureInfoError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for OidFeatureInfoError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

pub fn read_feature_info(cache: &OidCache) -> Result<OidFeatureInfo, OidFeatureInfoError> {
    let bytes = fs::read(cache.root().join(OID_FEATURE_INFO_FILE))?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Write a best-effort observation snapshot. Callers must treat failure as a
/// telemetry failure only; a committed OID index must never be rolled back.
pub fn write_feature_info(cache: &OidCache) -> Result<OidFeatureInfo, OidFeatureInfoError> {
    let index = cache.index();
    let mut records_by_kind = BTreeMap::new();
    let mut materialized_records = 0u64;
    let mut unreadable_records = 0u64;
    let mut record_bytes = 0u64;
    for entry in fs::read_dir(cache.root())? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Ok(oid) = name.parse::<u16>() else {
            continue;
        };
        record_bytes = record_bytes.saturating_add(entry.metadata()?.len());
        let record = match cache.read_record(oid) {
            Ok(record) => record,
            Err(_) => {
                unreadable_records = unreadable_records.saturating_add(1);
                continue;
            }
        };
        materialized_records = materialized_records.saturating_add(1);
        *records_by_kind
            .entry(format!("{:?}", record.kind))
            .or_insert(0) += 1;
    }

    let allocated_package = index
        .packages
        .values()
        .flat_map(|owner| owner.owned_oids.iter().copied())
        .collect::<std::collections::BTreeSet<_>>()
        .len() as u64;
    let allocated_rel = index
        .rel_bindings
        .values()
        .copied()
        .collect::<std::collections::BTreeSet<_>>()
        .len() as u64;
    let package_total = u64::from(OID_PACKAGE_END - OID_PACKAGE_START) + 1;
    let rel_total = u64::from(OID_REL_END - OID_REL_START) + 1;
    let target = OidFeatureTarget {
        os: index.target.os.clone(),
        arch: index.target.arch.clone(),
        abi: index.target.abi.clone(),
        pointer_width: index.target.pointer_width,
        little_endian: index.target.little_endian,
    };
    let observed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64;
    let snapshot = OidFeatureInfo {
        schema_version: OID_FEATURE_INFO_SCHEMA_VERSION,
        oid_index_format_version: index.format_version,
        oid_native_abi_version: index.native_abi_version,
        oid_width_bits: u16::BITS as u8,
        oid_compiler_abi: index.compiler_abi.clone(),
        index_generation: index.generation,
        index_generation_high_water: index.generation,
        target,
        writer_version: env!("CARGO_PKG_VERSION").to_string(),
        last_observed_at_unix_ms: observed,
        fixed_slot_classes: BTreeMap::from([
            ("Done".into(), 1),
            (
                "RbeCore".into(),
                u64::from(OID_RBE_CORE_END - OID_RBE_CORE_START) + 1,
            ),
            (
                "RbeReserved".into(),
                u64::from(OID_RBE_RESERVED_END - OID_RBE_RESERVED_START) + 1,
            ),
            ("EndPackage".into(), 1),
        ]),
        package_oids: OidClassCapacity {
            total: package_total,
            allocated: allocated_package,
            free: package_total.saturating_sub(allocated_package),
        },
        linked_rel_oids: OidClassCapacity {
            total: rel_total,
            allocated: allocated_rel,
            free: rel_total.saturating_sub(allocated_rel),
        },
        active_runtime_image_pins: None,
        active_native_service_worker_leases: None,
        cache_usage: OidCacheUsage {
            index_bytes: fs::metadata(cache.root().join("index"))
                .map(|metadata| metadata.len())
                .unwrap_or(0),
            record_bytes,
            materialized_records,
            unreadable_records,
            records_by_kind,
            assembled_service_artifact_bytes: None,
        },
        records_updated_since_epoch: None,
        records_retired_since_epoch: None,
        records_reclaimed_since_epoch: None,
        last_allocation_at_unix_ms: None,
        last_cache_rebuild_at_unix_ms: None,
    };
    let bytes = serde_json::to_vec_pretty(&snapshot)?;
    AtomicIo::new().write_atomic(
        &PathBuf::from(cache.root()).join(OID_FEATURE_INFO_FILE),
        &bytes,
    )?;
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service_oid::OidCache;

    #[test]
    fn feature_info_is_atomic_rebuildable_and_generation_bound() {
        let root = std::env::temp_dir().join(format!(
            "rbe-oid-feature-info-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut cache = OidCache::open_or_rebuild(&root).unwrap();
        assert!(cache.root().join(OID_FEATURE_INFO_FILE).is_file());
        let snapshot = write_feature_info(&cache).unwrap();
        assert_eq!(snapshot.oid_width_bits, 16);
        assert_eq!(snapshot.package_oids.total, 10_371);
        assert_eq!(snapshot.fixed_slot_classes["RbeCore"], 5_026);
        assert_eq!(snapshot.fixed_slot_classes["RbeReserved"], 15_059);
        assert_eq!(snapshot.cache_usage.unreadable_records, 0);
        assert!(snapshot.matches_index(cache.index()));
        assert_eq!(read_feature_info(&cache).unwrap(), snapshot);

        fs::write(cache.root().join("65000"), b"broken").unwrap();
        let with_corrupt_record = write_feature_info(&cache).unwrap();
        assert_eq!(with_corrupt_record.cache_usage.unreadable_records, 1);
        assert_eq!(with_corrupt_record.cache_usage.record_bytes, 6);

        cache
            .index_mut()
            .assign_rel_binding("feature_info_test_symbol")
            .unwrap();
        cache.persist_index().unwrap();
        assert!(!snapshot.matches_index(cache.index()));
        let automatically_refreshed = read_feature_info(&cache).unwrap();
        assert!(automatically_refreshed.matches_index(cache.index()));
        let refreshed = write_feature_info(&cache).unwrap();
        assert!(refreshed.matches_index(cache.index()));
        assert_eq!(refreshed.linked_rel_oids.allocated, 1);
        let _ = fs::remove_dir_all(root);
    }
}
