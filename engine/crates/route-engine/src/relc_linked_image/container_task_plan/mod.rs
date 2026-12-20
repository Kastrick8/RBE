//! Compiler-owned Container Task discovery for CTI Phase 2.
//!
//! This module emits workload metadata only. It does not assemble `.bin` files,
//! execute Tasks, or mutate the OID index. RELC remains the only authority for
//! source meaning and later OID reconciliation remains the numeric-slot authority.

mod graph;
mod semantic;
mod source_map;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use container_ipc::container_task_image::CtiNodeBinding;
use engine_core::{CtiNodeKind, TaskEventDictionary, CONTAINER_CAPABILITY_ABI_VERSION};

use crate::oid_link::LinkedRelSymbolSpec;
use crate::relc::PhysicalRelSource;
use crate::runtime_image::{RuntimeCapabilityRequirement, RuntimeExecutable, RuntimeImage};
use crate::source_registry::SourceId;
use crate::SymbolId;

use graph::{boundary_hints, capability_slots, reachable_symbols, required_oid_symbols};
use semantic::{symbol_hashes, task_semantic_hash};
use source_map::{build_log_dictionary, build_source_map, source_provenance_hashes, source_texts};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerTaskKind {
    RouteMethod,
    ServiceExport,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerTaskOidRequest {
    pub canonical_id: String,
    pub semantic_sha256: String,
    pub required_symbols: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerTaskNode {
    pub id: u32,
    pub kind: CtiNodeKind,
    pub binding: Option<CtiNodeBinding>,
    /// Symbolic Service OID resolved transactionally during CTI assembly.
    pub entry_oid_symbol: Option<String>,
    pub dependencies: BTreeSet<u32>,
    pub success_edge: Option<u32>,
    pub failure_edge: Option<u32>,
    pub timeout_edge: Option<u32>,
    pub cancelled_edge: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerTaskGraph {
    pub entry_node: u32,
    pub nodes: Vec<ContainerTaskNode>,
}

impl ContainerTaskGraph {
    /// The first compiler shape is deliberately conservative. Capability/service/
    /// QuickDB crossings are emitted separately as compiler-owned boundary hints;
    /// later code-section lowering may split this local block only when it can
    /// preserve exact control/data flow. CC must never guess those splits.
    fn conservative() -> Self {
        Self {
            entry_node: 0,
            nodes: vec![
                ContainerTaskNode {
                    id: 0,
                    kind: CtiNodeKind::WasmBlock,
                    binding: Some(CtiNodeBinding::wasm(0, 0, 1)),
                    entry_oid_symbol: None,
                    dependencies: BTreeSet::new(),
                    success_edge: Some(1),
                    failure_edge: Some(2),
                    timeout_edge: Some(2),
                    cancelled_edge: Some(2),
                },
                ContainerTaskNode {
                    id: 1,
                    kind: CtiNodeKind::Return,
                    binding: Some(CtiNodeBinding::return_from(1)),
                    entry_oid_symbol: None,
                    dependencies: BTreeSet::from([0]),
                    success_edge: None,
                    failure_edge: None,
                    timeout_edge: None,
                    cancelled_edge: None,
                },
                ContainerTaskNode {
                    id: 2,
                    kind: CtiNodeKind::Fail,
                    binding: None,
                    entry_oid_symbol: None,
                    dependencies: BTreeSet::new(),
                    success_edge: None,
                    failure_edge: None,
                    timeout_edge: None,
                    cancelled_edge: None,
                },
            ],
        }
    }

    /// A Service export is an OID call, not a synthetic WASM block. Keep the
    /// canonical symbol here until Phase 3 has reconciled the authoritative OID
    /// index; assembly then writes the numeric OID into the GRAPH binding.
    fn service_export(capability_slot: u16) -> Self {
        Self {
            entry_node: 0,
            nodes: vec![
                ContainerTaskNode {
                    id: 0,
                    kind: CtiNodeKind::ServiceCall,
                    binding: Some(CtiNodeBinding::service_capability(capability_slot, 0, 1)),
                    entry_oid_symbol: None,
                    dependencies: BTreeSet::new(),
                    success_edge: Some(1),
                    failure_edge: Some(2),
                    timeout_edge: Some(2),
                    cancelled_edge: Some(2),
                },
                ContainerTaskNode {
                    id: 1,
                    kind: CtiNodeKind::Return,
                    binding: Some(CtiNodeBinding::return_from(1)),
                    entry_oid_symbol: None,
                    dependencies: BTreeSet::from([0]),
                    success_edge: None,
                    failure_edge: None,
                    timeout_edge: None,
                    cancelled_edge: None,
                },
                ContainerTaskNode {
                    id: 2,
                    kind: CtiNodeKind::Fail,
                    binding: None,
                    entry_oid_symbol: None,
                    dependencies: BTreeSet::new(),
                    success_edge: None,
                    failure_edge: None,
                    timeout_edge: None,
                    cancelled_edge: None,
                },
            ],
        }
    }

    /// A Service-local QuickDB operation is dispatched back into the owning
    /// Service process and paired with an automatic cleanup hook for its
    /// execution-scoped filter allocations.
    pub fn service_quick_db(
        capability_slot: u16,
        cleanup_capability_slot: u16,
        cleanup_scope: u32,
    ) -> Self {
        Self {
            entry_node: 0,
            nodes: vec![
                ContainerTaskNode {
                    id: 0,
                    kind: CtiNodeKind::QuickDb,
                    binding: Some(CtiNodeBinding::quick_db_with_capability(
                        capability_slot,
                        0,
                        1,
                        cleanup_scope,
                    )),
                    entry_oid_symbol: None,
                    dependencies: BTreeSet::new(),
                    success_edge: Some(1),
                    failure_edge: Some(2),
                    timeout_edge: Some(2),
                    cancelled_edge: Some(2),
                },
                ContainerTaskNode {
                    id: 1,
                    kind: CtiNodeKind::Return,
                    binding: Some(CtiNodeBinding::return_from(1)),
                    entry_oid_symbol: None,
                    dependencies: BTreeSet::from([0]),
                    success_edge: None,
                    failure_edge: None,
                    timeout_edge: None,
                    cancelled_edge: None,
                },
                ContainerTaskNode {
                    id: 2,
                    kind: CtiNodeKind::Fail,
                    binding: None,
                    entry_oid_symbol: None,
                    dependencies: BTreeSet::new(),
                    success_edge: None,
                    failure_edge: None,
                    timeout_edge: None,
                    cancelled_edge: None,
                },
                ContainerTaskNode {
                    id: 3,
                    kind: CtiNodeKind::Cleanup,
                    binding: Some(CtiNodeBinding::cleanup_with_capability(
                        cleanup_capability_slot,
                        cleanup_scope,
                    )),
                    entry_oid_symbol: None,
                    dependencies: BTreeSet::new(),
                    success_edge: None,
                    failure_edge: None,
                    timeout_edge: None,
                    cancelled_edge: None,
                },
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerTaskCapabilitySlot {
    pub slot: u16,
    pub requirement: RuntimeCapabilityRequirement,
    pub node_kind: CtiNodeKind,
    pub sources: BTreeSet<SourceId>,
}

impl ContainerTaskCapabilitySlot {
    /// Allocate the paired Service grants required by one scoped QuickDB
    /// operation: the operation itself and its automatic cleanup hook.
    pub fn service_quick_db_pair(
        first_slot: u16,
        service: String,
        operation: &str,
        source: &SourceId,
    ) -> Result<[Self; 2], String> {
        if service.is_empty() || operation.is_empty() {
            return Err("QuickDB Service capability identity cannot be empty".into());
        }
        let cleanup_slot = first_slot
            .checked_add(1)
            .filter(|slot| *slot != u16::MAX)
            .ok_or_else(|| "Container Task capability-slot space exhausted".to_string())?;
        let sources = BTreeSet::from([source.clone()]);
        Ok([
            Self {
                slot: first_slot,
                requirement: RuntimeCapabilityRequirement::Service {
                    service: service.clone(),
                    operation: format!("quickdb-{operation}"),
                },
                node_kind: CtiNodeKind::QuickDb,
                sources: sources.clone(),
            },
            Self {
                slot: cleanup_slot,
                requirement: RuntimeCapabilityRequirement::Service {
                    service,
                    operation: "cleanup".into(),
                },
                node_kind: CtiNodeKind::Cleanup,
                sources,
            },
        ])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ContainerTaskBoundaryHint {
    pub node_kind_code: u16,
    pub source: SourceId,
    pub label: String,
}

impl ContainerTaskBoundaryHint {
    pub fn node_kind(&self) -> CtiNodeKind {
        CtiNodeKind::from_code(self.node_kind_code)
            .expect("compiler emitted only frozen CTI v1 node kinds")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerTaskSourceFile {
    pub file_id: u32,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerTaskSourceSite {
    pub site_id: u32,
    pub source: SourceId,
    pub symbol: String,
    pub file_id: u32,
    pub line: u32,
    pub column: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerTaskCodeRef {
    pub artifact_sha256: Option<String>,
    pub interpreter_fallback: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ContainerTaskPlan {
    pub kind: ContainerTaskKind,
    pub canonical_id: String,
    /// Phase 3/index reconciliation fills this. Phase 2 never allocates OIDs.
    pub task_oid: Option<u16>,
    pub display_name: String,
    pub source: SourceId,
    pub root_symbol: SymbolId,
    pub capability_abi: u16,
    pub graph: ContainerTaskGraph,
    pub capability_slots: Vec<ContainerTaskCapabilitySlot>,
    pub boundary_hints: Vec<ContainerTaskBoundaryHint>,
    /// Only native-lowered dependencies require OID records. Evaluated calls
    /// retain their reachable symbol hashes and source/capability evidence.
    pub required_oid_symbols: BTreeSet<String>,
    /// Reachable symbol-level semantic hashes drive selective invalidation.
    pub symbol_sha256s: BTreeMap<SymbolId, String>,
    /// Whole-source hashes are provenance/debug metadata only; they intentionally
    /// do not drive the Task semantic hash.
    pub source_sha256s: BTreeMap<SourceId, String>,
    pub code: ContainerTaskCodeRef,
    pub log_events: TaskEventDictionary,
    pub source_files: Vec<ContainerTaskSourceFile>,
    pub source_map: Vec<ContainerTaskSourceSite>,
    /// Every source-map site is a legal compact runtime error site in CTI v1.
    pub error_sites: Vec<u32>,
    pub semantic_sha256: String,
}

impl ContainerTaskPlan {
    pub fn oid_request(&self) -> ContainerTaskOidRequest {
        ContainerTaskOidRequest {
            canonical_id: self.canonical_id.clone(),
            semantic_sha256: self.semantic_sha256.clone(),
            required_symbols: self.required_oid_symbols.clone(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ContainerTaskDiscovery {
    pub tasks: Vec<ContainerTaskPlan>,
}

impl ContainerTaskDiscovery {
    pub fn oid_requests(&self) -> Vec<ContainerTaskOidRequest> {
        self.tasks
            .iter()
            .map(ContainerTaskPlan::oid_request)
            .collect()
    }

    /// Attach already-reconciled numeric slots. This method never allocates.
    pub fn bind_existing_oids(&mut self, bindings: &BTreeMap<String, u16>) {
        for task in &mut self.tasks {
            task.task_oid = bindings.get(&task.canonical_id).copied();
        }
    }

    pub fn all_oids_bound(&self) -> bool {
        self.tasks.iter().all(|task| task.task_oid.is_some())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerTaskDiscoveryError(pub String);

impl fmt::Display for ContainerTaskDiscoveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ContainerTaskDiscoveryError {}

pub(super) fn err(message: impl Into<String>) -> ContainerTaskDiscoveryError {
    ContainerTaskDiscoveryError(message.into())
}

pub fn discover_container_tasks(
    image: &RuntimeImage,
    native_selection: &crate::rel_native_service_select::NativeServiceSelection,
    raw_server_source: &str,
    physical_sources: &[PhysicalRelSource],
) -> Result<ContainerTaskDiscovery, ContainerTaskDiscoveryError> {
    let texts = source_texts(raw_server_source, physical_sources)?;
    let linked = native_selection
        .discovery
        .symbols
        .iter()
        .map(|symbol| (symbol.canonical_id.clone(), symbol))
        .collect::<BTreeMap<_, _>>();
    let mut tasks = Vec::new();

    for source_id in &image.routes {
        let manifest = image
            .source(source_id)
            .ok_or_else(|| err(format!("missing Runtime Image source {source_id}")))?;
        let RuntimeExecutable::Route(route) = image
            .executable(source_id)
            .ok_or_else(|| err(format!("missing executable {source_id}")))?
        else {
            return Err(err(format!("{source_id} is not a Route executable")));
        };
        for method in &route.methods {
            let root = SymbolId::new(source_id.clone(), format!("Route.{}", method.verb));
            let canonical_id = route_task_identity(&manifest.logical_name, &method.verb)?;
            let artifact = image
                .route_wasm_artifact(source_id)
                .filter(|artifact| artifact.verb.eq_ignore_ascii_case(&method.verb));
            tasks.push(build_task(
                ContainerTaskKind::RouteMethod,
                canonical_id,
                format!(
                    "{} {}",
                    method.verb.to_ascii_uppercase(),
                    manifest
                        .route_path
                        .as_deref()
                        .unwrap_or(&manifest.logical_name)
                ),
                source_id,
                root,
                ContainerTaskCodeRef {
                    artifact_sha256: artifact.map(|artifact| artifact.sha256.clone()),
                    interpreter_fallback: image.route_wasm_fallback(source_id).map(str::to_owned),
                },
                image,
                &linked,
                &native_selection.native_services,
                &texts,
            )?);
        }
    }

    for source_id in &image.services {
        let manifest = image
            .source(source_id)
            .ok_or_else(|| err(format!("missing Runtime Image source {source_id}")))?;
        let RuntimeExecutable::Service(service) = image
            .executable(source_id)
            .ok_or_else(|| err(format!("missing executable {source_id}")))?
        else {
            return Err(err(format!("{source_id} is not a Service executable")));
        };
        for export in &service.exports {
            tasks.push(build_task(
                ContainerTaskKind::ServiceExport,
                canonical(&["task", "service", &manifest.logical_name, export])?,
                format!("{}.{}", manifest.logical_name, export),
                source_id,
                SymbolId::new(source_id.clone(), export.clone()),
                ContainerTaskCodeRef {
                    artifact_sha256: None,
                    interpreter_fallback: None,
                },
                image,
                &linked,
                &native_selection.native_services,
                &texts,
            )?);
        }
    }

    tasks.sort_by(|left, right| left.canonical_id.cmp(&right.canonical_id));
    if tasks
        .windows(2)
        .any(|pair| pair[0].canonical_id == pair[1].canonical_id)
    {
        return Err(err("duplicate canonical Container Task identity"));
    }
    Ok(ContainerTaskDiscovery { tasks })
}

fn service_export_operation(
    service_name: &str,
    export_name: &str,
    canonical_symbol: &str,
    canonical_task: &str,
    native_services: &BTreeSet<String>,
    linked: &BTreeMap<String, &LinkedRelSymbolSpec>,
    required_oid_symbols: &mut BTreeSet<String>,
) -> Result<String, ContainerTaskDiscoveryError> {
    if !native_services.contains(service_name) {
        // Native selection is whole-Service and all-or-nothing. An
        // evaluator-backed Service must be called by its export name; sending
        // an OID to its interpreter would fail closed.
        required_oid_symbols.clear();
        return Ok(export_name.to_string());
    }

    let linked_symbol = linked.get(canonical_symbol).ok_or_else(|| {
        err(format!(
            "native Service {service_name:?} export {export_name:?} has no linked OID symbol"
        ))
    })?;
    if !linked_symbol.kind.is_callable() {
        return Err(err(format!(
            "native Service Task {canonical_task:?} resolves to non-callable linked symbol {:?}",
            linked_symbol.kind
        )));
    }
    required_oid_symbols.insert(canonical_symbol.to_string());
    Ok(format!("oid-symbol:{canonical_symbol}"))
}

#[allow(clippy::too_many_arguments)]
fn build_task(
    kind: ContainerTaskKind,
    canonical_id: String,
    display_name: String,
    source: &SourceId,
    root_symbol: SymbolId,
    code: ContainerTaskCodeRef,
    image: &RuntimeImage,
    linked: &BTreeMap<String, &LinkedRelSymbolSpec>,
    native_services: &BTreeSet<String>,
    texts: &source_map::SourceTextCatalog,
) -> Result<ContainerTaskPlan, ContainerTaskDiscoveryError> {
    let reachable = reachable_symbols(image, &root_symbol);
    let reachable_sources = reachable
        .iter()
        .map(|symbol| symbol.source.clone())
        .collect::<BTreeSet<_>>();
    let mut required_oid_symbols = required_oid_symbols(image, &reachable, linked);
    let symbol_sha256s = symbol_hashes(image, &reachable)?;
    let source_sha256s = source_provenance_hashes(image, &reachable_sources, texts)?;
    let mut capability_slots = capability_slots(image, &reachable_sources)?;
    let (source_files, source_map) = build_source_map(image, &reachable, texts)?;
    let graph = match kind {
        ContainerTaskKind::RouteMethod => ContainerTaskGraph::conservative(),
        ContainerTaskKind::ServiceExport => {
            let manifest = image
                .source(source)
                .ok_or_else(|| err(format!("missing Runtime Image source {source}")))?;
            let symbol = canonical(&["service", &manifest.logical_name, &root_symbol.name])?;
            let operation = service_export_operation(
                &manifest.logical_name,
                &root_symbol.name,
                &symbol,
                &canonical_id,
                native_services,
                linked,
                &mut required_oid_symbols,
            )?;
            // A ServiceExport CTI is only a brokered entry-point wrapper. The
            // owning Service process retains its internal capability policy;
            // do not leak the source's full requirement set into this wrapper.
            capability_slots.clear();
            let capability_slot = u16::try_from(capability_slots.len())
                .map_err(|_| err("Container Task capability-slot space exhausted"))?;
            capability_slots.push(ContainerTaskCapabilitySlot {
                slot: capability_slot,
                requirement: RuntimeCapabilityRequirement::Service {
                    service: manifest.logical_name.clone(),
                    operation,
                },
                node_kind: CtiNodeKind::ServiceCall,
                sources: BTreeSet::from([source.clone()]),
            });
            ContainerTaskGraph::service_export(capability_slot)
        }
    };
    let boundary_hints = boundary_hints(image, &reachable_sources, &capability_slots);
    let log_events = build_log_dictionary(&canonical_id, &source_map, &boundary_hints)?;
    let semantic_sha256 = task_semantic_hash(
        kind,
        &canonical_id,
        source,
        &root_symbol,
        &graph,
        &capability_slots,
        &boundary_hints,
        &required_oid_symbols,
        &symbol_sha256s,
        &code,
        &log_events,
        &source_files,
        &source_map,
        linked,
    );

    Ok(ContainerTaskPlan {
        kind,
        canonical_id,
        task_oid: None,
        display_name,
        source: source.clone(),
        root_symbol,
        capability_abi: CONTAINER_CAPABILITY_ABI_VERSION,
        graph,
        capability_slots,
        boundary_hints,
        required_oid_symbols,
        symbol_sha256s,
        source_sha256s,
        code,
        log_events,
        error_sites: source_map.iter().map(|site| site.site_id).collect(),
        source_files,
        source_map,
        semantic_sha256,
    })
}

/// Route discovery has already validated parameter/catch-all filenames. Encode
/// their complete logical name under a separate Task prefix so brackets cannot
/// collide with literal routes or with single-parameter/catch-all variants.
fn route_task_identity(logical: &str, verb: &str) -> Result<String, ContainerTaskDiscoveryError> {
    if logical.contains(['[', ']']) {
        canonical(&[
            "task",
            "dynamic",
            "route",
            &hex::encode(logical.as_bytes()),
            verb,
        ])
    } else {
        canonical(&["task", "route", logical, verb])
    }
}

pub(super) fn canonical(parts: &[&str]) -> Result<String, ContainerTaskDiscoveryError> {
    let mut out = String::new();
    for (index, raw) in parts.iter().enumerate() {
        let mut part = String::new();
        let mut previous_separator = false;
        for byte in raw.trim().bytes() {
            if byte.is_ascii_alphanumeric() || byte == b'_' {
                part.push(byte as char);
                previous_separator = byte == b'_';
            } else if matches!(byte, b'/' | b'\\' | b'.' | b'-' | b':' | b' ') {
                if !previous_separator {
                    part.push('_');
                    previous_separator = true;
                }
            } else {
                return Err(err(format!("invalid CTI identity component {raw:?}")));
            }
        }
        let part = part.trim_matches('_');
        if part.is_empty() {
            return Err(err("empty CTI identity component"));
        }
        if index != 0 {
            out.push('_');
        }
        out.push_str(part);
    }
    if out.len() > 512 {
        return Err(err("CTI canonical identity exceeds 512 bytes"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oid_link::LinkedRelKind;

    #[test]
    fn canonical_task_identity_is_stable() {
        assert_eq!(
            canonical(&["task", "route", "admin/users", "post"]).unwrap(),
            "task_route_admin_users_post"
        );
    }

    #[test]
    fn conservative_graph_keeps_failure_explicit() {
        let graph = ContainerTaskGraph::conservative();
        assert_eq!(graph.nodes[0].kind, CtiNodeKind::WasmBlock);
        assert_eq!(graph.nodes[0].success_edge, Some(1));
        assert_eq!(graph.nodes[0].failure_edge, Some(2));
        assert_eq!(graph.nodes[1].kind, CtiNodeKind::Return);
        assert_eq!(graph.nodes[2].kind, CtiNodeKind::Fail);
    }

    #[test]
    fn service_quickdb_capability_pair_binds_operation_and_cleanup() {
        let source =
            SourceId::physical(crate::source_registry::RelSourceKind::Service, "quickdb").unwrap();
        let slots = ContainerTaskCapabilitySlot::service_quick_db_pair(
            4,
            "users".into(),
            "mightContain",
            &source,
        )
        .unwrap();
        assert_eq!(slots[0].slot, 4);
        assert_eq!(slots[0].node_kind, CtiNodeKind::QuickDb);
        assert_eq!(
            slots[0].requirement,
            RuntimeCapabilityRequirement::Service {
                service: "users".into(),
                operation: "quickdb-mightContain".into(),
            }
        );
        assert_eq!(slots[1].slot, 5);
        assert_eq!(slots[1].node_kind, CtiNodeKind::Cleanup);
        assert_eq!(
            slots[1].requirement,
            RuntimeCapabilityRequirement::Service {
                service: "users".into(),
                operation: "cleanup".into(),
            }
        );
    }

    #[test]
    fn service_quickdb_graph_synthesizes_a_cleanup_hook() {
        let graph = ContainerTaskGraph::service_quick_db(2, 3, 17);
        assert_eq!(graph.nodes[0].kind, CtiNodeKind::QuickDb);
        assert_eq!(
            graph.nodes[0].binding,
            Some(CtiNodeBinding::quick_db_with_capability(2, 0, 1, 17))
        );
        assert_eq!(graph.nodes[3].kind, CtiNodeKind::Cleanup);
        assert_eq!(
            graph.nodes[3].binding,
            Some(CtiNodeBinding::cleanup_with_capability(3, 17))
        );
    }

    #[test]
    fn service_export_operation_respects_whole_service_native_selection() {
        let canonical_symbol = "service_users_lookup";
        let linked_symbol = LinkedRelSymbolSpec {
            canonical_id: canonical_symbol.into(),
            kind: LinkedRelKind::ServiceExport,
            source_sha256: "0".repeat(64),
            required_symbols: BTreeSet::new(),
            capabilities: BTreeSet::new(),
        };
        let linked = BTreeMap::from([(canonical_symbol.to_string(), &linked_symbol)]);
        let mut required = BTreeSet::from(["service_users_helper".to_string()]);

        let interpreted = service_export_operation(
            "users",
            "lookup",
            canonical_symbol,
            "task_service_users_lookup",
            &BTreeSet::new(),
            &linked,
            &mut required,
        )
        .unwrap();
        assert_eq!(interpreted, "lookup");
        assert!(required.is_empty());

        let native = service_export_operation(
            "users",
            "lookup",
            canonical_symbol,
            "task_service_users_lookup",
            &BTreeSet::from(["users".to_string()]),
            &linked,
            &mut required,
        )
        .unwrap();
        assert_eq!(native, "oid-symbol:service_users_lookup");
        assert_eq!(required, BTreeSet::from([canonical_symbol.to_string()]));
    }

    #[test]
    fn service_export_graph_uses_brokered_service_oid_call() {
        let graph = ContainerTaskGraph::service_export(3);
        assert_eq!(graph.nodes[0].kind, CtiNodeKind::ServiceCall);
        assert_eq!(graph.nodes[0].entry_oid_symbol, None);
        assert_eq!(
            graph.nodes[0].binding,
            Some(CtiNodeBinding::service_capability(3, 0, 1))
        );
        assert_eq!(graph.nodes[1].kind, CtiNodeKind::Return);
        assert_eq!(graph.nodes[2].kind, CtiNodeKind::Fail);
    }
}
