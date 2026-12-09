//! Strict validation for CTI sections whose payloads are consumed by the
//! Controller or used to bind a Task to its immutable compiler identity.

use std::collections::BTreeSet;

use container_ipc::{CtiSectionKind, CTI_MAX_ARENA_BYTES};

use crate::LoadedTaskImage;

const VERSION: u16 = 1;
const MAX_ITEMS: usize = 65_536;
const MAX_TEXT: usize = 8_192;
const MAX_SOURCE: usize = 512;

pub fn validate_compiler_sections(task: &LoadedTaskImage) -> Result<(), String> {
    let image = task.image();
    validate_header(
        image.header.flags,
        image.header.task_oid,
        image.header.target_id,
    )?;

    validate_oid_table(
        section(&image.sections, CtiSectionKind::OidTable)?,
        task.task_oid(),
    )?;
    let resource_arena_limit =
        let resource_arena_limit =
        validate_resource_policy(section(&image.sections, CtiSectionKind::ResourcePolicy)?)?;
    let (slot_arena_limit, _) = crate::CompiledTaskGraph::slot_layout_limits(task)?;
    if resource_arena_limit > slot_arena_limit {
        return Err("CTI RESOURCE_POLICY arena limit exceeds SLOT_LAYOUT capacity".into());
    }
    let (slot_arena_limit, _) = crate::CompiledTaskGraph::slot_layout_limits(task)?;
    if resource_arena_limit != slot_arena_limit {
        return Err("CTI RESOURCE_POLICY arena limit does not match SLOT_LAYOUT".into());
    }
    validate_dependencies(section(&image.sections, CtiSectionKind::Dependencies)?)?;
    validate_checksums(section(&image.sections, CtiSectionKind::Checksums)?, task)?;
    if let Some(debug) = image
        .sections
        .iter()
        .find(|item| item.kind == CtiSectionKind::DebugNames.code())
    {
        validate_debug_names(&debug.data)?;
    }
    Ok(())
}

fn validate_header(flags: u32, task_oid: u16, target_id: u32) -> Result<(), String> {
    if flags != 0 {
        return Err("CTI v1 header contains unsupported flags".into());
    }
    if task_oid == 0 {
        return Err("CTI TaskOID uses the reserved zero OID".into());
    }
    let expected_target = current_target_id();
    if target_id != expected_target {
        return Err(format!(
            "CTI target identity {target_id:#010x} does not match this runtime {expected_target:#010x}"
        ));
    }
    Ok(())
}

pub(crate) fn current_target_id() -> u32 {
    let abi = if cfg!(target_env = "msvc") {
        "msvc"
    } else if cfg!(target_env = "gnu") {
        "gnu"
    } else if cfg!(target_env = "musl") {
        "musl"
    } else if cfg!(target_env = "sgx") {
        "sgx"
    } else {
        "native"
    };
    let label = format!(
        "{}-{}-{}-{}{}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        abi,
        std::mem::size_of::<usize>() * 8,
        if cfg!(target_endian = "little") {
            "le"
        } else {
            "be"
        }
    );
    let digest = container_ipc::cti_sha256(label.as_bytes());
    u32::from_be_bytes(
        digest[..4]
            .try_into()
            .expect("SHA-256 prefix is four bytes"),
    )
}

fn section(sections: &[container_ipc::CtiSection], kind: CtiSectionKind) -> Result<&[u8], String> {
    sections
        .iter()
        .find(|item| item.kind == kind.code())
        .map(|item| item.data.as_slice())
        .ok_or_else(|| format!("CTI has no required {} section", kind.code()))
}

fn validate_oid_table(bytes: &[u8], task_oid: u16) -> Result<(), String> {
    let mut reader = Reader::new(bytes, "OID_TABLE");
    if reader.u16()? != VERSION {
        return Err("unsupported OID_TABLE ABI".into());
    }
    let declared_task = reader.u16()?;
    if declared_task != task_oid {
        return Err("OID_TABLE TaskOID does not match CTI header".into());
    }
    let count = reader.u16()? as usize;
    if reader.u16()? != 0 {
        return Err("OID_TABLE reserved field is non-zero".into());
    }
    if count > MAX_ITEMS {
        return Err("OID_TABLE dependency count exceeds limit".into());
    }
    let mut previous = 0u16;
    for _ in 0..count {
        let oid = reader.u16()?;
        if oid == 0 || oid == task_oid || oid <= previous {
            return Err(
                "OID_TABLE OIDs must be non-zero, unique, ordered, and exclude the owning Task"
                    .into(),
            );
        }
        previous = oid;
    }
    reader.finish()
}

pub(crate) fn resource_policy_arena_limit(
    task: &LoadedTaskImage,
) -> Result<Option<usize>, String> {
    let image = task.image();
    let Some(section) = image
        .sections
        .iter()
        .find(|section| section.kind == CtiSectionKind::ResourcePolicy.code())
    else {
        return Ok(None);
    };
    validate_resource_policy(&section.data).map(Some)
}

fn validate_resource_policy(bytes: &[u8]) -> Result<usize, String> {
    let mut reader = Reader::new(bytes, "RESOURCE_POLICY");
    if reader.u16()? != VERSION || reader.u16()? != 0 {
        return Err("unsupported RESOURCE_POLICY ABI or reserved field".into());
    }
    let arena = reader.u32()? as usize;
    let flags = reader.u32()?;
    let reserved = reader.u64()?;
    if arena == 0 || arena > CTI_MAX_ARENA_BYTES || flags != 0 || reserved != 0 {
        return Err(
            "RESOURCE_POLICY contains unsupported limits or non-zero reserved fields".into(),
        );
    }
    reader.finish()?;
    Ok(arena)
}

fn validate_dependencies(bytes: &[u8]) -> Result<(), String> {
    let mut reader = Reader::new(bytes, "DEPENDENCIES");
    if reader.u16()? != VERSION || reader.u16()? != 0 {
        return Err("unsupported DEPENDENCIES ABI or reserved field".into());
    }
    let symbol_count = reader.count()?;
    let mut previous_symbol: Option<(String, String)> = None;
    let mut symbols = BTreeSet::new();
    for _ in 0..symbol_count {
        let source = reader.string(MAX_SOURCE, "symbol source")?;
        let name = reader.string(MAX_TEXT, "symbol name")?;
        validate_identity(&source, "symbol source")?;
        validate_identity(&name, "symbol name")?;
        let key = (source.clone(), name.clone());
        if previous_symbol
            .as_ref()
            .is_some_and(|previous| previous >= &key)
            || !symbols.insert(key.clone())
        {
            return Err("DEPENDENCIES symbols are duplicated or not canonically ordered".into());
        }
        previous_symbol = Some(key);
        reader.take(32)?;
    }
    let source_count = reader.count()?;
    let mut previous_source: Option<String> = None;
    let mut sources = BTreeSet::new();
    for _ in 0..source_count {
        let source = reader.string(MAX_SOURCE, "source identity")?;
        validate_identity(&source, "source identity")?;
        if previous_source
            .as_ref()
            .is_some_and(|previous| previous >= &source)
            || !sources.insert(source.clone())
        {
            return Err("DEPENDENCIES sources are duplicated or not canonically ordered".into());
        }
        previous_source = Some(source);
        reader.take(32)?;
    }
    reader.finish()
}

fn validate_checksums(bytes: &[u8], task: &LoadedTaskImage) -> Result<(), String> {
    let mut reader = Reader::new(bytes, "CHECKSUMS");
    if reader.u16()? != VERSION {
        return Err("unsupported CHECKSUMS ABI".into());
    }
    let compiler_abi = reader.u16()?;
    if compiler_abi != crate::CTI_COMPILER_ABI_VERSION {
        return Err(format!(
            "CHECKSUMS compiler ABI {compiler_abi} does not match runtime ABI {}",
            crate::CTI_COMPILER_ABI_VERSION
        ));
    }
    let runtime = reader.take(32)?;
    let semantic = reader.take(32)?;
    let artifact = reader.take(32)?;
    reader.finish()?;
    if runtime != task.runtime_image_sha256().as_slice()
        || semantic != task.task_semantic_sha256().as_slice()
    {
        return Err(
            "CHECKSUMS RuntimeImage or Task semantic identity does not match CTI header".into(),
        );
    }
    let code = crate::CompiledTaskGraph::embedded_wasm(task)?;
    match code {
        Some(bytes) if container_ipc::cti_sha256(&bytes).as_slice() == artifact => Ok(()),
        None if artifact.iter().all(|byte| *byte == 0) => Ok(()),
        _ => Err("CHECKSUMS artifact digest does not match CODE payload".into()),
    }
}

fn validate_debug_names(bytes: &[u8]) -> Result<(), String> {
    let mut reader = Reader::new(bytes, "DEBUG_NAMES");
    if reader.u16()? != VERSION || reader.u16()? != 0 {
        return Err("unsupported DEBUG_NAMES ABI or reserved field".into());
    }
    for label in [
        "canonical Task ID",
        "display name",
        "root SourceId",
        "root symbol source",
        "root symbol name",
    ] {
        let value = reader.string(MAX_TEXT, label)?;
        validate_identity(&value, label)?;
    }
    reader.finish()
}

fn validate_identity(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
        Err(format!("CTI {label} is empty or invalid"))
    } else {
        Ok(())
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
    label: &'static str,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8], label: &'static str) -> Self {
        Self {
            bytes,
            offset: 0,
            label,
        }
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], String> {
        let end = self
            .offset
            .checked_add(length)
            .ok_or_else(|| format!("{} length overflow", self.label))?;
        let value = self
            .bytes
            .get(self.offset..end)
            .ok_or_else(|| format!("{} section is truncated", self.label))?;
        self.offset = end;
        Ok(value)
    }

    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().map_err(
            |_| format!("{} u16 decode failed", self.label),
        )?))
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().map_err(
            |_| format!("{} u32 decode failed", self.label),
        )?))
    }

    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().map_err(
            |_| format!("{} u64 decode failed", self.label),
        )?))
    }

    fn count(&mut self) -> Result<usize, String> {
        let count = self.u32()? as usize;
        if count > MAX_ITEMS {
            return Err(format!("{} item count exceeds limit", self.label));
        }
        Ok(count)
    }

    fn string(&mut self, maximum: usize, label: &str) -> Result<String, String> {
        let length = self.u32()? as usize;
        if length > maximum {
            return Err(format!("{} {} exceeds {maximum} bytes", self.label, label));
        }
        std::str::from_utf8(self.take(length)?)
            .map(str::to_owned)
            .map_err(|_| format!("{} {} is not UTF-8", self.label, label))
    }

    fn finish(&self) -> Result<(), String> {
        if self.offset == self.bytes.len() {
            Ok(())
        } else {
            Err(format!("{} section contains trailing bytes", self.label))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oid_table(task: u16, oids: &[u16]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&VERSION.to_be_bytes());
        out.extend_from_slice(&task.to_be_bytes());
        out.extend_from_slice(&(oids.len() as u16).to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        for oid in oids {
            out.extend_from_slice(&oid.to_be_bytes());
        }
        out
    }

    #[test]
    fn oid_table_requires_sorted_unique_nonzero_dependencies() {
        assert!(validate_oid_table(&oid_table(31_844, &[1, 2, 30_456]), 31_844).is_ok());
        assert!(validate_oid_table(&oid_table(31_844, &[2, 1]), 31_844).is_err());
        assert!(validate_oid_table(&oid_table(31_844, &[1, 1]), 31_844).is_err());
        assert!(validate_oid_table(&oid_table(31_844, &[0]), 31_844).is_err());
        assert!(validate_oid_table(&oid_table(31_844, &[31_844]), 31_844).is_err());
    }

    #[test]
    fn resource_policy_rejects_unimplemented_limits() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&VERSION.to_be_bytes());
        bytes.extend_from_slice(&0u16.to_be_bytes());
        bytes.extend_from_slice(&(container_ipc::CTI_MAX_ARENA_BYTES as u32 + 1).to_be_bytes());
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes.extend_from_slice(&0u64.to_be_bytes());
        assert!(validate_resource_policy(&bytes).is_err());
    }

    #[test]
    fn dependencies_reject_duplicate_and_trailing_data() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&VERSION.to_be_bytes());
        bytes.extend_from_slice(&0u16.to_be_bytes());
        bytes.extend_from_slice(&1u32.to_be_bytes());
        for value in ["module:auth", "verify"] {
            bytes.extend_from_slice(&(value.len() as u32).to_be_bytes());
            bytes.extend_from_slice(value.as_bytes());
        }
        bytes.extend_from_slice(&[7; 32]);
        bytes.extend_from_slice(&0u32.to_be_bytes());
        assert!(validate_dependencies(&bytes).is_ok());

        let mut duplicate = Vec::new();
        duplicate.extend_from_slice(&VERSION.to_be_bytes());
        duplicate.extend_from_slice(&0u16.to_be_bytes());
        duplicate.extend_from_slice(&2u32.to_be_bytes());
        for _ in 0..2 {
            for value in ["module:auth", "verify"] {
                duplicate.extend_from_slice(&(value.len() as u32).to_be_bytes());
                duplicate.extend_from_slice(value.as_bytes());
            }
            duplicate.extend_from_slice(&[7; 32]);
        }
        duplicate.extend_from_slice(&0u32.to_be_bytes());
        assert!(validate_dependencies(&duplicate).is_err());

        bytes.push(0);
        assert!(validate_dependencies(&bytes).is_err());
    }
}
