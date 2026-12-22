//! Execution-local CTI graph state. RELC owns the graph; Controller only
//! validates its on-disk shape and advances compiled edges. No REL parsing,
//! SourceId discovery, or dynamic OID allocation occurs here.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use container_ipc::container_task_image::{
    CtiNodeBinding, CTI_GRAPH_ABI_VERSION, CTI_GRAPH_ABI_VERSION_V1, CTI_NO_ARTIFACT,
    CTI_NO_CLEANUP_SCOPE, CTI_NO_SLOT,
};
use container_ipc::{
    CtiMultiInput, CtiMultiInputEntry, CtiNodeKind, CtiSectionKind, Slot, SlotTable, SlotType,
    TaskArena,
};

use crate::{
    CompiledCapabilityKind, CompiledCapabilitySlot, CompiledCapabilityTable, LoadedTaskImage,
};

const CTI_PAYLOAD_VERSION: u16 = 1;
const NO_EDGE: u32 = u32::MAX;
const MAX_GRAPH_NODES: usize = 16_384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskInterruption {
    Cancelled,
    Timeout,
}

impl TaskInterruption {
    fn edge(self, node: &TaskGraphNode) -> Option<u32> {
        match self {
            Self::Cancelled => node.cancelled,
            Self::Timeout => node.timeout,
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Cancelled => "Task execution cancelled",
            Self::Timeout => "Task execution deadline exceeded",
        }
    }
}

fn detect_interruption(cancelled: bool, deadline_elapsed: bool) -> Option<TaskInterruption> {
    if cancelled {
        Some(TaskInterruption::Cancelled)
    } else if deadline_elapsed {
        Some(TaskInterruption::Timeout)
    } else {
        None
    }
}

#[derive(Debug, Clone)]
pub struct TaskGraphNode {
    pub id: u32,
    pub kind: CtiNodeKind,
    pub dependencies: BTreeSet<u32>,
    pub success: Option<u32>,
    pub failure: Option<u32>,
    pub timeout: Option<u32>,
    pub cancelled: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct CompiledTaskGraph {
    pub entry: u32,
    pub graph_abi_version: u16,
    pub nodes: BTreeMap<u32, TaskGraphNode>,
    pub bindings: BTreeMap<u32, CtiNodeBinding>,
}

fn validate_acyclic(
    nodes: &BTreeMap<u32, TaskGraphNode>,
    successors: impl Fn(&TaskGraphNode) -> Vec<u32>,
    label: &str,
) -> Result<(), String> {
    let mut indegree = nodes
        .keys()
        .map(|id| (*id, 0usize))
        .collect::<BTreeMap<_, _>>();
    for node in nodes.values() {
        for target in successors(node) {
            let degree = indegree
                .get_mut(&target)
                .ok_or_else(|| format!("{label} references missing node {target}"))?;
            *degree = degree
                .checked_add(1)
                .ok_or_else(|| format!("{label} indegree overflow"))?;
        }
    }

    let mut ready = indegree
        .iter()
        .filter_map(|(&id, &degree)| (degree == 0).then_some(id))
        .collect::<VecDeque<_>>();
    let mut visited = 0usize;
    while let Some(id) = ready.pop_front() {
        visited += 1;
        for target in successors(&nodes[&id]) {
            let degree = indegree
                .get_mut(&target)
                .expect("successor existence was checked while building indegrees");
            *degree -= 1;
            if *degree == 0 {
                ready.push_back(target);
            }
        }
    }

    if visited == nodes.len() {
        Ok(())
    } else {
        Err(format!("{label} contains a cycle"))
    }
}

impl CompiledTaskGraph {
    pub fn from_task(task: &LoadedTaskImage) -> Result<Self, String> {
        let image = task.image();
        let bytes = image
            .sections
            .iter()
            .find(|section| section.kind == CtiSectionKind::Graph.code())
            .ok_or("CTI has no required GRAPH section")?;
        let mut reader = Reader::new(&bytes.data);
        let graph_version = reader.u16()?;
        if !matches!(
            graph_version,
            CTI_GRAPH_ABI_VERSION_V1 | CTI_GRAPH_ABI_VERSION
        ) || reader.u16()? != 0
        {
            return Err("unsupported CTI GRAPH ABI".into());
        }
        let entry = reader.u32()?;
        if entry != image.header.entry_node {
            return Err("CTI GRAPH entry does not match CTI header".into());
        }
        let count = reader.u32()? as usize;
        if count == 0 || count > MAX_GRAPH_NODES {
            return Err("CTI GRAPH node count is outside permitted range".into());
        }
        let mut nodes = BTreeMap::new();
        let mut bindings = BTreeMap::new();
        for _ in 0..count {
            let id = reader.u32()?;
            let kind = CtiNodeKind::from_code(reader.u16()?)
                .ok_or_else(|| format!("unsupported compiled CTI node kind at {id}"))?;
            let dependency_count = reader.u16()? as usize;
            if dependency_count > count {
                return Err(format!("node {id} has excessive dependencies"));
            }
            let success = edge(reader.u32()?);
            let failure = edge(reader.u32()?);
            let timeout = edge(reader.u32()?);
            let cancelled = edge(reader.u32()?);
            let mut dependencies = BTreeSet::new();
            for _ in 0..dependency_count {
                let parent = reader.u32()?;
                if parent == id || !dependencies.insert(parent) {
                    return Err(format!("node {id} has invalid/duplicate dependencies"));
                }
            }
            let binding = if graph_version == CTI_GRAPH_ABI_VERSION {
                let present = reader.u8()?;
                let reserved = reader.u8()?;
                let artifact_index = reader.u16()?;
                let entry_oid = reader.u16()?;
                let capability_slot = reader.u16()?;
                let input_slot = reader.u16()?;
                let output_slot = reader.u16()?;
                let reserved_word = reader.u16()?;
                let cleanup_scope = reader.u32()?;
                if reserved != 0 || reserved_word != 0 {
                    return Err(format!("node {id} binding reserved fields are non-zero"));
                }
                match present {
                    0 if artifact_index == 0
                        && entry_oid == 0
                        && capability_slot == 0
                        && input_slot == 0
                        && output_slot == 0
                        && cleanup_scope == 0 =>
                    {
                        None
                    }
                    0 => return Err(format!("node {id} absent binding has non-zero fields")),
                    1 => Some(CtiNodeBinding {
                        artifact_index,
                        entry_oid,
                        capability_slot,
                        input_slot,
                        output_slot,
                        cleanup_scope,
                    }),
                    other => return Err(format!("node {id} has invalid binding marker {other}")),
                }
            } else {
                None
            };
            if let Some(binding) = binding {
                bindings.insert(id, binding);
            }
            if nodes
                .insert(
                    id,
                    TaskGraphNode {
                        id,
                        kind,
                        dependencies,
                        success,
                        failure,
                        timeout,
                        cancelled,
                    },
                )
                .is_some()
            {
                return Err(format!("duplicate node ID {id}"));
            }
        }
        reader.finish()?;
        if !nodes.contains_key(&entry) {
            return Err("CTI GRAPH does not contain its entry".into());
        }
        if !nodes[&entry].dependencies.is_empty() {
            return Err("CTI GRAPH entry node cannot have dependencies".into());
        }
        for node in nodes.values() {
            for id in node.dependencies.iter().copied().chain(
                [node.success, node.failure, node.timeout, node.cancelled]
                    .into_iter()
                    .flatten(),
            ) {
                if !nodes.contains_key(&id) {
                    return Err(format!("node {} references missing node {id}", node.id));
                }
            }
        }
        // Both CTI graphs are untrusted input. Use Kahn's algorithm rather
        // than recursive DFS so a maximum-length chain cannot exhaust the
        // Controller thread stack during image loading.
        validate_acyclic(
            &nodes,
            |node| {
                [node.success, node.failure, node.timeout, node.cancelled]
                    .into_iter()
                    .flatten()
                    .collect()
            },
            "CTI GRAPH",
        )?;

        // Dependencies form a separate scheduling DAG from success/failure
        // activation edges. Reject dependency cycles at load time rather than
        // waiting for the scheduler to discover an unsatisfied queue.
        validate_acyclic(
            &nodes,
            |node| node.dependencies.iter().copied().collect(),
            "CTI dependency graph",
        )?;

        // Dependencies are scheduling edges (parent -> dependent), while the
        // four node outcomes are activation edges. Both are compiler-authored
        // ways to make a node part of this Task; reject anything neither graph
        // can reach so runtime execution cannot silently skip CTI payload nodes.
        let mut successors = nodes
            .keys()
            .copied()
            .map(|id| (id, BTreeSet::new()))
            .collect::<BTreeMap<_, _>>();
        for node in nodes.values() {
            for target in [node.success, node.failure, node.timeout, node.cancelled]
                .into_iter()
                .flatten()
            {
                successors.get_mut(&node.id).unwrap().insert(target);
            }
            for dependency in &node.dependencies {
                successors.get_mut(dependency).unwrap().insert(node.id);
            }
        }
        let mut reachable = BTreeSet::new();
        // Cleanup nodes are terminal hooks run by TaskExecution on every
        // completion path, not ordinary graph successors.
        let mut pending = VecDeque::from_iter(
            std::iter::once(entry).chain(
                nodes
                    .values()
                    .filter(|node| node.kind == CtiNodeKind::Cleanup)
                    .map(|node| node.id),
            ),
        );
        while let Some(id) = pending.pop_front() {
            if reachable.insert(id) {
                pending.extend(successors[&id].iter().copied());
            }
        }
        if let Some(unreachable) = nodes.keys().find(|id| !reachable.contains(id)) {
            return Err(format!(
                "CTI GRAPH contains node {unreachable} unreachable from its entry"
            ));
        }

        Ok(Self {
            entry,
            graph_abi_version: graph_version,
            nodes,
            bindings,
        })
    }

    /// Validate the fixed slot/arena contract before a Task enters the
    /// RuntimeImage table. Execution uses the same decoder to obtain its limits.
    pub(crate) fn slot_layout_limits(task: &LoadedTaskImage) -> Result<(usize, usize), String> {
        slot_layout(task)
    }

    /// Compiler-assigned root provenance from the immutable optional debug
    /// section. This is identity, not capability authority.
    pub fn root_source_id(task: &LoadedTaskImage) -> Result<String, String> {
        let image = task.image();
        let section = image
            .sections
            .iter()
            .find(|section| section.kind == CtiSectionKind::DebugNames.code())
            .ok_or("CTI does not contain root source identity")?;
        let mut reader = Reader::new(&section.data);
        if reader.u16()? != CTI_PAYLOAD_VERSION || reader.u16()? != 0 {
            return Err("CTI DebugNames ABI mismatch".into());
        }
        let _canonical = reader.string()?;
        let _display = reader.string()?;
        let source = reader.string()?;
        if source.is_empty() || source.len() > 512 || source.chars().any(char::is_control) {
            return Err("CTI root SourceId is invalid".into());
        }
        Ok(source)
    }

    /// Do not infer authority from compiled static capabilities. Until the
    /// trusted capability-node adapters are present, only capability-free
    /// single WASM Tasks may take the direct isolated-worker path.
    pub fn has_no_capability_nodes(task: &LoadedTaskImage) -> Result<bool, String> {
        Ok(CompiledCapabilityTable::from_task(task)?.is_empty())
    }

    /// Return the embedded WASM payload only if RELC emitted a real artifact;
    /// a Service-only/no-code Task must never be treated as an empty WASM.
    pub fn embedded_wasm(task: &LoadedTaskImage) -> Result<Option<Vec<u8>>, String> {
        let image = task.image();
        let section = image
            .sections
            .iter()
            .find(|section| section.kind == CtiSectionKind::Code.code())
            .ok_or("CTI has no CODE section")?;
        let mut reader = Reader::new(&section.data);
        if reader.u16()? != CTI_PAYLOAD_VERSION {
            return Err("unsupported CTI CODE ABI".into());
        }
        let _task_kind = reader.u16()?;
        let has_wasm = reader.u8()?;
        let padding = [reader.u8()?, reader.u8()?, reader.u8()?];
        if padding != [0, 0, 0] {
            return Err("CTI CODE reserved fields are not zero".into());
        }
        let expected = reader.take(32)?;
        let len = reader.u32()? as usize;
        if len > container_ipc::MAX_ARTIFACT_BYTES {
            return Err("CTI embedded WASM exceeds Controller artifact limit".into());
        }
        let code = reader.take(len)?.to_vec();
        if has_wasm == 0 {
            if len != 0 || expected.iter().any(|byte| *byte != 0) {
                return Err("CTI CODE absent artifact has nonempty payload".into());
            }
            return Ok(None);
        }
        if has_wasm != 1 || container_ipc::cti_sha256(&code).as_slice() != expected {
            return Err("CTI CODE artifact hash mismatch".into());
        }
        Ok(Some(code))
    }
}

fn validate_graph_bindings(
    graph: &CompiledTaskGraph,
    slot_count: usize,
    capability_slots: &[CompiledCapabilitySlot],
) -> Result<(), String> {
    if graph.graph_abi_version == CTI_GRAPH_ABI_VERSION_V1 {
        if !graph.bindings.is_empty() {
            return Err("CTI GRAPH v1 cannot contain node bindings".into());
        }
        return Ok(());
    }
    if graph.graph_abi_version != CTI_GRAPH_ABI_VERSION {
        return Err("unsupported CTI GRAPH binding version".into());
    }

    for node in graph.nodes.values() {
        let Some(binding) = graph.bindings.get(&node.id) else {
            if node.kind == CtiNodeKind::Fail {
                continue;
            }
            return Err(format!(
                "CTI GRAPH v2 node {} has no execution binding",
                node.id
            ));
        };
        for slot in [binding.input_slot, binding.output_slot] {
            if slot != CTI_NO_SLOT && slot as usize >= slot_count {
                return Err(format!(
                    "CTI GRAPH node {} references out-of-range Slot {slot}",
                    node.id
                ));
            }
        }
        if binding.capability_slot != CTI_NO_SLOT {
            let Some(capability) = capability_slots.get(binding.capability_slot as usize) else {
                return Err(format!(
                    "CTI GRAPH node {} references missing capability slot {}",
                    node.id, binding.capability_slot
                ));
            };
            let capability_kind_matches = match node.kind {
                CtiNodeKind::ServiceCall | CtiNodeKind::QuickDb | CtiNodeKind::Cleanup => {
                    capability.kind == CompiledCapabilityKind::Service
                }
                CtiNodeKind::CapabilityCall => capability.kind != CompiledCapabilityKind::Service,
                _ => false,
            };
            if !capability_kind_matches {
                return Err(format!(
                    "CTI GRAPH node {} binding kind {:?} does not match capability slot {} kind {:?}",
                    node.id, node.kind, capability.slot, capability.kind
                ));
            }
        }

        let no_artifact = binding.artifact_index == CTI_NO_ARTIFACT;
        let no_capability = binding.capability_slot == CTI_NO_SLOT;
        let no_cleanup = binding.cleanup_scope == CTI_NO_CLEANUP_SCOPE;
        let has_input = binding.input_slot != CTI_NO_SLOT || node.dependencies.len() >= 2;
        let service_capability = capability_slots
            .get(binding.capability_slot as usize)
            .is_some_and(|slot| slot.kind == CompiledCapabilityKind::Service);
        let valid = match node.kind {
            CtiNodeKind::WasmBlock => {
                !no_artifact
                    && binding.entry_oid == 0
                    && no_capability
                    && has_input
                    && binding.output_slot != CTI_NO_SLOT
                    && no_cleanup
            }
            CtiNodeKind::ServiceCall => {
                no_artifact
                    && ((30_458..=u16::MAX).contains(&binding.entry_oid) && no_capability
                        || binding.entry_oid == 0 && !no_capability && service_capability)
                    && has_input
                    && binding.output_slot != CTI_NO_SLOT
                    && no_cleanup
            }
            CtiNodeKind::QuickDb => {
                no_artifact
                    && binding.entry_oid == 0
                    && !no_capability
                    && service_capability
                    && has_input
                    && binding.output_slot != CTI_NO_SLOT
                    && !no_cleanup
            }
            CtiNodeKind::CapabilityCall => {
                no_artifact
                    && binding.entry_oid == 0
                    && !no_capability
                    && has_input
                    && binding.output_slot != CTI_NO_SLOT
                    && no_cleanup
            }
            CtiNodeKind::Condition => {
                no_artifact
                    && binding.entry_oid == 0
                    && no_capability
                    && has_input
                    && binding.output_slot != CTI_NO_SLOT
                    && no_cleanup
            }
            CtiNodeKind::Return => {
                no_artifact
                    && binding.entry_oid == 0
                    && no_capability
                    && binding.input_slot != CTI_NO_SLOT
                    && binding.output_slot == CTI_NO_SLOT
                    && no_cleanup
            }
            CtiNodeKind::Cleanup => {
                no_artifact
                    && binding.entry_oid == 0
                    && !no_capability
                    && service_capability
                    && binding.input_slot == CTI_NO_SLOT
                    && binding.output_slot == CTI_NO_SLOT
                    && !no_cleanup
            }
            CtiNodeKind::Fail => false,
        };
        if !valid {
            return Err(format!(
                "CTI GRAPH node {} has an invalid binding for {:?}",
                node.id, node.kind
            ));
        }
    }
    if graph
        .bindings
        .keys()
        .any(|id| !graph.nodes.contains_key(id))
    {
        return Err("CTI GRAPH contains a binding for an unknown node".into());
    }
    Ok(())
}

fn combine_cleanup_result(
    result: Result<Vec<u8>, String>,
    cleanup: Result<(), String>,
) -> Result<Vec<u8>, String> {
    match (result, cleanup) {
        (Ok(output), Ok(())) => Ok(output),
        (Ok(_), Err(cleanup)) => Err(format!("CTI cleanup failed: {cleanup}")),
        (Err(primary), Ok(())) => Err(primary),
        (Err(primary), Err(cleanup)) => Err(format!("{primary}; CTI cleanup failed: {cleanup}")),
    }
}

fn read_slot_bytes(slots: &SlotTable, arena: &TaskArena, index: u16) -> Result<Vec<u8>, String> {
    let slot = slots
        .get(index as usize)
        .map_err(|error| error.to_string())?;
    let reference = slot
        .arena_ref()
        .ok_or_else(|| format!("CTI input Slot {index} is not arena-backed"))?;
    arena
        .get(reference)
        .map(|bytes| bytes.to_vec())
        .map_err(|error| error.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskNodeState {
    Pending,
    Armed,
    Ready,
    Running,
    Completed,
    Failed,
    Interrupted,
    Returned,
}

pub struct TaskExecution {
    pub task: Arc<LoadedTaskImage>,
    pub graph: CompiledTaskGraph,
    pub slots: SlotTable,
    pub arena: TaskArena,
    capabilities: CompiledCapabilityTable,
    ready: VecDeque<u32>,
    node_states: BTreeMap<u32, TaskNodeState>,
    remaining_dependencies: BTreeMap<u32, usize>,
    dependency_successors: BTreeMap<u32, Vec<u32>>,
    output: Vec<u8>,
    failure: Option<String>,
    deadline: Instant,
    interruption_routed: bool,
    cleanup_executed: bool,
}

impl TaskExecution {
    pub fn new(
        task: Arc<LoadedTaskImage>,
        input: &[u8],
        timeout: Duration,
    ) -> Result<Self, String> {
        let graph = CompiledTaskGraph::from_task(&task)?;
        let capabilities = CompiledCapabilityTable::from_task(&task)?;
        let (slot_arena_limit, slot_count) = slot_layout(&task)?;
        let resource_arena_limit =
            crate::container_task_sections::resource_policy_arena_limit(&task)?;
        if resource_arena_limit > slot_arena_limit {
            return Err("CTI RESOURCE_POLICY arena limit exceeds SLOT_LAYOUT capacity".into());
        }
        let mut dependency_successors = graph
            .nodes
            .keys()
            .copied()
            .map(|id| (id, Vec::new()))
            .collect::<BTreeMap<_, _>>();
        for node in graph.nodes.values() {
            for dependency in &node.dependencies {
                dependency_successors
                    .get_mut(dependency)
                    .expect("validated dependency has a graph node")
                    .push(node.id);
            }
        }

        validate_graph_bindings(&graph, slot_count, capabilities.slots())?;
        let mut slots = SlotTable::new(slot_count).map_err(|e| e.to_string())?;
        let mut arena = TaskArena::with_limit(resource_arena_limit).map_err(|e| e.to_string())?;
        let input_ref = arena.push(input).map_err(|e| e.to_string())?;
        slots
            .set(
                0,
                Slot::arena(SlotType::Bytes, input_ref).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
        let entry = graph.entry;
        let mut ready = VecDeque::new();
        ready.push_back(entry);
        let mut node_states = graph
            .nodes
            .keys()
            .copied()
            .map(|id| (id, TaskNodeState::Pending))
            .collect::<BTreeMap<_, _>>();
        node_states.insert(entry, TaskNodeState::Ready);
        let remaining_dependencies = graph
            .nodes
            .iter()
            .map(|(&id, node)| (id, node.dependencies.len()))
            .collect::<BTreeMap<_, _>>();
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or("CTI task deadline exceeds the platform time range")?;
        Ok(Self {
            task,
            graph,
            slots,
            arena,
            capabilities,
            ready,
            node_states,
            remaining_dependencies,
            dependency_successors,
            output: input.to_vec(),
            failure: None,
            deadline,
            interruption_routed: false,
            cleanup_executed: false,
        })
    }

    /// Compiler-declared capability identities. These are metadata only and
    /// must still be checked against the active Controller authority state.
    pub fn capability_slots(&self) -> &[crate::CompiledCapabilitySlot] {
        self.capabilities.slots()
    }

    fn execute_condition_node(&mut self, node: &TaskGraphNode) -> Result<(), String> {
        let input = self.input_for_node(node)?;
        let condition = match std::str::from_utf8(&input)
            .map(str::trim)
            .map_err(|_| "CTI CONDITION input is not valid UTF-8".to_string())
            .and_then(|value| match value {
                "true" => Ok(true),
                "false" => Ok(false),
                _ => Err("CTI CONDITION input must be the Boolean literal true or false".into()),
            }) {
            Ok(condition) => condition,
            Err(error) => {
                self.failure = Some(error.clone());
                self.finish_node(node.id, TaskNodeState::Failed)?;
                self.release_dependents(node.id)?;
                if let Some(target) = node.failure {
                    self.arm(target);
                    return Ok(());
                }
                return Err(error);
            }
        };

        let binding = self
            .graph
            .bindings
            .get(&node.id)
            .ok_or_else(|| format!("CTI CONDITION node {} has no binding", node.id))?;
        let output = if condition {
            b"true".as_slice()
        } else {
            b"false".as_slice()
        };
        let location = self.arena.push(output).map_err(|error| error.to_string())?;
        let slot = Slot::arena(SlotType::Bytes, location).map_err(|error| error.to_string())?;
        self.slots
            .set(binding.output_slot as usize, slot)
            .map_err(|error| error.to_string())?;
        self.output = output.to_vec();
        self.finish_node(node.id, TaskNodeState::Completed)?;
        let target = if condition {
            node.success
        } else {
            node.failure
        }
        .ok_or_else(|| format!("CTI CONDITION node {} has no selected branch", node.id))?;
        self.release_condition_target(node.id, target)
    }

    pub fn run_parallel(
        &mut self,
        cancelled: &AtomicBool,
        max_parallelism: usize,
        dispatch: impl Fn(&TaskGraphNode, &LoadedTaskImage, &[u8]) -> Result<Vec<u8>, String> + Sync,
    ) -> Result<Vec<u8>, String> {
        let result = self.run_parallel_inner(cancelled, max_parallelism, &dispatch);
        let mut cleanup_dispatch = |node: &TaskGraphNode, image: &LoadedTaskImage, input: &[u8]| {
            dispatch(node, image, input)
        };
        let cleanup = self.run_cleanup_scopes(&mut cleanup_dispatch);
        combine_cleanup_result(result, cleanup)
    }

    pub fn run(
        &mut self,
        cancelled: &AtomicBool,
        mut dispatch: impl FnMut(&TaskGraphNode, &LoadedTaskImage, &[u8]) -> Result<Vec<u8>, String>,
    ) -> Result<Vec<u8>, String> {
        let result = self.run_inner(cancelled, &mut dispatch);
        let cleanup = self.run_cleanup_scopes(&mut dispatch);
        combine_cleanup_result(result, cleanup)
    }

    fn run_cleanup_scopes(
        &mut self,
        dispatch: &mut impl FnMut(&TaskGraphNode, &LoadedTaskImage, &[u8]) -> Result<Vec<u8>, String>,
    ) -> Result<(), String> {
        if self.cleanup_executed {
            return Ok(());
        }
        self.cleanup_executed = true;
        let mut cleanup_nodes = self
            .graph
            .nodes
            .values()
            .filter(|node| node.kind == CtiNodeKind::Cleanup)
            .cloned()
            .collect::<Vec<_>>();
        cleanup_nodes.sort_by_key(|node| {
            std::cmp::Reverse(
                self.graph
                    .bindings
                    .get(&node.id)
                    .map(|binding| binding.cleanup_scope)
                    .unwrap_or(CTI_NO_CLEANUP_SCOPE),
            )
        });

        let mut failures = Vec::new();
        for node in cleanup_nodes {
            if matches!(
                self.node_states.get(&node.id),
                Some(TaskNodeState::Completed | TaskNodeState::Failed | TaskNodeState::Interrupted)
            ) {
                continue;
            }
            let Some(binding) = self.graph.bindings.get(&node.id) else {
                failures.push(format!("Cleanup node {} has no binding", node.id));
                continue;
            };
            let scope_id = binding.cleanup_scope;
            self.node_states.insert(node.id, TaskNodeState::Running);
            // Cleanup is best-effort across every scope. A panicking adapter
            // must be converted into a scoped failure so later cleanup nodes
            // still run and the TaskExecution can report its primary result.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                dispatch(&node, self.task.as_ref(), &scope_id.to_be_bytes())
            }));
            match result {
                Ok(Ok(_)) => self.finish_node(node.id, TaskNodeState::Completed)?,
                Ok(Err(error)) => {
                    self.finish_node(node.id, TaskNodeState::Failed)?;
                    failures.push(format!("cleanup scope {scope_id}: {error}"));
                }
                Err(_) => {
                    self.finish_node(node.id, TaskNodeState::Failed)?;
                    failures.push(format!(
                        "cleanup scope {scope_id}: cleanup adapter panicked"
                    ));
                }
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }

    fn input_for_node(&self, node: &TaskGraphNode) -> Result<Vec<u8>, String> {
        match self.graph.bindings.get(&node.id) {
            Some(binding) if binding.input_slot == CTI_NO_SLOT => {
                if node.dependencies.len() < 2 {
                    return Err(format!(
                        "CTI node {} uses multi-input binding with fewer than two dependencies",
                        node.id
                    ));
                }
                let mut entries = Vec::with_capacity(node.dependencies.len());
                for source_node in &node.dependencies {
                    let source_binding = self.graph.bindings.get(source_node).ok_or_else(|| {
                        format!("CTI multi-input source node {source_node} has no binding")
                    })?;
                    if source_binding.output_slot == CTI_NO_SLOT {
                        return Err(format!(
                            "CTI multi-input source node {source_node} has no output Slot"
                        ));
                    }
                    let source_slot = self
                        .slots
                        .get(source_binding.output_slot as usize)
                        .map_err(|error| error.to_string())?;
                    let bytes =
                        read_slot_bytes(&self.slots, &self.arena, source_binding.output_slot)?;
                    entries.push(CtiMultiInputEntry {
                        source_node: *source_node,
                        slot_type: source_slot.tag,
                        bytes,
                    });
                }
                CtiMultiInput { entries }
                    .encode()
                    .map_err(|error| error.to_string())
            }
            Some(binding) => read_slot_bytes(&self.slots, &self.arena, binding.input_slot),
            None => Ok(self.output.clone()),
        }
    }

    /// Execute the compiler DAG. A caller-provided trusted node adapter
    /// performs the actual WASM/Service/QuickDB/capability work. The graph
    /// runner never resolves host services or grants capabilities itself.
    /// Execute independent ready nodes concurrently. Dependencies are still
    /// released only after a node's result is committed, and output writes are
    /// committed in deterministic node-ID order after each parallel batch.
    fn run_parallel_inner(
        &mut self,
        cancelled: &AtomicBool,
        max_parallelism: usize,
        dispatch: impl Fn(&TaskGraphNode, &LoadedTaskImage, &[u8]) -> Result<Vec<u8>, String> + Sync,
    ) -> Result<Vec<u8>, String> {
        if max_parallelism == 0 {
            return Err("CTI parallelism must be at least one".into());
        }
        let max_parallelism = max_parallelism.min(64);
        let mut output_slots = BTreeSet::new();
        for node in self.graph.nodes.values() {
            if let Some(binding) = self.graph.bindings.get(&node.id) {
                if binding.output_slot != CTI_NO_SLOT && !output_slots.insert(binding.output_slot) {
                    return Err(format!(
                        "parallel CTI graph reuses output Slot {}",
                        binding.output_slot
                    ));
                }
            }
        }
        while !self.ready.is_empty() {
            let mut batch = Vec::new();
            while batch.len() < max_parallelism {
                let Some(id) = self.ready.pop_front() else {
                    break;
                };
                if self.node_states.get(&id) != Some(&TaskNodeState::Ready) {
                    return Err(format!("compiled CTI node {id} was scheduled twice"));
                }
                let node = self
                    .graph
                    .nodes
                    .get(&id)
                    .ok_or_else(|| format!("CTI node {id} disappeared"))?
                    .clone();
                if self.remaining_dependencies.get(&id).copied() != Some(0) {
                    return Err(format!(
                        "CTI scheduler queued node {id} before its dependencies completed"
                    ));
                }
                if matches!(node.kind, CtiNodeKind::Return | CtiNodeKind::Fail) {
                    if !batch.is_empty() {
                        self.ready.push_front(id);
                        break;
                    }
                    self.node_states.insert(id, TaskNodeState::Running);
                    match node.kind {
                        CtiNodeKind::Return => {
                            if let Some(error) = self.failure.take() {
                                self.finish_node(id, TaskNodeState::Failed)?;
                                return Err(error);
                            }
                            let output = match self.graph.bindings.get(&id) {
                                Some(binding) => {
                                    read_slot_bytes(&self.slots, &self.arena, binding.input_slot)?
                                }
                                None => self.output.clone(),
                            };
                            self.finish_node(id, TaskNodeState::Returned)?;
                            return Ok(output);
                        }
                        CtiNodeKind::Fail => {
                            self.finish_node(id, TaskNodeState::Failed)?;
                            return Err(self
                                .failure
                                .take()
                                .unwrap_or_else(|| "compiled CTI FAIL node reached".into()));
                        }
                        _ => unreachable!(),
                    }
                }

                if !self.interruption_routed {
                    if let Some(interruption) = detect_interruption(
                        cancelled.load(Ordering::Acquire),
                        Instant::now() >= self.deadline,
                    ) {
                        self.interruption_routed = true;
                        if let Some(target) = interruption.edge(&node) {
                            self.failure
                                .get_or_insert_with(|| interruption.message().to_string());
                            self.node_states.insert(id, TaskNodeState::Running);
                            self.finish_node(id, TaskNodeState::Interrupted)?;
                            self.release_dependents(id)?;
                            self.arm(target);
                            continue;
                        }
                        return Err(interruption.message().to_string());
                    }
                }
                if node.kind == CtiNodeKind::Condition {
                    if !batch.is_empty() {
                        self.ready.push_front(id);
                        break;
                    }
                    self.node_states.insert(id, TaskNodeState::Running);
                    self.execute_condition_node(&node)?;
                    continue;
                }
                self.node_states.insert(id, TaskNodeState::Running);
                let input = self.input_for_node(&node)?;
                batch.push((id, node, input));
            }

            if batch.is_empty() {
                continue;
            }
            batch.sort_by_key(|(id, _, _)| *id);
            let task = self.task.as_ref();
            let outputs = std::thread::scope(|scope| {
                let handles = batch
                    .iter()
                    .map(|(_, node, input)| {
                        let dispatch = &dispatch;
                        scope.spawn(move || dispatch(node, task, input))
                    })
                    .collect::<Vec<_>>();
                handles
                    .into_iter()
                    .map(|handle| match handle.join() {
                        Ok(result) => result,
                        Err(_) => Err("CTI parallel node adapter panicked".into()),
                    })
                    .collect::<Vec<_>>()
            });

            let interruption = if !self.interruption_routed {
                detect_interruption(
                    cancelled.load(Ordering::Acquire),
                    Instant::now() >= self.deadline,
                )
            } else {
                None
            };
            if let Some(interruption) = interruption {
                self.interruption_routed = true;
                self.failure
                    .get_or_insert_with(|| interruption.message().to_string());
                let mut missing_interruption_edge = false;
                for (id, node, _) in &batch {
                    self.finish_node(*id, TaskNodeState::Interrupted)?;
                    self.release_dependents(*id)?;
                    if let Some(target) = interruption.edge(node) {
                        self.arm(target);
                    } else {
                        missing_interruption_edge = true;
                    }
                }
                if missing_interruption_edge {
                    return Err(self
                        .failure
                        .take()
                        .unwrap_or_else(|| interruption.message().to_string()));
                }
                continue;
            }

            for (index, (id, node, _input)) in batch.iter().enumerate() {
                match &outputs[index] {
                    Ok(output) => {
                        if output.len() > container_ipc::MAX_EXECUTION_OUTPUT_BYTES {
                            return Err("Task output exceeds Controller IPC limit".into());
                        }
                        let output_slot = match self.graph.bindings.get(id) {
                            Some(binding) if binding.output_slot == CTI_NO_SLOT => {
                                if !output.is_empty() {
                                    return Err(
                                        "CTI node produced bytes without an output Slot".into()
                                    );
                                }
                                None
                            }
                            Some(binding) => Some(binding.output_slot),
                            None => Some(1),
                        };
                        if let Some(slot_index) = output_slot {
                            let location =
                                self.arena.push(output).map_err(|error| error.to_string())?;
                            let slot = Slot::arena(SlotType::Bytes, location)
                                .map_err(|error| error.to_string())?;
                            self.slots
                                .set(slot_index as usize, slot)
                                .map_err(|error| error.to_string())?;
                        }
                        self.output = output.clone();
                        self.finish_node(*id, TaskNodeState::Completed)?;
                        self.release_dependents(*id)?;
                        if let Some(next) = node.success {
                            self.arm(next);
                        }
                    }
                    Err(error) => {
                        self.failure.get_or_insert_with(|| error.clone());
                        self.finish_node(*id, TaskNodeState::Failed)?;
                        self.release_dependents(*id)?;
                        if let Some(target) = node.failure {
                            self.arm(target);
                        } else {
                            return Err(error.clone());
                        }
                    }
                }
            }
        }
        Err(self
            .failure
            .take()
            .unwrap_or_else(|| "compiled CTI graph became unschedulable".into()))
    }

    fn run_inner(
        &mut self,
        cancelled: &AtomicBool,
        dispatch: &mut impl FnMut(&TaskGraphNode, &LoadedTaskImage, &[u8]) -> Result<Vec<u8>, String>,
    ) -> Result<Vec<u8>, String> {
        while let Some(id) = self.ready.pop_front() {
            if self.node_states.get(&id) != Some(&TaskNodeState::Ready) {
                return Err(format!("compiled CTI node {id} was scheduled twice"));
            }
            self.node_states.insert(id, TaskNodeState::Running);
            let node = self
                .graph
                .nodes
                .get(&id)
                .ok_or_else(|| format!("CTI node {id} disappeared"))?
                .clone();
            if self.remaining_dependencies.get(&id).copied() != Some(0) {
                return Err(format!(
                    "CTI scheduler queued node {id} before its dependencies completed"
                ));
            }
            // Route cancellation/deadline through the compiler-declared edge.
            // Once routed, the handler path must be allowed to run even though
            // the cancellation flag remains set or the original deadline passed.
            if !self.interruption_routed {
                if let Some(interruption) = detect_interruption(
                    cancelled.load(Ordering::Acquire),
                    Instant::now() >= self.deadline,
                ) {
                    self.interruption_routed = true;
                    if let Some(target) = interruption.edge(&node) {
                        // The interrupted node is terminal for dependency purposes;
                        // its designated exceptional edge now owns continuation.
                        self.failure
                            .get_or_insert_with(|| interruption.message().to_string());
                        self.finish_node(id, TaskNodeState::Interrupted)?;
                        self.release_dependents(id)?;
                        self.arm(target);
                        continue;
                    }
                    self.finish_node(id, TaskNodeState::Interrupted)?;
                    return Err(self
                        .failure
                        .take()
                        .unwrap_or_else(|| interruption.message().to_string()));
                }
            }
            match node.kind {
                CtiNodeKind::Return => {
                    // Failure/cancellation handlers may perform cleanup before
                    // returning, but a terminal RETURN must never erase the
                    // pending error and publish a successful Task result.
                    if let Some(error) = self.failure.take() {
                        self.finish_node(id, TaskNodeState::Failed)?;
                        return Err(error);
                    }
                    let output = match self.graph.bindings.get(&id) {
                        Some(binding) => {
                            read_slot_bytes(&self.slots, &self.arena, binding.input_slot)?
                        }
                        None => self.output.clone(),
                    };
                    self.finish_node(id, TaskNodeState::Returned)?;
                    return Ok(output);
                }
                CtiNodeKind::Fail => {
                    self.finish_node(id, TaskNodeState::Failed)?;
                    return Err(self
                        .failure
                        .take()
                        .unwrap_or_else(|| "compiled CTI FAIL node reached".into()));
                }
                CtiNodeKind::Condition => self.execute_condition_node(&node)?,
                _kind => {
                    let input = self.input_for_node(&node)?;
                    let result = dispatch(&node, &self.task, &input).and_then(|output| {
                        if output.len() > container_ipc::MAX_EXECUTION_OUTPUT_BYTES {
                            Err("Task output exceeds Controller IPC limit".into())
                        } else {
                            Ok(output)
                        }
                    });

                    // A synchronous adapter cannot be preempted here, but an
                    // interruption raised while it was running must still use
                    // this node's exceptional edge before its success/failure
                    // result is committed.
                    if !self.interruption_routed {
                        if let Some(interruption) = detect_interruption(
                            cancelled.load(Ordering::Acquire),
                            Instant::now() >= self.deadline,
                        ) {
                            self.interruption_routed = true;
                            if let Some(target) = interruption.edge(&node) {
                                self.failure
                                    .get_or_insert_with(|| interruption.message().to_string());
                                self.finish_node(id, TaskNodeState::Interrupted)?;
                                self.release_dependents(id)?;
                                self.arm(target);
                                continue;
                            }
                            self.finish_node(id, TaskNodeState::Interrupted)?;
                            return Err(self
                                .failure
                                .take()
                                .unwrap_or_else(|| interruption.message().to_string()));
                        }
                    }

                    match result {
                        Ok(output) => {
                            // Do not publish a node's output until it has been
                            // staged successfully. A failure handler must see the
                            // last committed output, not bytes from a failed node.
                            let staged = (|| {
                                let output_slot = match self.graph.bindings.get(&id) {
                                    Some(binding) if binding.output_slot == CTI_NO_SLOT => {
                                        if !output.is_empty() {
                                            return Err(
                                                "CTI node produced bytes without an output Slot"
                                                    .into(),
                                            );
                                        }
                                        None
                                    }
                                    Some(binding) => Some(binding.output_slot),
                                    None => Some(1),
                                };
                                if let Some(slot_index) = output_slot {
                                    let location =
                                        self.arena.push(&output).map_err(|e| e.to_string())?;
                                    let slot = Slot::arena(SlotType::Bytes, location)
                                        .map_err(|e| e.to_string())?;
                                    self.slots
                                        .set(slot_index as usize, slot)
                                        .map_err(|e| e.to_string())?;
                                }
                                Ok::<(), String>(())
                            })();
                            match staged {
                                Ok(()) => {
                                    self.output = output;
                                    self.finish_node(id, TaskNodeState::Completed)?;
                                    self.release_dependents(id)?;
                                    if let Some(next) = node.success {
                                        self.arm(next);
                                    }
                                }
                                Err(error) => self.route_failure(id, &node, error)?,
                            }
                        }
                        Err(error) => self.route_failure(id, &node, error)?,
                    }
                }
            }
        }
        Err(self
            .failure
            .take()
            .unwrap_or_else(|| "compiled CTI execution terminated without RETURN".into()))
    }

    fn route_failure(
        &mut self,
        id: u32,
        node: &TaskGraphNode,
        error: String,
    ) -> Result<(), String> {
        self.finish_node(id, TaskNodeState::Failed)?;
        self.release_dependents(id)?;
        if let Some(next) = node.failure {
            self.failure.get_or_insert(error);
            self.arm(next);
            Ok(())
        } else {
            Err(self.failure.take().unwrap_or(error))
        }
    }

    fn finish_node(&mut self, id: u32, state: TaskNodeState) -> Result<(), String> {
        let current = self
            .node_states
            .get_mut(&id)
            .ok_or_else(|| format!("CTI node {id} has no runtime state"))?;
        if *current != TaskNodeState::Running {
            return Err(format!(
                "CTI node {id} completed from invalid state {current:?}"
            ));
        }
        *current = state;
        Ok(())
    }

    /// Activate a node through an outcome edge or a completed dependency.
    /// Activation and dependency satisfaction are separate: a node is queued
    /// only after it is activated AND every declared dependency is complete.
    fn arm(&mut self, id: u32) {
        if let Some(state) = self.node_states.get_mut(&id) {
            if *state == TaskNodeState::Pending {
                *state = TaskNodeState::Armed;
            }
        }
        self.queue_if_ready(id);
    }

    fn release_condition_target(
        &mut self,
        condition_id: u32,
        selected_target: u32,
    ) -> Result<(), String> {
        // A CONDITION has two control-flow edges but only one selected branch.
        // Release the condition dependency for that branch alone; releasing
        // every dependency successor would accidentally schedule both arms.
        if self
            .dependency_successors
            .get(&condition_id)
            .is_some_and(|dependents| dependents.contains(&selected_target))
        {
            let remaining = self
                .remaining_dependencies
                .get_mut(&selected_target)
                .ok_or_else(|| format!("CTI node {selected_target} has no dependency counter"))?;
            if *remaining == 0 {
                return Err(format!(
                    "CTI dependency counter underflow for node {selected_target}"
                ));
            }
            *remaining -= 1;
            if let Some(state) = self.node_states.get_mut(&selected_target) {
                if *state == TaskNodeState::Pending {
                    *state = TaskNodeState::Armed;
                }
            }
        }
        self.arm(selected_target);
        Ok(())
    }

    fn release_dependents(&mut self, completed_id: u32) -> Result<(), String> {
        let parent_succeeded =
            self.node_states.get(&completed_id) == Some(&TaskNodeState::Completed);
        let dependents = self
            .dependency_successors
            .get(&completed_id)
            .cloned()
            .unwrap_or_default();
        for dependent in dependents {
            let remaining = self
                .remaining_dependencies
                .get_mut(&dependent)
                .ok_or_else(|| format!("CTI node {dependent} has no dependency counter"))?;
            if *remaining == 0 {
                return Err(format!(
                    "CTI dependency counter underflow for node {dependent}"
                ));
            }
            *remaining -= 1;
            if parent_succeeded {
                if let Some(state) = self.node_states.get_mut(&dependent) {
                    if *state == TaskNodeState::Pending {
                        *state = TaskNodeState::Armed;
                    }
                }
            }
            self.queue_if_ready(dependent);
        }
        Ok(())
    }

    fn queue_if_ready(&mut self, id: u32) {
        let requires_successful_inputs = self
            .graph
            .bindings
            .get(&id)
            .is_some_and(|binding| binding.input_slot == CTI_NO_SLOT);
        let multi_parent_success = !requires_successful_inputs
            || self.graph.nodes.get(&id).is_some_and(|node| {
                node.dependencies
                    .iter()
                    .all(|parent| self.node_states.get(parent) == Some(&TaskNodeState::Completed))
            });
        let ready = self.node_states.get(&id) == Some(&TaskNodeState::Armed)
            && self.remaining_dependencies.get(&id).copied() == Some(0)
            && multi_parent_success;
        if ready {
            self.node_states.insert(id, TaskNodeState::Ready);
            self.ready.push_back(id);
        }
    }

    /// Admit the direct native ServiceCall graph emitted for a Service export.
    /// No capability slots are permitted on this path; those use the brokered
    /// capability adapter instead.
    pub fn is_supported_native_service_graph(&self) -> bool {
        self.capabilities.slots().is_empty() && self.graph.is_supported_native_service_graph()
    }

    /// A GRAPH v2 WASM chain is executable when every work node explicitly
    /// binds the shared embedded artifact and its own input/output slots. This
    /// path does not infer Service, QuickDB, or capability authority.
    pub fn is_supported_wasm_graph(&self) -> bool {
        if self.graph.graph_abi_version != CTI_GRAPH_ABI_VERSION {
            return false;
        }

        let mut wasm_nodes = BTreeSet::new();
        let mut fail_nodes = BTreeSet::new();
        let mut return_node = None;
        for node in self.graph.nodes.values() {
            match node.kind {
                CtiNodeKind::WasmBlock => {
                    if node.dependencies.len() > 1 {
                        return false;
                    }
                    let Some(binding) = self.graph.bindings.get(&node.id) else {
                        return false;
                    };
                    if binding.artifact_index != 0
                        || binding.entry_oid != 0
                        || binding.capability_slot != CTI_NO_SLOT
                        || binding.input_slot == CTI_NO_SLOT
                        || binding.output_slot == CTI_NO_SLOT
                        || binding.cleanup_scope != CTI_NO_CLEANUP_SCOPE
                    {
                        return false;
                    }
                    wasm_nodes.insert(node.id);
                }
                CtiNodeKind::Return => {
                    if node.dependencies.len() != 1
                        || node.success.is_some()
                        || node.failure.is_some()
                        || node.timeout.is_some()
                        || node.cancelled.is_some()
                        || return_node.replace(node.id).is_some()
                    {
                        return false;
                    }
                    let Some(binding) = self.graph.bindings.get(&node.id) else {
                        return false;
                    };
                    if binding.artifact_index != CTI_NO_ARTIFACT
                        || binding.entry_oid != 0
                        || binding.capability_slot != CTI_NO_SLOT
                        || binding.input_slot == CTI_NO_SLOT
                        || binding.output_slot != CTI_NO_SLOT
                        || binding.cleanup_scope != CTI_NO_CLEANUP_SCOPE
                    {
                        return false;
                    }
                }
                CtiNodeKind::Fail => {
                    if self.graph.bindings.contains_key(&node.id)
                        || !node.dependencies.is_empty()
                        || node.success.is_some()
                        || node.failure.is_some()
                        || node.timeout.is_some()
                        || node.cancelled.is_some()
                    {
                        return false;
                    }
                    fail_nodes.insert(node.id);
                }
                _ => return false,
            }
        }

        let Some(return_id) = return_node else {
            return false;
        };
        let Some(mut current) = self.graph.nodes[&return_id]
            .dependencies
            .iter()
            .next()
            .copied()
        else {
            return false;
        };
        let mut reverse_chain = Vec::with_capacity(wasm_nodes.len());
        let mut visited = BTreeSet::new();
        loop {
            let Some(node) = self.graph.nodes.get(&current) else {
                return false;
            };
            if node.kind != CtiNodeKind::WasmBlock || !visited.insert(current) {
                return false;
            }
            reverse_chain.push(current);
            match node.dependencies.len() {
                0 => break,
                1 => {
                    let Some(parent) = node.dependencies.iter().next().copied() else {
                        return false;
                    };
                    current = parent;
                }
                _ => return false,
            }
        }
        if visited != wasm_nodes {
            return false;
        }
        reverse_chain.reverse();
        if reverse_chain.first().copied() != Some(self.graph.entry)
            || reverse_chain.len() != wasm_nodes.len()
            || self.graph.nodes.len() != wasm_nodes.len() + fail_nodes.len() + 1
        {
            return false;
        }

        let mut referenced_fail_nodes = BTreeSet::new();
        for (index, node_id) in reverse_chain.iter().enumerate() {
            let node = &self.graph.nodes[node_id];
            let expected_success = reverse_chain.get(index + 1).copied().unwrap_or(return_id);
            if node.success != Some(expected_success) {
                return false;
            }
            for target in [node.failure, node.timeout, node.cancelled]
                .into_iter()
                .flatten()
            {
                if !fail_nodes.contains(&target) {
                    return false;
                }
                referenced_fail_nodes.insert(target);
            }
        }
        referenced_fail_nodes == fail_nodes
    }

    /// Admit GRAPH v2 nodes backed by the installed WASM, brokered Service,
    /// host-capability, QuickDB, condition, and cleanup adapters. Direct native
    /// OID ServiceCall nodes use the separate verified native-worker path;
    /// unsupported capability classes (including Storage) remain fail-closed.
    /// Fan-out is supported across admitted node kinds; multi-parent joins
    /// currently use the versioned source-typed bundle only for WASM nodes.
    pub fn is_supported_host_graph(&self) -> bool {
        if self.graph.graph_abi_version != CTI_GRAPH_ABI_VERSION {
            return false;
        }

        let mut work_nodes = BTreeSet::new();
        let mut fail_nodes = BTreeSet::new();
        let mut cleanup_scopes = BTreeSet::new();
        let mut quickdb_scopes = BTreeSet::new();
        let mut referenced_capabilities = BTreeSet::new();
        let mut output_slots = BTreeSet::new();
        let mut return_node = None;

        for node in self.graph.nodes.values() {
            match node.kind {
                CtiNodeKind::WasmBlock
                | CtiNodeKind::CapabilityCall
                | CtiNodeKind::ServiceCall
                | CtiNodeKind::QuickDb
                | CtiNodeKind::Condition => {
                    let Some(binding) = self.graph.bindings.get(&node.id) else {
                        return false;
                    };
                    let multi_input = node.dependencies.len() >= 2;
                    if (multi_input
                        && (binding.input_slot != CTI_NO_SLOT
                            || node.kind != CtiNodeKind::WasmBlock))
                        || (!multi_input && binding.input_slot == CTI_NO_SLOT)
                        || binding.output_slot == CTI_NO_SLOT
                        || (node.kind != CtiNodeKind::QuickDb
                            && binding.cleanup_scope != CTI_NO_CLEANUP_SCOPE)
                        || (node.kind == CtiNodeKind::QuickDb
                            && binding.cleanup_scope == CTI_NO_CLEANUP_SCOPE)
                        || !output_slots.insert(binding.output_slot)
                    {
                        return false;
                    }

                    match node.kind {
                        CtiNodeKind::WasmBlock => {
                            if binding.artifact_index != 0
                                || binding.entry_oid != 0
                                || binding.capability_slot != CTI_NO_SLOT
                            {
                                return false;
                            }
                        }
                        CtiNodeKind::CapabilityCall
                        | CtiNodeKind::ServiceCall
                        | CtiNodeKind::QuickDb => {
                            if binding.artifact_index != CTI_NO_ARTIFACT
                                || binding.entry_oid != 0
                                || binding.capability_slot == CTI_NO_SLOT
                            {
                                return false;
                            }
                            let Some(capability) = self
                                .capabilities
                                .slots()
                                .get(binding.capability_slot as usize)
                            else {
                                return false;
                            };
                            let valid_kind = match node.kind {
                                CtiNodeKind::CapabilityCall => matches!(
                                    capability.kind,
                                    CompiledCapabilityKind::PublicHttp
                                        | CompiledCapabilityKind::Video
                                ),
                                CtiNodeKind::ServiceCall => {
                                    capability.kind == CompiledCapabilityKind::Service
                                }
                                CtiNodeKind::QuickDb => {
                                    capability.kind == CompiledCapabilityKind::Service
                                        && capability.operation.starts_with("quickdb-")
                                        && binding.cleanup_scope != CTI_NO_CLEANUP_SCOPE
                                }
                                _ => false,
                            };
                            if !valid_kind {
                                return false;
                            }
                            referenced_capabilities.insert(binding.capability_slot);
                            if node.kind == CtiNodeKind::QuickDb {
                                quickdb_scopes.insert(binding.cleanup_scope);
                            }
                        }
                        CtiNodeKind::Condition => {
                            if binding.artifact_index != CTI_NO_ARTIFACT
                                || binding.entry_oid != 0
                                || binding.capability_slot != CTI_NO_SLOT
                                || multi_input
                                || node.success.is_none()
                                || node.failure.is_none()
                            {
                                return false;
                            }
                        }
                        _ => unreachable!(),
                    }
                    work_nodes.insert(node.id);
                }
                CtiNodeKind::Return => {
                    if node.dependencies.len() != 1
                        || node.success.is_some()
                        || node.failure.is_some()
                        || node.timeout.is_some()
                        || node.cancelled.is_some()
                        || return_node.replace(node.id).is_some()
                    {
                        return false;
                    }
                    let Some(binding) = self.graph.bindings.get(&node.id) else {
                        return false;
                    };
                    if binding.artifact_index != CTI_NO_ARTIFACT
                        || binding.entry_oid != 0
                        || binding.capability_slot != CTI_NO_SLOT
                        || binding.input_slot == CTI_NO_SLOT
                        || binding.output_slot != CTI_NO_SLOT
                        || binding.cleanup_scope != CTI_NO_CLEANUP_SCOPE
                    {
                        return false;
                    }
                }
                CtiNodeKind::Fail => {
                    if self.graph.bindings.contains_key(&node.id)
                        || !node.dependencies.is_empty()
                        || node.success.is_some()
                        || node.failure.is_some()
                        || node.timeout.is_some()
                        || node.cancelled.is_some()
                    {
                        return false;
                    }
                    fail_nodes.insert(node.id);
                }
                CtiNodeKind::Cleanup => {
                    let Some(binding) = self.graph.bindings.get(&node.id) else {
                        return false;
                    };
                    if !node.dependencies.is_empty()
                        || node.success.is_some()
                        || node.failure.is_some()
                        || node.timeout.is_some()
                        || node.cancelled.is_some()
                        || binding.artifact_index != CTI_NO_ARTIFACT
                        || binding.entry_oid != 0
                        || binding.capability_slot == CTI_NO_SLOT
                        || binding.input_slot != CTI_NO_SLOT
                        || binding.output_slot != CTI_NO_SLOT
                        || binding.cleanup_scope == CTI_NO_CLEANUP_SCOPE
                        || !cleanup_scopes.insert(binding.cleanup_scope)
                    {
                        return false;
                    }
                    let Some(capability) = self
                        .capabilities
                        .slots()
                        .get(binding.capability_slot as usize)
                    else {
                        return false;
                    };
                    if capability.kind != CompiledCapabilityKind::Service
                        || capability.operation != "cleanup"
                    {
                        return false;
                    }
                    referenced_capabilities.insert(binding.capability_slot);
                }
            }
        }

        if quickdb_scopes != cleanup_scopes {
            return false;
        }
        let all_capabilities = self
            .capabilities
            .slots()
            .iter()
            .map(|slot| slot.slot)
            .collect::<BTreeSet<_>>();
        let has_wasm_adapter = work_nodes
            .iter()
            .any(|id| self.graph.nodes[id].kind == CtiNodeKind::WasmBlock);
        if !has_wasm_adapter && referenced_capabilities != all_capabilities {
            return false;
        }
        let Some(return_id) = return_node else {
            return false;
        };
        let Some(return_parent) = self.graph.nodes[&return_id].dependencies.iter().next() else {
            return false;
        };
        let Some(parent_binding) = self.graph.bindings.get(return_parent) else {
            return false;
        };
        if self.graph.bindings[&return_id].input_slot != parent_binding.output_slot
            || !work_nodes.contains(&self.graph.entry)
            || !self.graph.nodes[&self.graph.entry].dependencies.is_empty()
            || self.graph.bindings[&self.graph.entry].input_slot != 0
        {
            return false;
        }
        for node_id in &work_nodes {
            let node = &self.graph.nodes[node_id];
            if node.dependencies.len() == 1 {
                let parent = node.dependencies.iter().next().unwrap();
                let Some(parent_binding) = self.graph.bindings.get(parent) else {
                    return false;
                };
                if self.graph.bindings[node_id].input_slot != parent_binding.output_slot {
                    return false;
                }
            }
        }

        // Every executable node must have a path to a Return or Fail terminal.
        // This rejects graphs that are reachable from entry but can strand the
        // scheduler after a branch or dependency completes.
        let mut reverse = self
            .graph
            .nodes
            .keys()
            .copied()
            .map(|id| (id, BTreeSet::new()))
            .collect::<BTreeMap<_, _>>();
        for node in self.graph.nodes.values() {
            for target in [node.success, node.failure, node.timeout, node.cancelled]
                .into_iter()
                .flatten()
            {
                reverse.get_mut(&target).unwrap().insert(node.id);
            }
            for dependency in &node.dependencies {
                reverse.get_mut(&node.id).unwrap().insert(*dependency);
            }
        }
        let mut can_finish = BTreeSet::new();
        let mut pending =
            VecDeque::from_iter(std::iter::once(return_id).chain(fail_nodes.iter().copied()));
        while let Some(id) = pending.pop_front() {
            if can_finish.insert(id) {
                pending.extend(reverse[&id].iter().copied());
            }
        }
        work_nodes.iter().all(|id| can_finish.contains(id))
    }

    /// Conservative standalone WASM path: exactly one WASM_BLOCK, one
    /// dependent RETURN, and optionally one shared FAIL target for all
    /// exceptional edges. No other graph node may be silently skipped.
    pub fn is_single_wasm_graph(&self) -> bool {
        let root = &self.graph.nodes[&self.graph.entry];
        if root.kind != CtiNodeKind::WasmBlock || !root.dependencies.is_empty() {
            return false;
        }
        let Some(success) = root.success else {
            return false;
        };
        let Some(return_node) = self.graph.nodes.get(&success) else {
            return false;
        };
        if return_node.kind != CtiNodeKind::Return
            || return_node.dependencies != BTreeSet::from([root.id])
            || return_node.success.is_some()
            || return_node.failure.is_some()
            || return_node.timeout.is_some()
            || return_node.cancelled.is_some()
        {
            return false;
        }

        let mut fail_target = None;
        for target in [root.failure, root.timeout, root.cancelled]
            .into_iter()
            .flatten()
        {
            if fail_target.is_some_and(|existing| existing != target) {
                return false;
            }
            let Some(fail_node) = self.graph.nodes.get(&target) else {
                return false;
            };
            if fail_node.kind != CtiNodeKind::Fail
                || !fail_node.dependencies.is_empty()
                || fail_node.success.is_some()
                || fail_node.failure.is_some()
                || fail_node.timeout.is_some()
                || fail_node.cancelled.is_some()
            {
                return false;
            }
            fail_target = Some(target);
        }

        let mut expected_nodes = BTreeSet::from([root.id, success]);
        if let Some(failure) = fail_target {
            expected_nodes.insert(failure);
        }
        self.graph.nodes.keys().copied().collect::<BTreeSet<_>>() == expected_nodes
    }
}

/// The native Service CTI adapter intentionally accepts only one direct
/// ServiceCall entry, its bound RETURN, and optional exceptional FAIL nodes.
/// This is the exact graph shape emitted for a native Service export; more
/// complex graphs must use the general CTI adapter rather than being skipped.
impl CompiledTaskGraph {
    pub fn is_supported_native_service_graph(&self) -> bool {
        if self.graph_abi_version != CTI_GRAPH_ABI_VERSION {
            return false;
        }

        let mut service_node = None;
        let mut return_node = None;
        let mut fail_nodes = BTreeSet::new();
        for node in self.nodes.values() {
            match node.kind {
                CtiNodeKind::ServiceCall => {
                    if service_node.replace(node.id).is_some() || !node.dependencies.is_empty() {
                        return false;
                    }
                    let Some(binding) = self.bindings.get(&node.id) else {
                        return false;
                    };
                    if binding.artifact_index != CTI_NO_ARTIFACT
                        || !(30_458..=u16::MAX).contains(&binding.entry_oid)
                        || binding.capability_slot != CTI_NO_SLOT
                        || binding.input_slot == CTI_NO_SLOT
                        || binding.output_slot == CTI_NO_SLOT
                        || binding.cleanup_scope != CTI_NO_CLEANUP_SCOPE
                    {
                        return false;
                    }
                }
                CtiNodeKind::Return => {
                    if return_node.replace(node.id).is_some()
                        || node.dependencies.len() != 1
                        || node.success.is_some()
                        || node.failure.is_some()
                        || node.timeout.is_some()
                        || node.cancelled.is_some()
                    {
                        return false;
                    }
                    let Some(binding) = self.bindings.get(&node.id) else {
                        return false;
                    };
                    if binding.artifact_index != CTI_NO_ARTIFACT
                        || binding.entry_oid != 0
                        || binding.capability_slot != CTI_NO_SLOT
                        || binding.input_slot == CTI_NO_SLOT
                        || binding.output_slot != CTI_NO_SLOT
                        || binding.cleanup_scope != CTI_NO_CLEANUP_SCOPE
                    {
                        return false;
                    }
                }
                CtiNodeKind::Fail => {
                    if self.bindings.contains_key(&node.id)
                        || !node.dependencies.is_empty()
                        || node.success.is_some()
                        || node.failure.is_some()
                        || node.timeout.is_some()
                        || node.cancelled.is_some()
                    {
                        return false;
                    }
                    fail_nodes.insert(node.id);
                }
                _ => return false,
            }
        }

        let (Some(service_id), Some(return_id)) = (service_node, return_node) else {
            return false;
        };
        let service = &self.nodes[&service_id];
        let returned = &self.nodes[&return_id];
        let Some(service_binding) = self.bindings.get(&service_id) else {
            return false;
        };
        let Some(return_binding) = self.bindings.get(&return_id) else {
            return false;
        };
        if self.entry != service_id
            || service.success != Some(return_id)
            || returned.dependencies != BTreeSet::from([service_id])
            || return_binding.input_slot != service_binding.output_slot
            || self.nodes.len() != 2 + fail_nodes.len()
        {
            return false;
        }

        let mut referenced_fail_nodes = BTreeSet::new();
        for target in [service.failure, service.timeout, service.cancelled]
            .into_iter()
            .flatten()
        {
            if !fail_nodes.contains(&target) {
                return false;
            }
            referenced_fail_nodes.insert(target);
        }
        referenced_fail_nodes == fail_nodes
    }
}

fn slot_layout(task: &LoadedTaskImage) -> Result<(usize, usize), String> {
    let image = task.image();
    let section = image
        .sections
        .iter()
        .find(|section| section.kind == CtiSectionKind::SlotLayout.code())
        .ok_or("CTI has no SLOT_LAYOUT section")?;
    let mut reader = Reader::new(&section.data);
    if reader.u16()? != CTI_PAYLOAD_VERSION || reader.u16()? != 0 {
        return Err("unsupported CTI SLOT_LAYOUT ABI".into());
    }
    let arena_limit = reader.u32()? as usize;
    let slot_count = reader.u16()? as usize;
    if reader.u16()? != 0
        || arena_limit == 0
        || arena_limit > container_ipc::CTI_MAX_ARENA_BYTES
        || !(2..=container_ipc::CTI_MAX_SLOTS).contains(&slot_count)
    {
        return Err("CTI SLOT_LAYOUT has invalid limits".into());
    }
    reader.finish()?;
    Ok((arena_limit, slot_count))
}

fn edge(value: u32) -> Option<u32> {
    if value == NO_EDGE {
        None
    } else {
        Some(value)
    }
}

struct Reader<'a> {
    data: &'a [u8],
    offset: usize,
}
impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .offset
            .checked_add(n)
            .ok_or("CTI section length overflow")?;
        let bytes = self
            .data
            .get(self.offset..end)
            .ok_or("truncated CTI section")?;
        self.offset = end;
        Ok(bytes)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(
            self.take(2)?.try_into().map_err(|_| "CTI u16 decode")?,
        ))
    }
    fn string(&mut self) -> Result<String, String> {
        let len = self.u32()? as usize;
        if len > 8192 {
            return Err("CTI string is too long".into());
        }
        let text = self.take(len)?;
        std::str::from_utf8(text)
            .map(str::to_owned)
            .map_err(|_| "CTI string is not UTF-8".into())
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(
            self.take(4)?.try_into().map_err(|_| "CTI u32 decode")?,
        ))
    }
    fn finish(&self) -> Result<(), String> {
        if self.offset == self.data.len() {
            Ok(())
        } else {
            Err("CTI section has trailing bytes".into())
        }
    }
}

#[cfg(test)]
mod interruption_tests {
    use super::*;
    use container_ipc::{CtiHeaderV1, CtiSection};
    use std::sync::Mutex;

    fn task_with_edges(
        timeout_edge: Option<u32>,
        cancelled_edge: Option<u32>,
        failure_edge: Option<u32>,
        terminal_kind: CtiNodeKind,
        dependency_cycle: bool,
    ) -> Arc<LoadedTaskImage> {
        let mut graph = Vec::new();
        graph.extend_from_slice(&CTI_PAYLOAD_VERSION.to_be_bytes());
        graph.extend_from_slice(&0u16.to_be_bytes());
        graph.extend_from_slice(&0u32.to_be_bytes());
        graph.extend_from_slice(&(if dependency_cycle { 3u32 } else { 2u32 }).to_be_bytes());

        // Keep the entry valid in both fixtures. The cycle fixture reaches a
        // separate pair of nodes whose scheduling dependencies point at each
        // other, so validation reaches the dependency-cycle check itself.
        graph.extend_from_slice(&0u32.to_be_bytes());
        graph.extend_from_slice(&(CtiNodeKind::WasmBlock as u16).to_be_bytes());
        graph.extend_from_slice(&0u16.to_be_bytes());
        graph.extend_from_slice(&(if dependency_cycle { 1u32 } else { NO_EDGE }).to_be_bytes());
        graph.extend_from_slice(&failure_edge.unwrap_or(NO_EDGE).to_be_bytes());
        graph.extend_from_slice(&timeout_edge.unwrap_or(NO_EDGE).to_be_bytes());
        graph.extend_from_slice(&cancelled_edge.unwrap_or(NO_EDGE).to_be_bytes());

        // The terminal node normally depends on the interrupted entry node.
        // In the cycle fixture it instead depends on node 2.
        graph.extend_from_slice(&1u32.to_be_bytes());
        graph.extend_from_slice(&(terminal_kind as u16).to_be_bytes());
        graph.extend_from_slice(&1u16.to_be_bytes());
        graph.extend_from_slice(&NO_EDGE.to_be_bytes());
        graph.extend_from_slice(&NO_EDGE.to_be_bytes());
        graph.extend_from_slice(&NO_EDGE.to_be_bytes());
        graph.extend_from_slice(&NO_EDGE.to_be_bytes());
        graph.extend_from_slice(&(if dependency_cycle { 2u32 } else { 0u32 }).to_be_bytes());

        if dependency_cycle {
            // Node 2 depends on node 1, completing a two-node dependency cycle.
            graph.extend_from_slice(&2u32.to_be_bytes());
            graph.extend_from_slice(&(CtiNodeKind::Fail as u16).to_be_bytes());
            graph.extend_from_slice(&1u16.to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            graph.extend_from_slice(&1u32.to_be_bytes());
        }

        let mut layout = Vec::new();
        layout.extend_from_slice(&CTI_PAYLOAD_VERSION.to_be_bytes());
        layout.extend_from_slice(&0u16.to_be_bytes());
        layout.extend_from_slice(&1024u32.to_be_bytes());
        layout.extend_from_slice(&2u16.to_be_bytes());
        layout.extend_from_slice(&0u16.to_be_bytes());

        let mut resource_policy = Vec::new();
        resource_policy.extend_from_slice(&CTI_PAYLOAD_VERSION.to_be_bytes());
        resource_policy.extend_from_slice(&0u16.to_be_bytes());
        resource_policy.extend_from_slice(&1024u32.to_be_bytes());
        resource_policy.extend_from_slice(&0u32.to_be_bytes());
        resource_policy.extend_from_slice(&0u64.to_be_bytes());

        Arc::new(LoadedTaskImage::from_test_image(
            container_ipc::ContainerTaskImage {
                header: CtiHeaderV1 {
                    flags: 0,
                    task_oid: 1,
                    capability_abi: 1,
                    entry_node: 0,
                    target_id: 0,
                    runtime_image_sha256: [0; 32],
                    task_semantic_sha256: [0; 32],
                },
                sections: vec![
                    CtiSection::required(CtiSectionKind::Graph, graph),
                    CtiSection::required(
                        CtiSectionKind::Capabilities,
                        [CTI_PAYLOAD_VERSION.to_be_bytes(), 0u16.to_be_bytes()].concat(),
                    ),
                    CtiSection::required(CtiSectionKind::SlotLayout, layout),
                    CtiSection::required(CtiSectionKind::ResourcePolicy, resource_policy),
                ],
            },
        ))
    }

    #[test]
    fn native_service_graph_requires_one_oid_call_and_bound_return() {
        let graph = CompiledTaskGraph {
            entry: 0,
            graph_abi_version: CTI_GRAPH_ABI_VERSION,
            nodes: BTreeMap::from([
                (
                    0,
                    TaskGraphNode {
                        id: 0,
                        kind: CtiNodeKind::ServiceCall,
                        dependencies: BTreeSet::new(),
                        success: Some(1),
                        failure: Some(2),
                        timeout: Some(2),
                        cancelled: Some(2),
                    },
                ),
                (
                    1,
                    TaskGraphNode {
                        id: 1,
                        kind: CtiNodeKind::Return,
                        dependencies: BTreeSet::from([0]),
                        success: None,
                        failure: None,
                        timeout: None,
                        cancelled: None,
                    },
                ),
                (
                    2,
                    TaskGraphNode {
                        id: 2,
                        kind: CtiNodeKind::Fail,
                        dependencies: BTreeSet::new(),
                        success: None,
                        failure: None,
                        timeout: None,
                        cancelled: None,
                    },
                ),
            ]),
            bindings: BTreeMap::from([
                (0, CtiNodeBinding::service_oid(30_458, 0, 1)),
                (1, CtiNodeBinding::return_from(1)),
            ]),
        };
        assert!(graph.is_supported_native_service_graph());

        let mut invalid_oid = graph.clone();
        invalid_oid.bindings.get_mut(&0).unwrap().entry_oid = 0;
        assert!(!invalid_oid.is_supported_native_service_graph());

        let mut invalid_return_slot = graph;
        invalid_return_slot.bindings.get_mut(&1).unwrap().input_slot = 0;
        assert!(!invalid_return_slot.is_supported_native_service_graph());
    }

    #[test]
    fn host_graph_adapter_accepts_only_supported_wasm_chain_without_capabilities() {
        let task = task_with_bound_wasm_chain();
        let execution =
            TaskExecution::new(task, b"", Duration::from_secs(1)).expect("valid test CTI");
        assert!(execution.is_supported_host_graph());
        assert!(execution.is_supported_wasm_graph());
    }

    fn task_with_cleanup_scope_graph() -> Arc<LoadedTaskImage> {
        let mut graph = Vec::new();
        graph.extend_from_slice(&CTI_GRAPH_ABI_VERSION.to_be_bytes());
        graph.extend_from_slice(&0u16.to_be_bytes());
        graph.extend_from_slice(&0u32.to_be_bytes());
        graph.extend_from_slice(&4u32.to_be_bytes());

        let mut write_node = |id: u32,
                              kind: CtiNodeKind,
                              dependencies: &[u32],
                              success: Option<u32>,
                              failure: Option<u32>,
                              timeout: Option<u32>,
                              cancelled: Option<u32>,
                              binding: Option<CtiNodeBinding>| {
            graph.extend_from_slice(&id.to_be_bytes());
            graph.extend_from_slice(&(kind as u16).to_be_bytes());
            graph.extend_from_slice(&(dependencies.len() as u16).to_be_bytes());
            graph.extend_from_slice(&success.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&failure.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&timeout.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&cancelled.unwrap_or(NO_EDGE).to_be_bytes());
            for dependency in dependencies {
                graph.extend_from_slice(&dependency.to_be_bytes());
            }
            match binding {
                Some(binding) => {
                    graph.push(1);
                    graph.push(0);
                    graph.extend_from_slice(&binding.artifact_index.to_be_bytes());
                    graph.extend_from_slice(&binding.entry_oid.to_be_bytes());
                    graph.extend_from_slice(&binding.capability_slot.to_be_bytes());
                    graph.extend_from_slice(&binding.input_slot.to_be_bytes());
                    graph.extend_from_slice(&binding.output_slot.to_be_bytes());
                    graph.extend_from_slice(&0u16.to_be_bytes());
                    graph.extend_from_slice(&binding.cleanup_scope.to_be_bytes());
                }
                None => graph.extend_from_slice(&[0; 18]),
            }
        };
        write_node(
            0,
            CtiNodeKind::QuickDb,
            &[],
            Some(1),
            Some(2),
            Some(2),
            Some(2),
            Some(CtiNodeBinding {
                artifact_index: CTI_NO_ARTIFACT,
                entry_oid: 0,
                capability_slot: 0,
                input_slot: 0,
                output_slot: 1,
                cleanup_scope: 7,
            }),
        );
        write_node(
            1,
            CtiNodeKind::Return,
            &[0],
            None,
            None,
            None,
            None,
            Some(CtiNodeBinding::return_from(1)),
        );
        write_node(2, CtiNodeKind::Fail, &[], None, None, None, None, None);
        write_node(
            3,
            CtiNodeKind::Cleanup,
            &[],
            None,
            None,
            None,
            None,
            Some(CtiNodeBinding {
                artifact_index: CTI_NO_ARTIFACT,
                entry_oid: 0,
                capability_slot: 1,
                input_slot: CTI_NO_SLOT,
                output_slot: CTI_NO_SLOT,
                cleanup_scope: 7,
            }),
        );

        let mut capabilities = Vec::new();
        capabilities.extend_from_slice(&CTI_PAYLOAD_VERSION.to_be_bytes());
        capabilities.extend_from_slice(&2u16.to_be_bytes());
        for (slot, node_kind, operation) in [
            (0u16, CtiNodeKind::QuickDb, "quickdb-mightContain"),
            (1u16, CtiNodeKind::Cleanup, "cleanup"),
        ] {
            capabilities.extend_from_slice(&slot.to_be_bytes());
            capabilities.extend_from_slice(&(node_kind as u16).to_be_bytes());
            capabilities.extend_from_slice(&4u16.to_be_bytes());
            for value in ["ready", operation] {
                capabilities.extend_from_slice(&(value.len() as u32).to_be_bytes());
                capabilities.extend_from_slice(value.as_bytes());
            }
            capabilities.extend_from_slice(&1u16.to_be_bytes());
            let source = "service:ready";
            capabilities.extend_from_slice(&(source.len() as u32).to_be_bytes());
            capabilities.extend_from_slice(source.as_bytes());
        }

        let layout = [
            CTI_PAYLOAD_VERSION.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
            1024u32.to_be_bytes().as_slice(),
            2u16.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
        ]
        .concat();
        let resource_policy = [
            CTI_PAYLOAD_VERSION.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
            1024u32.to_be_bytes().as_slice(),
            0u32.to_be_bytes().as_slice(),
            0u64.to_be_bytes().as_slice(),
        ]
        .concat();
        Arc::new(LoadedTaskImage::from_test_image(
            container_ipc::ContainerTaskImage {
                header: CtiHeaderV1 {
                    flags: 0,
                    task_oid: 1,
                    capability_abi: 1,
                    entry_node: 0,
                    target_id: 0,
                    runtime_image_sha256: [0; 32],
                    task_semantic_sha256: [0; 32],
                },
                sections: vec![
                    CtiSection::required(CtiSectionKind::Graph, graph),
                    CtiSection::required(CtiSectionKind::Capabilities, capabilities),
                    CtiSection::required(CtiSectionKind::SlotLayout, layout),
                    CtiSection::required(CtiSectionKind::ResourcePolicy, resource_policy),
                ],
            },
        ))
    }

    #[test]
    fn cleanup_scopes_run_after_success_and_failure() {
        let task = task_with_cleanup_scope_graph();
        let mut success = TaskExecution::new(Arc::clone(&task), b"[]", Duration::from_secs(1))
            .expect("valid cleanup CTI");
        assert!(success.is_supported_host_graph());
        let cleanup_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls = Arc::clone(&cleanup_calls);
        let output = success
            .run_parallel(&AtomicBool::new(false), 2, |node, _, input| {
                match node.kind {
                    CtiNodeKind::QuickDb => Ok(b"true".to_vec()),
                    CtiNodeKind::Cleanup => {
                        assert_eq!(input, &7u32.to_be_bytes());
                        calls.fetch_add(1, Ordering::Relaxed);
                        Ok(Vec::new())
                    }
                    other => Err(format!("unexpected dispatched node {other:?}")),
                }
            })
            .expect("successful graph should clean up");
        assert_eq!(output, b"true");
        assert_eq!(cleanup_calls.load(Ordering::Relaxed), 1);

        let mut failure =
            TaskExecution::new(task, b"[]", Duration::from_secs(1)).expect("valid cleanup CTI");
        let calls = Arc::clone(&cleanup_calls);
        let error = failure
            .run_parallel(&AtomicBool::new(false), 2, |node, _, input| {
                match node.kind {
                    CtiNodeKind::QuickDb => Err("QuickDB call failed".into()),
                    CtiNodeKind::Cleanup => {
                        assert_eq!(input, &7u32.to_be_bytes());
                        calls.fetch_add(1, Ordering::Relaxed);
                        Ok(Vec::new())
                    }
                    other => Err(format!("unexpected dispatched node {other:?}")),
                }
            })
            .unwrap_err();
        assert_eq!(error, "QuickDB call failed");
        assert_eq!(cleanup_calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn cleanup_adapter_panic_does_not_prevent_later_scope_cleanup() {
        let task = task_with_cleanup_scope_graph();
        let mut execution =
            TaskExecution::new(task, b"[]", Duration::from_secs(1)).expect("valid cleanup CTI");
        // Add a second terminal cleanup hook with a higher scope ID so it runs
        // first and exercises the panic boundary before scope 7 is attempted.
        execution.graph.nodes.insert(
            4,
            TaskGraphNode {
                id: 4,
                kind: CtiNodeKind::Cleanup,
                dependencies: BTreeSet::new(),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
        );
        execution.graph.bindings.insert(
            4,
            CtiNodeBinding {
                artifact_index: CTI_NO_ARTIFACT,
                entry_oid: 0,
                capability_slot: 1,
                input_slot: CTI_NO_SLOT,
                output_slot: CTI_NO_SLOT,
                cleanup_scope: 8,
            },
        );
        execution.node_states.insert(4, TaskNodeState::Pending);

        let later_scope_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls = Arc::clone(&later_scope_calls);
        let error = execution
            .run_parallel(&AtomicBool::new(false), 2, |node, _, input| {
                match node.kind {
                    CtiNodeKind::QuickDb => Ok(b"true".to_vec()),
                    CtiNodeKind::Cleanup if input == 8u32.to_be_bytes() => {
                        panic!("simulated cleanup adapter panic")
                    }
                    CtiNodeKind::Cleanup => {
                        calls.fetch_add(1, Ordering::Relaxed);
                        Ok(Vec::new())
                    }
                    other => Err(format!("unexpected dispatched node {other:?}")),
                }
            })
            .expect_err("cleanup adapter panic must fail the task result");
        assert_eq!(
            error,
            "CTI cleanup failed: cleanup scope 8: cleanup adapter panicked"
        );
        assert_eq!(later_scope_calls.load(Ordering::Relaxed), 1);
        assert_eq!(execution.node_states[&4], TaskNodeState::Failed);
        assert_eq!(execution.node_states[&3], TaskNodeState::Completed);
    }

    fn task_with_service_capability_graph(
        node_kind: CtiNodeKind,
        operation: &str,
    ) -> Arc<LoadedTaskImage> {
        let mut graph = Vec::new();
        graph.extend_from_slice(&CTI_GRAPH_ABI_VERSION.to_be_bytes());
        graph.extend_from_slice(&0u16.to_be_bytes());
        graph.extend_from_slice(&0u32.to_be_bytes());
        graph.extend_from_slice(&3u32.to_be_bytes());

        let mut write_node = |id: u32,
                              kind: CtiNodeKind,
                              dependencies: &[u32],
                              success: Option<u32>,
                              failure: Option<u32>,
                              timeout: Option<u32>,
                              cancelled: Option<u32>,
                              binding: Option<CtiNodeBinding>| {
            graph.extend_from_slice(&id.to_be_bytes());
            graph.extend_from_slice(&(kind as u16).to_be_bytes());
            graph.extend_from_slice(&(dependencies.len() as u16).to_be_bytes());
            graph.extend_from_slice(&success.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&failure.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&timeout.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&cancelled.unwrap_or(NO_EDGE).to_be_bytes());
            for dependency in dependencies {
                graph.extend_from_slice(&dependency.to_be_bytes());
            }
            match binding {
                Some(binding) => {
                    graph.push(1);
                    graph.push(0);
                    graph.extend_from_slice(&binding.artifact_index.to_be_bytes());
                    graph.extend_from_slice(&binding.entry_oid.to_be_bytes());
                    graph.extend_from_slice(&binding.capability_slot.to_be_bytes());
                    graph.extend_from_slice(&binding.input_slot.to_be_bytes());
                    graph.extend_from_slice(&binding.output_slot.to_be_bytes());
                    graph.extend_from_slice(&0u16.to_be_bytes());
                    graph.extend_from_slice(&binding.cleanup_scope.to_be_bytes());
                }
                None => graph.extend_from_slice(&[0; 18]),
            }
        };
        write_node(
            0,
            node_kind,
            &[],
            Some(1),
            Some(2),
            Some(2),
            Some(2),
            Some(CtiNodeBinding::service_capability(0, 0, 1)),
        );
        write_node(
            1,
            CtiNodeKind::Return,
            &[0],
            None,
            None,
            None,
            None,
            Some(CtiNodeBinding::return_from(1)),
        );
        write_node(2, CtiNodeKind::Fail, &[], None, None, None, None, None);

        let mut capabilities = Vec::new();
        capabilities.extend_from_slice(&CTI_PAYLOAD_VERSION.to_be_bytes());
        capabilities.extend_from_slice(&1u16.to_be_bytes());
        capabilities.extend_from_slice(&0u16.to_be_bytes());
        capabilities.extend_from_slice(&(node_kind as u16).to_be_bytes());
        capabilities.extend_from_slice(&4u16.to_be_bytes());
        for value in ["ready", operation] {
            capabilities.extend_from_slice(&(value.len() as u32).to_be_bytes());
            capabilities.extend_from_slice(value.as_bytes());
        }
        capabilities.extend_from_slice(&1u16.to_be_bytes());
        let source = "service:ready";
        capabilities.extend_from_slice(&(source.len() as u32).to_be_bytes());
        capabilities.extend_from_slice(source.as_bytes());

        let layout = [
            CTI_PAYLOAD_VERSION.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
            1024u32.to_be_bytes().as_slice(),
            2u16.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
        ]
        .concat();
        let resource_policy = [
            CTI_PAYLOAD_VERSION.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
            1024u32.to_be_bytes().as_slice(),
            0u32.to_be_bytes().as_slice(),
            0u64.to_be_bytes().as_slice(),
        ]
        .concat();
        Arc::new(LoadedTaskImage::from_test_image(
            container_ipc::ContainerTaskImage {
                header: CtiHeaderV1 {
                    flags: 0,
                    task_oid: 1,
                    capability_abi: 1,
                    entry_node: 0,
                    target_id: 0,
                    runtime_image_sha256: [0; 32],
                    task_semantic_sha256: [0; 32],
                },
                sections: vec![
                    CtiSection::required(CtiSectionKind::Graph, graph),
                    CtiSection::required(CtiSectionKind::Capabilities, capabilities),
                    CtiSection::required(CtiSectionKind::SlotLayout, layout),
                    CtiSection::required(CtiSectionKind::ResourcePolicy, resource_policy),
                ],
            },
        ))
    }

    #[test]
    fn service_oid_capability_graph_is_admitted_and_returns_the_broker_payload() {
        let task = task_with_service_capability_graph(CtiNodeKind::ServiceCall, "oid-30458");
        let mut execution = TaskExecution::new(task, b"[]", Duration::from_secs(1)).unwrap();
        assert!(execution.is_supported_host_graph());
        let output = execution
            .run_parallel(&AtomicBool::new(false), 2, |node, _, input| {
                assert_eq!(node.kind, CtiNodeKind::ServiceCall);
                assert_eq!(input, b"[]");
                Ok(b"true".to_vec())
            })
            .unwrap();
        assert_eq!(output, b"true");
    }

    fn task_with_parallel_cancellation_edges() -> Arc<LoadedTaskImage> {
        let mut graph = Vec::new();
        graph.extend_from_slice(&CTI_GRAPH_ABI_VERSION.to_be_bytes());
        graph.extend_from_slice(&0u16.to_be_bytes());
        graph.extend_from_slice(&0u32.to_be_bytes());
        graph.extend_from_slice(&5u32.to_be_bytes());

        let mut write_node = |id: u32,
                              kind: CtiNodeKind,
                              dependencies: &[u32],
                              success: Option<u32>,
                              cancelled: Option<u32>,
                              binding: Option<CtiNodeBinding>| {
            graph.extend_from_slice(&id.to_be_bytes());
            graph.extend_from_slice(&(kind as u16).to_be_bytes());
            graph.extend_from_slice(&(dependencies.len() as u16).to_be_bytes());
            graph.extend_from_slice(&success.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            graph.extend_from_slice(&cancelled.unwrap_or(NO_EDGE).to_be_bytes());
            for dependency in dependencies {
                graph.extend_from_slice(&dependency.to_be_bytes());
            }
            match binding {
                Some(binding) => {
                    graph.push(1);
                    graph.push(0);
                    graph.extend_from_slice(&binding.artifact_index.to_be_bytes());
                    graph.extend_from_slice(&binding.entry_oid.to_be_bytes());
                    graph.extend_from_slice(&binding.capability_slot.to_be_bytes());
                    graph.extend_from_slice(&binding.input_slot.to_be_bytes());
                    graph.extend_from_slice(&binding.output_slot.to_be_bytes());
                    graph.extend_from_slice(&0u16.to_be_bytes());
                    graph.extend_from_slice(&binding.cleanup_scope.to_be_bytes());
                }
                None => graph.extend_from_slice(&[0; 18]),
            }
        };
        write_node(
            0,
            CtiNodeKind::WasmBlock,
            &[],
            None,
            None,
            Some(CtiNodeBinding::wasm(0, 0, 1)),
        );
        write_node(
            1,
            CtiNodeKind::WasmBlock,
            &[0],
            Some(4),
            Some(3),
            Some(CtiNodeBinding::wasm(0, 1, 2)),
        );
        write_node(
            2,
            CtiNodeKind::WasmBlock,
            &[0],
            Some(4),
            Some(3),
            Some(CtiNodeBinding::wasm(0, 1, 3)),
        );
        write_node(3, CtiNodeKind::Fail, &[], None, None, None);
        write_node(
            4,
            CtiNodeKind::Return,
            &[1],
            None,
            None,
            Some(CtiNodeBinding::return_from(2)),
        );

        let layout = [
            CTI_PAYLOAD_VERSION.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
            1024u32.to_be_bytes().as_slice(),
            4u16.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
        ]
        .concat();
        let resource_policy = [
            CTI_PAYLOAD_VERSION.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
            1024u32.to_be_bytes().as_slice(),
            0u32.to_be_bytes().as_slice(),
            0u64.to_be_bytes().as_slice(),
        ]
        .concat();
        Arc::new(LoadedTaskImage::from_test_image(
            container_ipc::ContainerTaskImage {
                header: CtiHeaderV1 {
                    flags: 0,
                    task_oid: 1,
                    capability_abi: 1,
                    entry_node: 0,
                    target_id: 0,
                    runtime_image_sha256: [0; 32],
                    task_semantic_sha256: [0; 32],
                },
                sections: vec![
                    CtiSection::required(CtiSectionKind::Graph, graph),
                    CtiSection::required(
                        CtiSectionKind::Capabilities,
                        [CTI_PAYLOAD_VERSION.to_be_bytes(), 0u16.to_be_bytes()].concat(),
                    ),
                    CtiSection::required(CtiSectionKind::SlotLayout, layout),
                    CtiSection::required(CtiSectionKind::ResourcePolicy, resource_policy),
                ],
            },
        ))
    }

    #[test]
    fn parallel_cancellation_interrupts_every_node_in_the_in_flight_batch() {
        use std::sync::Barrier;

        let task = task_with_parallel_cancellation_edges();
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(1)).unwrap();
        assert!(execution.is_supported_host_graph());

        let cancelled = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(Barrier::new(2));
        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let cancelled_for_dispatch = Arc::clone(&cancelled);
        let barrier_for_dispatch = Arc::clone(&barrier);
        let dispatched_for_dispatch = Arc::clone(&dispatched);

        let error = execution
            .run_parallel(&cancelled, 2, move |node, _, input| {
                dispatched_for_dispatch.lock().unwrap().push(node.id);
                if matches!(node.id, 1 | 2) {
                    barrier_for_dispatch.wait();
                    cancelled_for_dispatch.store(true, Ordering::Release);
                }
                Ok(input.to_vec())
            })
            .unwrap_err();

        assert_eq!(error, "Task execution cancelled");
        assert_eq!(
            dispatched
                .lock()
                .unwrap()
                .iter()
                .copied()
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([0, 1, 2])
        );
        assert_eq!(execution.node_states[&1], TaskNodeState::Interrupted);
        assert_eq!(execution.node_states[&2], TaskNodeState::Interrupted);
        assert_eq!(execution.node_states[&3], TaskNodeState::Failed);
        assert_eq!(execution.node_states[&4], TaskNodeState::Pending);
    }

    fn task_with_condition_graph() -> Arc<LoadedTaskImage> {
        let mut graph = Vec::new();
        graph.extend_from_slice(&CTI_GRAPH_ABI_VERSION.to_be_bytes());
        graph.extend_from_slice(&0u16.to_be_bytes());
        graph.extend_from_slice(&0u32.to_be_bytes());
        graph.extend_from_slice(&6u32.to_be_bytes());

        let mut write_node = |id: u32,
                              kind: CtiNodeKind,
                              dependencies: &[u32],
                              success: Option<u32>,
                              failure: Option<u32>,
                              binding: Option<CtiNodeBinding>| {
            graph.extend_from_slice(&id.to_be_bytes());
            graph.extend_from_slice(&(kind as u16).to_be_bytes());
            graph.extend_from_slice(&(dependencies.len() as u16).to_be_bytes());
            graph.extend_from_slice(&success.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&failure.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            for dependency in dependencies {
                graph.extend_from_slice(&dependency.to_be_bytes());
            }
            match binding {
                Some(binding) => {
                    graph.push(1);
                    graph.push(0);
                    graph.extend_from_slice(&binding.artifact_index.to_be_bytes());
                    graph.extend_from_slice(&binding.entry_oid.to_be_bytes());
                    graph.extend_from_slice(&binding.capability_slot.to_be_bytes());
                    graph.extend_from_slice(&binding.input_slot.to_be_bytes());
                    graph.extend_from_slice(&binding.output_slot.to_be_bytes());
                    graph.extend_from_slice(&0u16.to_be_bytes());
                    graph.extend_from_slice(&binding.cleanup_scope.to_be_bytes());
                }
                None => graph.extend_from_slice(&[0; 18]),
            }
        };
        write_node(
            0,
            CtiNodeKind::WasmBlock,
            &[],
            Some(1),
            None,
            Some(CtiNodeBinding::wasm(0, 0, 1)),
        );
        write_node(
            1,
            CtiNodeKind::Condition,
            &[0],
            Some(2),
            Some(3),
            Some(CtiNodeBinding {
                artifact_index: CTI_NO_ARTIFACT,
                entry_oid: 0,
                capability_slot: CTI_NO_SLOT,
                input_slot: 1,
                output_slot: 2,
                cleanup_scope: CTI_NO_CLEANUP_SCOPE,
            }),
        );
        write_node(
            2,
            CtiNodeKind::WasmBlock,
            &[1],
            Some(5),
            None,
            Some(CtiNodeBinding::wasm(0, 2, 3)),
        );
        write_node(
            3,
            CtiNodeKind::WasmBlock,
            &[1],
            Some(4),
            None,
            Some(CtiNodeBinding::wasm(0, 2, 4)),
        );
        write_node(4, CtiNodeKind::Fail, &[], None, None, None);
        write_node(
            5,
            CtiNodeKind::Return,
            &[2],
            None,
            None,
            Some(CtiNodeBinding::return_from(3)),
        );

        let layout = [
            CTI_PAYLOAD_VERSION.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
            1024u32.to_be_bytes().as_slice(),
            5u16.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
        ]
        .concat();
        let resource_policy = [
            CTI_PAYLOAD_VERSION.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
            1024u32.to_be_bytes().as_slice(),
            0u32.to_be_bytes().as_slice(),
            0u64.to_be_bytes().as_slice(),
        ]
        .concat();
        Arc::new(LoadedTaskImage::from_test_image(
            container_ipc::ContainerTaskImage {
                header: CtiHeaderV1 {
                    flags: 0,
                    task_oid: 1,
                    capability_abi: 1,
                    entry_node: 0,
                    target_id: 0,
                    runtime_image_sha256: [0; 32],
                    task_semantic_sha256: [0; 32],
                },
                sections: vec![
                    CtiSection::required(CtiSectionKind::Graph, graph),
                    CtiSection::required(
                        CtiSectionKind::Capabilities,
                        [CTI_PAYLOAD_VERSION.to_be_bytes(), 0u16.to_be_bytes()].concat(),
                    ),
                    CtiSection::required(CtiSectionKind::SlotLayout, layout),
                    CtiSection::required(CtiSectionKind::ResourcePolicy, resource_policy),
                ],
            },
        ))
    }

    #[test]
    fn condition_nodes_route_true_and_false_edges_without_dispatching_wasm() {
        let task = task_with_condition_graph();
        let mut true_execution =
            TaskExecution::new(Arc::clone(&task), b"true", Duration::from_secs(1)).unwrap();
        assert!(true_execution.is_supported_host_graph());
        let true_seen = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&true_seen);
        let true_output = true_execution
            .run_parallel(&AtomicBool::new(false), 2, |node, _, input| {
                seen.lock().unwrap().push(node.id);
                match node.id {
                    0 | 2 | 3 => Ok(input.to_vec()),
                    other => Err(format!("unexpected dispatched node {other}")),
                }
            })
            .unwrap();
        assert_eq!(true_output, b"true");
        assert_eq!(*true_seen.lock().unwrap(), vec![0, 2]);

        let mut false_execution =
            TaskExecution::new(task, b"false", Duration::from_secs(1)).unwrap();
        let false_seen = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&false_seen);
        let error = false_execution
            .run_parallel(&AtomicBool::new(false), 2, |node, _, input| {
                seen.lock().unwrap().push(node.id);
                match node.id {
                    0 | 2 | 3 => Ok(input.to_vec()),
                    other => Err(format!("unexpected dispatched node {other}")),
                }
            })
            .unwrap_err();
        assert_eq!(error, "compiled CTI FAIL node reached");
        assert_eq!(*false_seen.lock().unwrap(), vec![0, 3]);
    }

    fn task_with_multi_input_join() -> Arc<LoadedTaskImage> {
        let mut graph = Vec::new();
        graph.extend_from_slice(&CTI_GRAPH_ABI_VERSION.to_be_bytes());
        graph.extend_from_slice(&0u16.to_be_bytes());
        graph.extend_from_slice(&0u32.to_be_bytes());
        graph.extend_from_slice(&5u32.to_be_bytes());

        let mut write_node = |id: u32,
                              kind: CtiNodeKind,
                              dependencies: &[u32],
                              success: Option<u32>,
                              binding: Option<CtiNodeBinding>| {
            graph.extend_from_slice(&id.to_be_bytes());
            graph.extend_from_slice(&(kind as u16).to_be_bytes());
            graph.extend_from_slice(&(dependencies.len() as u16).to_be_bytes());
            graph.extend_from_slice(&success.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            for dependency in dependencies {
                graph.extend_from_slice(&dependency.to_be_bytes());
            }
            match binding {
                Some(binding) => {
                    graph.push(1);
                    graph.push(0);
                    graph.extend_from_slice(&binding.artifact_index.to_be_bytes());
                    graph.extend_from_slice(&binding.entry_oid.to_be_bytes());
                    graph.extend_from_slice(&binding.capability_slot.to_be_bytes());
                    graph.extend_from_slice(&binding.input_slot.to_be_bytes());
                    graph.extend_from_slice(&binding.output_slot.to_be_bytes());
                    graph.extend_from_slice(&0u16.to_be_bytes());
                    graph.extend_from_slice(&binding.cleanup_scope.to_be_bytes());
                }
                None => graph.extend_from_slice(&[0; 18]),
            }
        };
        write_node(
            0,
            CtiNodeKind::WasmBlock,
            &[],
            None,
            Some(CtiNodeBinding::wasm(0, 0, 1)),
        );
        write_node(
            1,
            CtiNodeKind::WasmBlock,
            &[0],
            None,
            Some(CtiNodeBinding::wasm(0, 1, 2)),
        );
        write_node(
            2,
            CtiNodeKind::WasmBlock,
            &[0],
            None,
            Some(CtiNodeBinding::wasm(0, 1, 3)),
        );
        write_node(
            3,
            CtiNodeKind::WasmBlock,
            &[1, 2],
            Some(4),
            Some(CtiNodeBinding::wasm(0, CTI_NO_SLOT, 4)),
        );
        write_node(
            4,
            CtiNodeKind::Return,
            &[3],
            None,
            Some(CtiNodeBinding::return_from(4)),
        );

        let layout = [
            CTI_PAYLOAD_VERSION.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
            1024u32.to_be_bytes().as_slice(),
            5u16.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
        ]
        .concat();
        let resource_policy = [
            CTI_PAYLOAD_VERSION.to_be_bytes().as_slice(),
            0u16.to_be_bytes().as_slice(),
            1024u32.to_be_bytes().as_slice(),
            0u32.to_be_bytes().as_slice(),
            0u64.to_be_bytes().as_slice(),
        ]
        .concat();
        Arc::new(LoadedTaskImage::from_test_image(
            container_ipc::ContainerTaskImage {
                header: CtiHeaderV1 {
                    flags: 0,
                    task_oid: 1,
                    capability_abi: 1,
                    entry_node: 0,
                    target_id: 0,
                    runtime_image_sha256: [0; 32],
                    task_semantic_sha256: [0; 32],
                },
                sections: vec![
                    CtiSection::required(CtiSectionKind::Graph, graph),
                    CtiSection::required(
                        CtiSectionKind::Capabilities,
                        [CTI_PAYLOAD_VERSION.to_be_bytes(), 0u16.to_be_bytes()].concat(),
                    ),
                    CtiSection::required(CtiSectionKind::SlotLayout, layout),
                    CtiSection::required(CtiSectionKind::ResourcePolicy, resource_policy),
                ],
            },
        ))
    }

    #[test]
    fn failed_dependency_does_not_release_a_multi_parent_join() {
        let task = task_with_multi_input_join();
        let mut execution =
            TaskExecution::new(task, b"", Duration::from_secs(1)).expect("valid join CTI");
        execution.node_states.insert(1, TaskNodeState::Running);
        execution
            .finish_node(1, TaskNodeState::Failed)
            .expect("node transition");
        execution
            .release_dependents(1)
            .expect("failed dependency must not release dependents");
        assert_eq!(execution.remaining_dependencies.get(&3), Some(&1));
        assert_eq!(execution.node_states.get(&3), Some(&TaskNodeState::Pending));
        assert!(!execution.ready.contains(&3));
    }

    #[test]
    fn multi_parent_join_receives_a_versioned_source_typed_bundle() {
        let task = task_with_multi_input_join();
        let mut execution =
            TaskExecution::new(task, b"", Duration::from_secs(1)).expect("valid join CTI");
        let output = execution
            .run_parallel(&AtomicBool::new(false), 2, |node, _, input| match node.id {
                0 => Ok(b"root".to_vec()),
                1 => Ok(b"left".to_vec()),
                2 => Ok(b"right".to_vec()),
                3 => {
                    let bundle = CtiMultiInput::decode(input).map_err(|error| error.to_string())?;
                    assert_eq!(
                        bundle.entries,
                        vec![
                            CtiMultiInputEntry {
                                source_node: 1,
                                slot_type: SlotType::Bytes,
                                bytes: b"left".to_vec(),
                            },
                            CtiMultiInputEntry {
                                source_node: 2,
                                slot_type: SlotType::Bytes,
                                bytes: b"right".to_vec(),
                            },
                        ]
                    );
                    Ok(b"joined".to_vec())
                }
                other => Err(format!("unexpected node {other}")),
            })
            .unwrap();
        assert_eq!(output, b"joined");
    }

    fn task_with_bound_wasm_chain() -> Arc<LoadedTaskImage> {
        let mut graph = Vec::new();
        graph.extend_from_slice(&CTI_GRAPH_ABI_VERSION.to_be_bytes());
        graph.extend_from_slice(&0u16.to_be_bytes());
        graph.extend_from_slice(&0u32.to_be_bytes());
        graph.extend_from_slice(&3u32.to_be_bytes());

        let mut write_node = |id: u32,
                              kind: CtiNodeKind,
                              dependencies: &[u32],
                              success: Option<u32>,
                              binding: Option<CtiNodeBinding>| {
            graph.extend_from_slice(&id.to_be_bytes());
            graph.extend_from_slice(&(kind as u16).to_be_bytes());
            graph.extend_from_slice(&(dependencies.len() as u16).to_be_bytes());
            graph.extend_from_slice(&success.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            graph.extend_from_slice(&NO_EDGE.to_be_bytes());
            for dependency in dependencies {
                graph.extend_from_slice(&dependency.to_be_bytes());
            }
            match binding {
                Some(binding) => {
                    graph.push(1);
                    graph.push(0);
                    graph.extend_from_slice(&binding.artifact_index.to_be_bytes());
                    graph.extend_from_slice(&binding.entry_oid.to_be_bytes());
                    graph.extend_from_slice(&binding.capability_slot.to_be_bytes());
                    graph.extend_from_slice(&binding.input_slot.to_be_bytes());
                    graph.extend_from_slice(&binding.output_slot.to_be_bytes());
                    graph.extend_from_slice(&0u16.to_be_bytes());
                    graph.extend_from_slice(&binding.cleanup_scope.to_be_bytes());
                }
                None => graph.extend_from_slice(&[0; 18]),
            }
        };
        write_node(
            0,
            CtiNodeKind::WasmBlock,
            &[],
            Some(1),
            Some(CtiNodeBinding::wasm(0, 0, 1)),
        );
        write_node(
            1,
            CtiNodeKind::WasmBlock,
            &[0],
            Some(2),
            Some(CtiNodeBinding::wasm(0, 1, 2)),
        );
        write_node(
            2,
            CtiNodeKind::Return,
            &[1],
            None,
            Some(CtiNodeBinding::return_from(2)),
        );

        let mut layout = Vec::new();
        layout.extend_from_slice(&CTI_PAYLOAD_VERSION.to_be_bytes());
        layout.extend_from_slice(&0u16.to_be_bytes());
        layout.extend_from_slice(&1024u32.to_be_bytes());
        layout.extend_from_slice(&3u16.to_be_bytes());
        layout.extend_from_slice(&0u16.to_be_bytes());

        let mut resource_policy = Vec::new();
        resource_policy.extend_from_slice(&CTI_PAYLOAD_VERSION.to_be_bytes());
        resource_policy.extend_from_slice(&0u16.to_be_bytes());
        resource_policy.extend_from_slice(&1024u32.to_be_bytes());
        resource_policy.extend_from_slice(&0u32.to_be_bytes());
        resource_policy.extend_from_slice(&0u64.to_be_bytes());

        Arc::new(LoadedTaskImage::from_test_image(
            container_ipc::ContainerTaskImage {
                header: CtiHeaderV1 {
                    flags: 0,
                    task_oid: 1,
                    capability_abi: 1,
                    entry_node: 0,
                    target_id: 0,
                    runtime_image_sha256: [0; 32],
                    task_semantic_sha256: [0; 32],
                },
                sections: vec![
                    CtiSection::required(CtiSectionKind::Graph, graph),
                    CtiSection::required(
                        CtiSectionKind::Capabilities,
                        [CTI_PAYLOAD_VERSION.to_be_bytes(), 0u16.to_be_bytes()].concat(),
                    ),
                    CtiSection::required(CtiSectionKind::SlotLayout, layout),
                    CtiSection::required(CtiSectionKind::ResourcePolicy, resource_policy),
                ],
            },
        ))
    }

    fn task_with_nodes(nodes: Vec<TaskGraphNode>) -> Arc<LoadedTaskImage> {
        let mut graph = Vec::new();
        graph.extend_from_slice(&CTI_PAYLOAD_VERSION.to_be_bytes());
        graph.extend_from_slice(&0u16.to_be_bytes());
        graph.extend_from_slice(&0u32.to_be_bytes());
        graph.extend_from_slice(&(nodes.len() as u32).to_be_bytes());
        for node in nodes {
            graph.extend_from_slice(&node.id.to_be_bytes());
            graph.extend_from_slice(&(node.kind as u16).to_be_bytes());
            graph.extend_from_slice(&(node.dependencies.len() as u16).to_be_bytes());
            graph.extend_from_slice(&node.success.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&node.failure.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&node.timeout.unwrap_or(NO_EDGE).to_be_bytes());
            graph.extend_from_slice(&node.cancelled.unwrap_or(NO_EDGE).to_be_bytes());
            for dependency in node.dependencies {
                graph.extend_from_slice(&dependency.to_be_bytes());
            }
        }

        let mut layout = Vec::new();
        layout.extend_from_slice(&CTI_PAYLOAD_VERSION.to_be_bytes());
        layout.extend_from_slice(&0u16.to_be_bytes());
        layout.extend_from_slice(&1024u32.to_be_bytes());
        layout.extend_from_slice(&2u16.to_be_bytes());
        layout.extend_from_slice(&0u16.to_be_bytes());

        let mut resource_policy = Vec::new();
        resource_policy.extend_from_slice(&CTI_PAYLOAD_VERSION.to_be_bytes());
        resource_policy.extend_from_slice(&0u16.to_be_bytes());
        resource_policy.extend_from_slice(&1024u32.to_be_bytes());
        resource_policy.extend_from_slice(&0u32.to_be_bytes());
        resource_policy.extend_from_slice(&0u64.to_be_bytes());

        Arc::new(LoadedTaskImage::from_test_image(
            container_ipc::ContainerTaskImage {
                header: CtiHeaderV1 {
                    flags: 0,
                    task_oid: 1,
                    capability_abi: 1,
                    entry_node: 0,
                    target_id: 0,
                    runtime_image_sha256: [0; 32],
                    task_semantic_sha256: [0; 32],
                },
                sections: vec![
                    CtiSection::required(CtiSectionKind::Graph, graph),
                    CtiSection::required(
                        CtiSectionKind::Capabilities,
                        [CTI_PAYLOAD_VERSION.to_be_bytes(), 0u16.to_be_bytes()].concat(),
                    ),
                    CtiSection::required(CtiSectionKind::SlotLayout, layout),
                    CtiSection::required(CtiSectionKind::ResourcePolicy, resource_policy),
                ],
            },
        ))
    }

    fn node() -> TaskGraphNode {
        TaskGraphNode {
            id: 7,
            kind: CtiNodeKind::WasmBlock,
            dependencies: BTreeSet::new(),
            success: None,
            failure: None,
            timeout: Some(9),
            cancelled: Some(11),
        }
    }

    #[test]
    fn cancellation_takes_precedence_when_both_interruptions_are_observed() {
        assert_eq!(
            detect_interruption(true, true),
            Some(TaskInterruption::Cancelled)
        );
    }

    #[test]
    fn deadline_selects_timeout_interruption() {
        assert_eq!(
            detect_interruption(false, true),
            Some(TaskInterruption::Timeout)
        );
    }

    #[test]
    fn interruption_uses_the_matching_compiled_edge() {
        let node = node();
        assert_eq!(TaskInterruption::Timeout.edge(&node), Some(9));
        assert_eq!(TaskInterruption::Cancelled.edge(&node), Some(11));
    }

    #[test]
    fn interruption_without_a_compiled_edge_keeps_a_terminal_error() {
        let mut node = node();
        node.timeout = None;
        assert_eq!(TaskInterruption::Timeout.edge(&node), None);
        assert_eq!(
            TaskInterruption::Timeout.message(),
            "Task execution deadline exceeded"
        );
    }

    fn single_wasm_execution() -> TaskExecution {
        let task = task_with_edges(None, None, None, CtiNodeKind::Return, false);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        {
            let root = execution.graph.nodes.get_mut(&0).unwrap();
            root.success = Some(1);
            root.failure = Some(2);
            root.timeout = Some(2);
            root.cancelled = Some(2);
        }
        execution.graph.nodes.insert(
            2,
            TaskGraphNode {
                id: 2,
                kind: CtiNodeKind::Fail,
                dependencies: BTreeSet::new(),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
        );
        execution
    }

    #[test]
    fn rejects_deadlines_outside_the_platform_time_range() {
        let task = task_with_edges(None, None, None, CtiNodeKind::Return, false);
        let result = TaskExecution::new(task, b"input", Duration::MAX);
        assert!(result.is_err());
    }

    #[test]
    fn stricter_resource_policy_tightens_execution_arena() {
        let base = task_with_edges(None, None, None, CtiNodeKind::Return, false);
        let mut image = (*base.image()).clone();
        let policy = image
            .sections
            .iter_mut()
            .find(|section| section.kind == CtiSectionKind::ResourcePolicy.code())
            .unwrap();
        policy.data[4..8].copy_from_slice(&512u32.to_be_bytes());
        let task = Arc::new(LoadedTaskImage::from_test_image(image));

        let execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        assert_eq!(execution.arena.limit(), 512);
    }

    #[test]
    fn admits_only_the_exact_single_wasm_graph() {
        let execution = single_wasm_execution();
        assert!(execution.is_single_wasm_graph());
    }

    #[test]
    fn rejects_timeout_edges_that_do_not_target_fail() {
        let mut execution = single_wasm_execution();
        execution.graph.nodes.get_mut(&0).unwrap().timeout = Some(1);
        assert!(!execution.is_single_wasm_graph());
    }

    #[test]
    fn rejects_orphan_or_unhandled_graph_nodes() {
        let mut execution = single_wasm_execution();
        execution.graph.nodes.insert(
            3,
            TaskGraphNode {
                id: 3,
                kind: CtiNodeKind::CapabilityCall,
                dependencies: BTreeSet::new(),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
        );
        assert!(!execution.is_single_wasm_graph());
    }

    #[test]
    fn run_rejects_successful_return_after_cancellation_edge() {
        let task = task_with_edges(None, Some(1), None, CtiNodeKind::Return, false);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        let cancelled = AtomicBool::new(true);
        let error = execution
            .run(&cancelled, |_, _, _| {
                panic!("interrupted WASM node must not dispatch")
            })
            .unwrap_err();
        assert_eq!(error, "Task execution cancelled");
    }

    #[test]
    fn run_routes_cancellation_raised_during_dispatch_from_the_running_node() {
        let task = task_with_nodes(vec![
            TaskGraphNode {
                id: 0,
                kind: CtiNodeKind::WasmBlock,
                dependencies: BTreeSet::new(),
                success: Some(3),
                failure: None,
                timeout: None,
                cancelled: Some(1),
            },
            TaskGraphNode {
                id: 1,
                kind: CtiNodeKind::ServiceCall,
                dependencies: BTreeSet::from([0]),
                success: Some(2),
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 2,
                kind: CtiNodeKind::Return,
                dependencies: BTreeSet::from([1]),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 3,
                kind: CtiNodeKind::Return,
                dependencies: BTreeSet::new(),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
        ]);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        let cancelled = AtomicBool::new(false);
        let mut dispatched = Vec::new();
        let error = execution
            .run(&cancelled, |node, _, input| {
                dispatched.push(node.id);
                if node.id == 0 {
                    cancelled.store(true, Ordering::Release);
                    Ok(b"late-success".to_vec())
                } else {
                    Ok(input.to_vec())
                }
            })
            .unwrap_err();

        assert_eq!(error, "Task execution cancelled");
        assert_eq!(dispatched, vec![0, 1]);
        assert_eq!(execution.node_states[&0], TaskNodeState::Interrupted);
        assert_eq!(execution.node_states[&3], TaskNodeState::Pending);
    }

    #[test]
    fn run_routes_timeout_observed_during_dispatch_from_the_running_node() {
        let task = task_with_nodes(vec![
            TaskGraphNode {
                id: 0,
                kind: CtiNodeKind::WasmBlock,
                dependencies: BTreeSet::new(),
                success: Some(3),
                failure: None,
                timeout: Some(1),
                cancelled: None,
            },
            TaskGraphNode {
                id: 1,
                kind: CtiNodeKind::ServiceCall,
                dependencies: BTreeSet::from([0]),
                success: Some(2),
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 2,
                kind: CtiNodeKind::Return,
                dependencies: BTreeSet::from([1]),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 3,
                kind: CtiNodeKind::Return,
                dependencies: BTreeSet::new(),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
        ]);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        execution.deadline = Instant::now() + Duration::from_millis(25);
        let cancelled = AtomicBool::new(false);
        let mut dispatched = Vec::new();
        let error = execution
            .run(&cancelled, |node, _, input| {
                dispatched.push(node.id);
                if node.id == 0 {
                    std::thread::sleep(Duration::from_millis(75));
                    Ok(b"late-success".to_vec())
                } else {
                    Ok(input.to_vec())
                }
            })
            .unwrap_err();

        assert_eq!(error, "Task execution deadline exceeded");
        assert_eq!(dispatched, vec![0, 1]);
        assert_eq!(execution.node_states[&0], TaskNodeState::Interrupted);
        assert_eq!(execution.node_states[&3], TaskNodeState::Pending);
    }

    #[test]
    fn run_rejects_successful_return_after_timeout_edge() {
        let task = task_with_edges(Some(1), None, None, CtiNodeKind::Return, false);
        let mut execution = TaskExecution::new(task, b"input", Duration::ZERO).unwrap();
        let cancelled = AtomicBool::new(false);
        let error = execution
            .run(&cancelled, |_, _, _| {
                panic!("timed-out WASM node must not dispatch")
            })
            .unwrap_err();
        assert_eq!(error, "Task execution deadline exceeded");
        assert_eq!(execution.node_states[&0], TaskNodeState::Interrupted);
        assert_eq!(execution.node_states[&1], TaskNodeState::Failed);
    }

    #[test]
    fn run_returns_the_original_error_when_no_interruption_edge_exists() {
        let task = task_with_edges(None, None, None, CtiNodeKind::Return, false);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        let cancelled = AtomicBool::new(true);
        let error = execution
            .run(&cancelled, |_, _, _| {
                panic!("interrupted WASM node must not dispatch")
            })
            .unwrap_err();
        assert_eq!(error, "Task execution cancelled");
        assert_eq!(execution.node_states[&0], TaskNodeState::Interrupted);
        assert_eq!(execution.node_states[&1], TaskNodeState::Pending);
    }

    #[test]
    fn run_preserves_primary_interruption_when_handler_exhausts_graph() {
        let task = task_with_nodes(vec![
            TaskGraphNode {
                id: 0,
                kind: CtiNodeKind::WasmBlock,
                dependencies: BTreeSet::new(),
                success: None,
                failure: None,
                timeout: None,
                cancelled: Some(1),
            },
            TaskGraphNode {
                id: 1,
                kind: CtiNodeKind::ServiceCall,
                dependencies: BTreeSet::from([0]),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
        ]);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        let cancelled = AtomicBool::new(true);
        let error = execution
            .run(&cancelled, |_, _, input| Ok(input.to_vec()))
            .unwrap_err();

        assert_eq!(error, "Task execution cancelled");
        assert_eq!(execution.node_states[&0], TaskNodeState::Interrupted);
        assert_eq!(execution.node_states[&1], TaskNodeState::Completed);
    }

    #[test]
    fn run_dispatches_shared_cleanup_once_after_all_failing_branches_finish() {
        let task = task_with_nodes(vec![
            TaskGraphNode {
                id: 0,
                kind: CtiNodeKind::WasmBlock,
                dependencies: BTreeSet::new(),
                success: Some(1),
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 1,
                kind: CtiNodeKind::ServiceCall,
                dependencies: BTreeSet::from([0]),
                success: None,
                failure: Some(3),
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 2,
                kind: CtiNodeKind::ServiceCall,
                dependencies: BTreeSet::from([0]),
                success: None,
                failure: Some(3),
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 3,
                kind: CtiNodeKind::ServiceCall,
                dependencies: BTreeSet::from([1, 2]),
                success: Some(4),
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 4,
                kind: CtiNodeKind::Return,
                dependencies: BTreeSet::from([3]),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
        ]);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        let cancelled = AtomicBool::new(false);
        let mut dispatches = BTreeMap::<u32, usize>::new();
        let error = execution
            .run(&cancelled, |node, _, input| {
                *dispatches.entry(node.id).or_default() += 1;
                match node.id {
                    1 => Err("first branch failed".into()),
                    2 => Err("second branch failed".into()),
                    _ => Ok(input.to_vec()),
                }
            })
            .unwrap_err();

        assert_eq!(error, "first branch failed");
        assert_eq!(dispatches.get(&3), Some(&1));
        // RETURN is a scheduler terminal node, not an adapter dispatch.
        assert_eq!(dispatches.values().sum::<usize>(), 4);
        assert_eq!(execution.node_states[&3], TaskNodeState::Completed);
        assert_eq!(execution.node_states[&4], TaskNodeState::Failed);
    }

    #[test]
    fn run_preserves_primary_cancellation_when_cleanup_dispatch_fails() {
        let task = task_with_nodes(vec![
            TaskGraphNode {
                id: 0,
                kind: CtiNodeKind::WasmBlock,
                dependencies: BTreeSet::new(),
                success: None,
                failure: None,
                timeout: None,
                cancelled: Some(1),
            },
            TaskGraphNode {
                id: 1,
                kind: CtiNodeKind::ServiceCall,
                dependencies: BTreeSet::from([0]),
                success: None,
                failure: Some(2),
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 2,
                kind: CtiNodeKind::Fail,
                dependencies: BTreeSet::from([1]),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
        ]);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        let cancelled = AtomicBool::new(true);
        let error = execution
            .run(&cancelled, |_, _, _| Err("cleanup dispatch failed".into()))
            .unwrap_err();

        assert_eq!(error, "Task execution cancelled");
        assert_eq!(execution.node_states[&0], TaskNodeState::Interrupted);
        assert_eq!(execution.node_states[&1], TaskNodeState::Failed);
        assert_eq!(execution.node_states[&2], TaskNodeState::Failed);
    }

    #[test]
    fn run_preserves_the_interruption_reason_through_a_fail_edge() {
        let task = task_with_edges(None, Some(1), None, CtiNodeKind::Fail, false);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        let cancelled = AtomicBool::new(true);
        let error = execution
            .run(&cancelled, |_, _, _| {
                panic!("interrupted node must not dispatch")
            })
            .unwrap_err();
        assert_eq!(error, "Task execution cancelled");
    }

    #[test]
    fn run_routes_arena_exhaustion_through_the_failure_edge() {
        let task = task_with_edges(None, None, Some(1), CtiNodeKind::Fail, false);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        let cancelled = AtomicBool::new(false);
        let error = execution
            .run(&cancelled, |_, _, _| Ok(vec![0; 2048]))
            .unwrap_err();
        assert!(error.to_lowercase().contains("arena"));
        assert_eq!(execution.node_states[&0], TaskNodeState::Failed);
        assert_eq!(execution.node_states[&1], TaskNodeState::Failed);
    }

    #[test]
    fn failed_output_staging_does_not_replace_the_last_committed_output() {
        let task = task_with_nodes(vec![
            TaskGraphNode {
                id: 0,
                kind: CtiNodeKind::WasmBlock,
                dependencies: BTreeSet::new(),
                success: None,
                failure: Some(1),
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 1,
                kind: CtiNodeKind::ServiceCall,
                dependencies: BTreeSet::from([0]),
                success: Some(2),
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 2,
                kind: CtiNodeKind::Return,
                dependencies: BTreeSet::from([1]),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
        ]);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        let cancelled = AtomicBool::new(false);
        let mut handler_input = None;
        let error = execution
            .run(&cancelled, |node, _, input| {
                if node.id == 0 {
                    Ok(vec![0; 2048])
                } else {
                    handler_input = Some(input.to_vec());
                    Ok(input.to_vec())
                }
            })
            .unwrap_err();

        assert!(error.to_lowercase().contains("arena"));
        assert_eq!(handler_input.as_deref(), Some(&b"input"[..]));
    }

    #[test]
    fn run_preserves_dispatch_error_through_a_fail_edge() {
        let task = task_with_edges(None, None, Some(1), CtiNodeKind::Fail, false);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        let cancelled = AtomicBool::new(false);
        let error = execution
            .run(&cancelled, |_, _, _| Err("WASM dispatch failed".into()))
            .unwrap_err();
        assert_eq!(error, "WASM dispatch failed");
    }

    #[test]
    fn run_does_not_turn_dispatch_failure_into_success_after_return_edge() {
        let task = task_with_edges(None, None, Some(1), CtiNodeKind::Return, false);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        let cancelled = AtomicBool::new(false);
        let error = execution
            .run(&cancelled, |_, _, _| Err("WASM dispatch failed".into()))
            .unwrap_err();
        assert_eq!(error, "WASM dispatch failed");
    }

    #[test]
    fn graph_v2_executes_a_wasm_chain_through_declared_slots() {
        let task = task_with_bound_wasm_chain();
        let mut execution = TaskExecution::new(task, b"start", Duration::from_secs(60)).unwrap();
        assert!(execution.is_supported_wasm_graph());
        let cancelled = AtomicBool::new(false);
        let mut seen = Vec::new();
        let output = execution
            .run(&cancelled, |node, _, input| {
                seen.push((node.id, input.to_vec()));
                if node.id == 0 {
                    Ok(b"middle".to_vec())
                } else {
                    Ok([input, b"-end"].concat())
                }
            })
            .unwrap();
        assert_eq!(seen, vec![(0, b"start".to_vec()), (1, b"middle".to_vec())]);
        assert_eq!(output, b"middle-end");
    }

    #[test]
    fn graph_v2_validates_service_oid_and_capability_binding_forms() {
        let node = |kind, id, dependencies| TaskGraphNode {
            id,
            kind,
            dependencies,
            success: None,
            failure: None,
            timeout: None,
            cancelled: None,
        };
        let graph = |binding| CompiledTaskGraph {
            entry: 0,
            graph_abi_version: CTI_GRAPH_ABI_VERSION,
            nodes: BTreeMap::from([
                (0, node(CtiNodeKind::ServiceCall, 0, BTreeSet::new())),
                (1, node(CtiNodeKind::Return, 1, BTreeSet::from([0]))),
            ]),
            bindings: BTreeMap::from([(0, binding), (1, CtiNodeBinding::return_from(1))]),
        };

        let service_slot = CompiledCapabilitySlot {
            slot: 0,
            kind: CompiledCapabilityKind::Service,
            owner: "auth".into(),
            operation: "call".into(),
            sources: vec!["service:auth".into()],
        };
        let capability = graph(CtiNodeBinding::service_capability(0, 0, 1));
        assert!(
            validate_graph_bindings(&capability, 2, std::slice::from_ref(&service_slot)).is_ok()
        );

        let native_oid = graph(CtiNodeBinding::service_oid(30_458, 0, 1));
        assert!(validate_graph_bindings(&native_oid, 2, &[]).is_ok());

        let missing_capability = graph(CtiNodeBinding::service_capability(1, 0, 1));
        assert!(
            validate_graph_bindings(&missing_capability, 2, &[service_slot])
                .unwrap_err()
                .contains("missing capability slot")
        );
    }

    #[test]
    fn graph_v2_rejects_out_of_range_node_slot_bindings() {
        let task = task_with_bound_wasm_chain();
        let mut graph = CompiledTaskGraph::from_task(&task).unwrap();
        graph.bindings.get_mut(&1).unwrap().output_slot = 3;
        let error = validate_graph_bindings(&graph, 3, &[]).unwrap_err();
        assert!(error.contains("out-of-range Slot 3"));
    }

    #[test]
    fn legacy_graph_v1_is_not_admitted_to_production_dispatch() {
        let task = task_with_edges(None, None, None, CtiNodeKind::Return, false);
        let execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        assert!(!execution.is_supported_wasm_graph());
    }

    #[test]
    fn dependency_fan_out_and_join_wait_for_every_parent() {
        let nodes = vec![
            TaskGraphNode {
                id: 0,
                kind: CtiNodeKind::WasmBlock,
                dependencies: BTreeSet::new(),
                success: Some(1),
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 1,
                kind: CtiNodeKind::ServiceCall,
                dependencies: BTreeSet::from([0]),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 2,
                kind: CtiNodeKind::QuickDb,
                dependencies: BTreeSet::from([1]),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 3,
                kind: CtiNodeKind::WasmBlock,
                dependencies: BTreeSet::from([1, 6]),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 4,
                kind: CtiNodeKind::Return,
                dependencies: BTreeSet::from([2, 3]),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 6,
                kind: CtiNodeKind::CapabilityCall,
                dependencies: BTreeSet::from([1]),
                success: None,
                failure: None,
                timeout: None,
                cancelled: None,
            },
        ];
        let task = task_with_nodes(nodes);
        let mut execution = TaskExecution::new(task, b"input", Duration::from_secs(60)).unwrap();
        let cancelled = AtomicBool::new(false);
        let mut dispatched = Vec::new();

        let output = execution
            .run(&cancelled, |node, _, input| {
                dispatched.push(node.id);
                Ok(input.to_vec())
            })
            .unwrap();

        assert_eq!(output, b"input");
        assert_eq!(dispatched, vec![0, 1, 2, 6, 3]);
        assert_eq!(execution.node_states[&2], TaskNodeState::Completed);
        assert_eq!(execution.node_states[&3], TaskNodeState::Completed);
        assert_eq!(execution.node_states[&6], TaskNodeState::Completed);
        assert_eq!(execution.node_states[&4], TaskNodeState::Returned);
    }

    #[test]
    fn graph_cycle_validation_handles_maximum_depth_without_recursion() {
        let nodes = (0..MAX_GRAPH_NODES as u32)
            .map(|id| {
                (
                    id,
                    TaskGraphNode {
                        id,
                        kind: CtiNodeKind::WasmBlock,
                        dependencies: BTreeSet::new(),
                        success: (id + 1 < MAX_GRAPH_NODES as u32).then_some(id + 1),
                        failure: None,
                        timeout: None,
                        cancelled: None,
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();

        assert!(validate_acyclic(
            &nodes,
            |node| node.success.into_iter().collect(),
            "CTI GRAPH"
        )
        .is_ok());

        let dependency_chain = (0..MAX_GRAPH_NODES as u32)
            .map(|id| {
                (
                    id,
                    TaskGraphNode {
                        id,
                        kind: CtiNodeKind::WasmBlock,
                        dependencies: id.checked_sub(1).into_iter().collect(),
                        success: None,
                        failure: None,
                        timeout: None,
                        cancelled: None,
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        assert!(validate_acyclic(
            &dependency_chain,
            |node| node.dependencies.iter().copied().collect(),
            "CTI dependency graph"
        )
        .is_ok());
    }

    #[test]
    fn rejects_activation_cycles_before_execution() {
        let task = task_with_nodes(vec![
            TaskGraphNode {
                id: 0,
                kind: CtiNodeKind::WasmBlock,
                dependencies: BTreeSet::new(),
                success: Some(1),
                failure: None,
                timeout: None,
                cancelled: None,
            },
            TaskGraphNode {
                id: 1,
                kind: CtiNodeKind::ServiceCall,
                dependencies: BTreeSet::new(),
                success: Some(0),
                failure: None,
                timeout: None,
                cancelled: None,
            },
        ]);
        let error = match CompiledTaskGraph::from_task(&task) {
            Ok(_) => panic!("activation cycle must be rejected during graph loading"),
            Err(error) => error,
        };
        assert!(
            error.contains("CTI GRAPH contains a cycle"),
            "unexpected graph validation error: {error}"
        );
    }

    #[test]
    fn rejects_dependency_cycles_before_execution() {
        let task = task_with_edges(None, None, None, CtiNodeKind::Return, true);
        let error = match TaskExecution::new(task, b"input", Duration::from_secs(60)) {
            Ok(_) => panic!("dependency cycle must be rejected during graph loading"),
            Err(error) => error,
        };
        assert!(
            error.contains("dependency graph contains a cycle"),
            "unexpected graph validation error: {error}"
        );
    }

    #[test]
    fn rejects_entry_nodes_with_unsatisfied_dependencies() {
        let base = task_with_edges(None, None, None, CtiNodeKind::Return, false);
        let mut image = (*base.image()).clone();
        image.header.entry_node = 1;
        let graph = image
            .sections
            .iter_mut()
            .find(|section| section.kind == CtiSectionKind::Graph.code())
            .unwrap();
        graph.data[4..8].copy_from_slice(&1u32.to_be_bytes());

        let task = Arc::new(LoadedTaskImage::from_test_image(image));
        let error = CompiledTaskGraph::from_task(&task).unwrap_err();
        assert!(error.contains("entry node cannot have dependencies"));
    }

    #[test]
    fn rejects_nodes_outside_activation_and_dependency_graphs() {
        let base = task_with_edges(None, None, None, CtiNodeKind::Return, false);
        let mut image = (*base.image()).clone();
        let graph = image
            .sections
            .iter_mut()
            .find(|section| section.kind == CtiSectionKind::Graph.code())
            .unwrap();
        graph.data[8..12].copy_from_slice(&3u32.to_be_bytes());

        // A third node with no incoming activation or dependency edge must not
        // be silently ignored by the execution path.
        graph.data.extend_from_slice(&2u32.to_be_bytes());
        graph
            .data
            .extend_from_slice(&(CtiNodeKind::Fail as u16).to_be_bytes());
        graph.data.extend_from_slice(&0u16.to_be_bytes());
        graph.data.extend_from_slice(&NO_EDGE.to_be_bytes());
        graph.data.extend_from_slice(&NO_EDGE.to_be_bytes());
        graph.data.extend_from_slice(&NO_EDGE.to_be_bytes());
        graph.data.extend_from_slice(&NO_EDGE.to_be_bytes());

        let task = Arc::new(LoadedTaskImage::from_test_image(image));
        let error = CompiledTaskGraph::from_task(&task).unwrap_err();
        assert!(error.contains("unreachable from its entry"));
    }
}
