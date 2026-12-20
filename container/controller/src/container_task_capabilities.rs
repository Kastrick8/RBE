//! Validated, immutable CTI capability declarations.
//!
//! A compiled capability slot is only a declaration of the identity RELC
//! resolved. It is never authority: the active Runtime Image, SourceId,
//! Environment generation, and Controller capability broker remain decisive.

use std::collections::BTreeSet;

use container_ipc::{CtiNodeKind, CtiSectionKind};

use crate::LoadedTaskImage;

const CTI_PAYLOAD_VERSION: u16 = 1;
const MAX_CAPABILITY_TEXT_BYTES: usize = 8_192;
const MAX_CAPABILITY_SOURCE_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum CompiledCapabilityKind {
    PublicHttp = 1,
    Storage = 2,
    Video = 3,
    Service = 4,
}

impl CompiledCapabilityKind {
    fn from_code(code: u16) -> Result<Self, String> {
        match code {
            1 => Ok(Self::PublicHttp),
            2 => Ok(Self::Storage),
            3 => Ok(Self::Video),
            4 => Ok(Self::Service),
            other => Err(format!("unsupported CTI capability kind {other}")),
        }
    }

    const fn node_kind(self) -> CtiNodeKind {
        match self {
            Self::Service => CtiNodeKind::ServiceCall,
            Self::PublicHttp | Self::Storage | Self::Video => CtiNodeKind::CapabilityCall,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledCapabilitySlot {
    pub slot: u16,
    pub kind: CompiledCapabilityKind,
    /// Static target identity. For PublicHttp this is the frozen "public-http" namespace.
    pub owner: String,
    pub operation: String,
    /// Source identities whose compiled code requires this slot.
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompiledCapabilityTable {
    slots: Vec<CompiledCapabilitySlot>,
}

impl CompiledCapabilityTable {
    /// Decode the compiler-owned CAPABILITIES section and reject ambiguous or
    /// malformed slot identities before the Task can reach an execution worker.
    pub fn from_task(task: &LoadedTaskImage) -> Result<Self, String> {
        let image = task.image();
        let section = image
            .sections
            .iter()
            .find(|section| section.kind == CtiSectionKind::Capabilities.code())
            .ok_or("CTI has no required CAPABILITIES section")?;
        let mut reader = Reader::new(&section.data);
        if reader.u16()? != CTI_PAYLOAD_VERSION {
            return Err("unsupported CTI CAPABILITIES ABI".into());
        }
        let count = reader.u16()? as usize;
        let mut slots = Vec::with_capacity(count);
        for expected_slot in 0..count {
            let slot = reader.u16()?;
            if usize::from(slot) != expected_slot {
                return Err(format!(
                    "CTI capability slots are not contiguous and ordered at index {expected_slot}"
                ));
            }
            let node_kind = CtiNodeKind::from_code(reader.u16()?)
                .ok_or_else(|| format!("CTI capability slot {slot} has an unknown node kind"))?;
            let kind = CompiledCapabilityKind::from_code(reader.u16()?)?;
            let owner = reader.string(MAX_CAPABILITY_TEXT_BYTES, "capability owner")?;
            let operation = reader.string(MAX_CAPABILITY_TEXT_BYTES, "capability operation")?;
            let valid_node_kind = node_kind == kind.node_kind()
                || (kind == CompiledCapabilityKind::Service
                    && ((node_kind == CtiNodeKind::QuickDb
                        && operation.starts_with("quickdb-"))
                        || (node_kind == CtiNodeKind::Cleanup && operation == "cleanup")));
            if !valid_node_kind {
                return Err(format!(
                    "CTI capability slot {slot} kind {:?} does not support node kind {:?}",
                    kind, node_kind
                ));
            }
            validate_identity(&owner, MAX_CAPABILITY_TEXT_BYTES, "capability owner")?;
            validate_identity(
                &operation,
                MAX_CAPABILITY_TEXT_BYTES,
                "capability operation",
            )?;
            if kind == CompiledCapabilityKind::PublicHttp && owner != "public-http" {
                return Err(format!(
                    "CTI PublicHttp capability slot {slot} has invalid owner {owner:?}"
                ));
            }

            let source_count = reader.u16()? as usize;
            if source_count == 0 {
                return Err(format!("CTI capability slot {slot} has no source owners"));
            }
            let mut sources = Vec::with_capacity(source_count);
            let mut seen_sources = BTreeSet::new();
            for _ in 0..source_count {
                let source = reader.string(MAX_CAPABILITY_SOURCE_BYTES, "capability source")?;
                validate_identity(&source, MAX_CAPABILITY_SOURCE_BYTES, "capability source")?;
                if !seen_sources.insert(source.clone()) {
                    return Err(format!(
                        "CTI capability slot {slot} repeats source owner {source:?}"
                    ));
                }
                sources.push(source);
            }
            if sources.windows(2).any(|pair| pair[0] >= pair[1]) {
                return Err(format!(
                    "CTI capability slot {slot} source owners are not in canonical order"
                ));
            }
            slots.push(CompiledCapabilitySlot {
                slot,
                kind,
                owner,
                operation,
                sources,
            });
        }
        reader.finish()?;
        Ok(Self { slots })
    }

    pub fn slots(&self) -> &[CompiledCapabilitySlot] {
        &self.slots
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}

fn validate_identity(value: &str, maximum: usize, label: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > maximum
        || value.chars().any(char::is_control)
        || value.trim() != value
    {
        return Err(format!("CTI {label} is empty or invalid"));
    }
    Ok(())
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], String> {
        let end = self
            .offset
            .checked_add(length)
            .ok_or("CTI CAPABILITIES length overflow")?;
        let value = self
            .bytes
            .get(self.offset..end)
            .ok_or("truncated CTI CAPABILITIES section")?;
        self.offset = end;
        Ok(value)
    }

    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(
            self.take(2)?
                .try_into()
                .map_err(|_| "CTI capability u16 decode")?,
        ))
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(
            self.take(4)?
                .try_into()
                .map_err(|_| "CTI capability u32 decode")?,
        ))
    }

    fn string(&mut self, maximum: usize, label: &str) -> Result<String, String> {
        let length = self.u32()? as usize;
        if length > maximum {
            return Err(format!("CTI {label} exceeds {maximum} bytes"));
        }
        std::str::from_utf8(self.take(length)?)
            .map(str::to_owned)
            .map_err(|_| format!("CTI {label} is not UTF-8"))
    }

    fn finish(&self) -> Result<(), String> {
        if self.offset == self.bytes.len() {
            Ok(())
        } else {
            Err("CTI CAPABILITIES section has trailing bytes".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use container_ipc::{ContainerTaskImage, CtiHeaderV1, CtiSection};

    fn push_string(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&(value.len() as u32).to_be_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    fn section_with_one_slot(node_kind: CtiNodeKind, kind: u16, owner: &str) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&CTI_PAYLOAD_VERSION.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&(node_kind as u16).to_be_bytes());
        out.extend_from_slice(&kind.to_be_bytes());
        push_string(&mut out, owner);
        push_string(&mut out, "call");
        out.extend_from_slice(&1u16.to_be_bytes());
        push_string(&mut out, "service:auth");
        out
    }

    fn task(data: Vec<u8>) -> LoadedTaskImage {
        LoadedTaskImage::from_test_image(ContainerTaskImage {
            header: CtiHeaderV1::new(1, 1, [0; 32], [0; 32]),
            sections: vec![CtiSection::required(CtiSectionKind::Capabilities, data)],
        })
    }

    fn empty_table() -> Vec<u8> {
        [CTI_PAYLOAD_VERSION.to_be_bytes(), 0u16.to_be_bytes()].concat()
    }

    #[test]
    fn accepts_empty_capability_table() {
        let table = CompiledCapabilityTable::from_task(&task(empty_table())).unwrap();
        assert!(table.is_empty());
    }

    #[test]
    fn decodes_service_slots_without_granting_authority() {
        let data = section_with_one_slot(CtiNodeKind::ServiceCall, 4, "auth");
        let table = CompiledCapabilityTable::from_task(&task(data)).unwrap();
        assert_eq!(table.slots().len(), 1);
        assert_eq!(table.slots()[0].kind, CompiledCapabilityKind::Service);
        assert_eq!(table.slots()[0].owner, "auth");
        assert_eq!(table.slots()[0].operation, "call");
        assert_eq!(table.slots()[0].sources, vec!["service:auth"]);
    }

    #[test]
    fn rejects_kind_node_mismatch_and_wrong_public_http_namespace() {
        let wrong_node = section_with_one_slot(CtiNodeKind::CapabilityCall, 4, "auth");
        assert!(CompiledCapabilityTable::from_task(&task(wrong_node)).is_err());
        let wrong_owner = section_with_one_slot(CtiNodeKind::CapabilityCall, 1, "http");
        assert!(CompiledCapabilityTable::from_task(&task(wrong_owner)).is_err());
    }

    #[test]
    fn rejects_empty_sources_and_trailing_bytes() {
        let mut data = section_with_one_slot(CtiNodeKind::ServiceCall, 4, "auth");
        let source_count_offset = data.len() - (4 + "service:auth".len()) - 2;
        data[source_count_offset..source_count_offset + 2].copy_from_slice(&0u16.to_be_bytes());
        assert!(CompiledCapabilityTable::from_task(&task(data)).is_err());

        let mut data = empty_table();
        data.push(0);
        assert!(CompiledCapabilityTable::from_task(&task(data)).is_err());
    }
}
