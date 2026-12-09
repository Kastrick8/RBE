//! Immutable Container Task Image loading and RuntimeImage + TaskOID lookup.
//!
//! The loader turns compiler cache entries into immutable, hash-verified
//! Task images and validates every runtime-consumed section before publication.
//! Scheduling and execution remain Controller responsibilities.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use container_ipc::{cti_sha256, ContainerTaskImage, CAPABILITY_ABI_VERSION};

use crate::container_task_sections::validate_compiler_sections;
use crate::{
    CompiledCapabilityTable, CompiledTaskGraph, ContainerTaskAssembler, ContainerTaskIndexEntry,
    TaskEventRenderer, CTI_COMPILER_ABI_VERSION,
};
const TASK_SLOT_COUNT: usize = u16::MAX as usize + 1;
const EMPTY_TASK_SLOT: u32 = u32::MAX;

#[derive(Debug)]
pub struct LoadedTaskImage {
    bytes: Arc<[u8]>,
    image: Arc<ContainerTaskImage>,
    cti_sha256: [u8; 32],
}

impl LoadedTaskImage {
    pub fn bytes(&self) -> Arc<[u8]> {
        Arc::clone(&self.bytes)
    }

    pub fn image(&self) -> Arc<ContainerTaskImage> {
        Arc::clone(&self.image)
    }

    pub const fn cti_sha256(&self) -> [u8; 32] {
        self.cti_sha256
    }

    pub fn task_oid(&self) -> u16 {
        self.image.header.task_oid
    }

    pub fn runtime_image_sha256(&self) -> [u8; 32] {
        self.image.header.runtime_image_sha256
    }

    pub fn task_semantic_sha256(&self) -> [u8; 32] {
        self.image.header.task_semantic_sha256
    }

    pub fn target_id(&self) -> u32 {
        self.image.header.target_id
    }

    #[cfg(test)]
    pub(crate) fn from_test_image(image: ContainerTaskImage) -> Self {
        Self {
            bytes: Arc::from([]),
            image: Arc::new(image),
            cti_sha256: [0; 32],
        }
    }
}

#[derive(Debug)]
pub struct RuntimeImageTaskTable {
    runtime_image_sha256: [u8; 32],
    /// Direct TaskOID -> dense image index. `u32::MAX` means no Task at this OID.
    /// The fixed 65,536-entry table keeps the hot lookup independent of maps,
    /// source strings, service names, or artifact identifiers.
    slots: Box<[u32]>,
    images: Vec<Arc<LoadedTaskImage>>,
}

impl RuntimeImageTaskTable {
    fn new(
        runtime_image_sha256: [u8; 32],
        mut images: Vec<Arc<LoadedTaskImage>>,
    ) -> Result<Self, ContainerTaskLoadError> {
        images.sort_by_key(|image| image.task_oid());
        if images
            .windows(2)
            .any(|pair| pair[0].task_oid() == pair[1].task_oid())
        {
            return Err(ContainerTaskLoadError::InvalidIndex(
                "Runtime Image contains duplicate TaskOID entries".into(),
            ));
        }

        let mut slots = vec![EMPTY_TASK_SLOT; TASK_SLOT_COUNT].into_boxed_slice();
        for (dense_index, image) in images.iter().enumerate() {
            if image.runtime_image_sha256() != runtime_image_sha256 {
                return Err(ContainerTaskLoadError::IdentityMismatch(format!(
                    "TaskOID {} belongs to a different Runtime Image",
                    image.task_oid()
                )));
            }
            let dense_index = u32::try_from(dense_index).map_err(|_| {
                ContainerTaskLoadError::InvalidIndex(
                    "Runtime Image Task table exceeds u32 address space".into(),
                )
            })?;
            slots[usize::from(image.task_oid())] = dense_index;
        }

        Ok(Self {
            runtime_image_sha256,
            slots,
            images,
        })
    }

    pub const fn runtime_image_sha256(&self) -> [u8; 32] {
        self.runtime_image_sha256
    }

    pub fn len(&self) -> usize {
        self.images.len()
    }

    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }

    pub fn lookup(&self, task_oid: u16) -> Option<Arc<LoadedTaskImage>> {
        let dense_index = self.slots[usize::from(task_oid)];
        if dense_index == EMPTY_TASK_SLOT {
            return None;
        }
        self.images.get(dense_index as usize).cloned()
    }

    #[cfg(test)]
    fn slot_count(&self) -> usize {
        self.slots.len()
    }
}

#[derive(Clone)]
pub struct ContainerTaskLoader {
    cache_root: PathBuf,
    io: atomic_io::AtomicIo,
}

impl ContainerTaskLoader {
    pub fn new(cache_root: impl Into<PathBuf>) -> Self {
        Self {
            cache_root: cache_root.into(),
            io: atomic_io::AtomicIo::new(),
        }
    }

    pub fn load_runtime_image(
        &self,
        runtime_image_sha256: [u8; 32],
    ) -> Result<Arc<RuntimeImageTaskTable>, ContainerTaskLoadError> {
        let assembler = ContainerTaskAssembler::new(&self.cache_root);
        let index = assembler
            .load_index()
            .map_err(ContainerTaskLoadError::InvalidIndex)?;

        let entries = index
            .iter()
            .filter(|(key, _)| key.runtime_image_sha256 == runtime_image_sha256)
            .map(|(key, entry)| (*key, entry.clone()))
            .collect::<Vec<_>>();
        if entries.is_empty() {
            return Err(ContainerTaskLoadError::RuntimeImageNotFound(hex::encode(
                runtime_image_sha256,
            )));
        }

        let mut loaded = Vec::with_capacity(entries.len());
        for (key, entry) in entries {
            loaded.push(self.load_one(&assembler, key.task_oid, runtime_image_sha256, &entry)?);
        }
        Ok(Arc::new(RuntimeImageTaskTable::new(
            runtime_image_sha256,
            loaded,
        )?))
    }

    pub fn load_runtime_image_hex(
        &self,
        runtime_image: &str,
    ) -> Result<Arc<RuntimeImageTaskTable>, ContainerTaskLoadError> {
        self.load_runtime_image(decode_sha256(runtime_image)?)
    }

    fn load_one(
        &self,
        assembler: &ContainerTaskAssembler,
        task_oid: u16,
        runtime_image_sha256: [u8; 32],
        entry: &ContainerTaskIndexEntry,
    ) -> Result<Arc<LoadedTaskImage>, ContainerTaskLoadError> {
        if entry.compiler_abi != CTI_COMPILER_ABI_VERSION {
            return Err(ContainerTaskLoadError::AbiMismatch(format!(
                "TaskOID {task_oid} compiler ABI {} does not match {}",
                entry.compiler_abi, CTI_COMPILER_ABI_VERSION
            )));
        }

        let path = assembler.blob_path(&entry.cti_sha256);
        let bytes = self.io.read(&path).map_err(|error| {
            ContainerTaskLoadError::Io(format!("failed to read {}: {error}", path.display()))
        })?;
        let observed_sha256 = cti_sha256(&bytes);
        if observed_sha256 != entry.cti_sha256 {
            return Err(ContainerTaskLoadError::HashMismatch(format!(
                "TaskOID {task_oid} CTI SHA-256 does not match the Container Task index"
            )));
        }

        let image = ContainerTaskImage::decode(&bytes).map_err(|error| {
            ContainerTaskLoadError::MalformedCti(format!("TaskOID {task_oid}: {error}"))
        })?;
        if image.header.runtime_image_sha256 != runtime_image_sha256 {
            return Err(ContainerTaskLoadError::IdentityMismatch(format!(
                "TaskOID {task_oid} CTI Runtime Image does not match its index key"
            )));
        }
        if image.header.task_oid != task_oid {
            return Err(ContainerTaskLoadError::IdentityMismatch(format!(
                "index TaskOID {task_oid} points at CTI TaskOID {}",
                image.header.task_oid
            )));
        }
        if image.header.task_semantic_sha256 != entry.task_semantic_sha256 {
            return Err(ContainerTaskLoadError::IdentityMismatch(format!(
                "TaskOID {task_oid} semantic SHA-256 does not match the index"
            )));
        }
        if image.header.target_id != entry.target_id {
            return Err(ContainerTaskLoadError::IdentityMismatch(format!(
                "TaskOID {task_oid} target identity does not match the index"
            )));
        }
        if image.header.capability_abi != CAPABILITY_ABI_VERSION {
            return Err(ContainerTaskLoadError::AbiMismatch(format!(
                "TaskOID {task_oid} capability ABI {} does not match Controller ABI {CAPABILITY_ABI_VERSION}",
                image.header.capability_abi
            )));
        }

        let loaded = Arc::new(LoadedTaskImage {
            bytes: Arc::from(bytes),
            image: Arc::new(image),
            cti_sha256: observed_sha256,
        });

        // Verify compiler-owned section payloads before this image can enter the
        // RuntimeImageTaskTable. Container SHA/header validity alone is not a
        // substitute for validating the graph, capability table, code payload,
        // and diagnostic metadata that runtime code will later consume.
        CompiledTaskGraph::from_task(&loaded).map_err(|error| {
            ContainerTaskLoadError::MalformedCti(format!("TaskOID {task_oid}: {error}"))
        })?;
        CompiledCapabilityTable::from_task(&loaded).map_err(|error| {
            ContainerTaskLoadError::MalformedCti(format!("TaskOID {task_oid}: {error}"))
        })?;
        CompiledTaskGraph::embedded_wasm(&loaded).map_err(|error| {
            ContainerTaskLoadError::MalformedCti(format!("TaskOID {task_oid}: {error}"))
        })?;
        TaskEventRenderer::from_loaded_task(&loaded).map_err(|error| {
            ContainerTaskLoadError::MalformedCti(format!("TaskOID {task_oid}: {error}"))
        })?;
        validate_compiler_sections(&loaded).map_err(|error| {
            ContainerTaskLoadError::MalformedCti(format!("TaskOID {task_oid}: {error}"))
        })?;
        Ok(loaded)
    }
}

type RetiredTaskRef = ([u8; 32], std::sync::Weak<LoadedTaskImage>);
type RetiredTasksByRuntimeImage = BTreeMap<[u8; 32], Vec<RetiredTaskRef>>;

#[derive(Default)]
struct RuntimeImageTaskRegistryState {
    tables: BTreeMap<[u8; 32], Arc<RuntimeImageTaskTable>>,
    /// Prevent an old ExecuteTask request from lazily resurrecting a generation
    /// after the backend has explicitly retired it.
    retired: std::collections::BTreeSet<[u8; 32]>,
    /// Weak references keep retirement accounting without keeping Tasks alive.
    retired_tasks: RetiredTasksByRuntimeImage,
}

#[derive(Clone, Default)]
pub struct RuntimeImageTaskRegistry {
    state: Arc<RwLock<RuntimeImageTaskRegistryState>>,
}

impl RuntimeImageTaskRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Verify every CTI before the atomic publication lock is taken. Old
    /// callers retain their loaded Task Arcs through the cutover.
    pub fn install_from_cache(
        &self,
        loader: &ContainerTaskLoader,
        runtime_image_sha256: [u8; 32],
    ) -> Result<Arc<RuntimeImageTaskTable>, ContainerTaskLoadError> {
        let table = loader.load_runtime_image(runtime_image_sha256)?;
        self.install_table(Arc::clone(&table));
        Ok(table)
    }

    /// Explicit activation/remap from the trusted backend. The entire new
    /// table is verified before taking the lock; publication and retirement
    /// happen in one write-lock critical section. A retired RuntimeImage
    /// cannot be reloaded by a subsequent lazy lookup.
    pub fn activate_from_cache_and_retire(
        &self,
        loader: &ContainerTaskLoader,
        runtime_image: &str,
        retire_runtime_images: &[String],
    ) -> Result<(usize, usize), ContainerTaskLoadError> {
        let active_id = decode_sha256(runtime_image)?;
        let mut retiring = std::collections::BTreeSet::new();
        for retired in retire_runtime_images {
            let id = decode_sha256(retired)?;
            if id != active_id {
                retiring.insert(id);
            }
        }
        let table = loader.load_runtime_image(active_id)?;
        let task_count = table.len();
        let mut state = write_unpoisoned(&self.state);
        let mut retired_images = 0;
        for id in retiring {
            state.retired.insert(id);
            if let Some(table) = state.tables.remove(&id) {
                state.retired_tasks.entry(id).or_default().extend(
                    table
                        .images
                        .iter()
                        .map(|task| (task.cti_sha256(), Arc::downgrade(task))),
                );
                retired_images += 1;
            } else {
                // This process never loaded the retired image; no in-process
                // Task could have been resolved from this registry.
                state.retired_tasks.entry(id).or_default();
            }
        }
        state.retired.remove(&active_id);
        state.retired_tasks.remove(&active_id);
        state.tables.insert(active_id, table);
        Ok((task_count, retired_images))
    }

    pub fn install_table(
        &self,
        table: Arc<RuntimeImageTaskTable>,
    ) -> Option<Arc<RuntimeImageTaskTable>> {
        let key = table.runtime_image_sha256();
        let mut state = write_unpoisoned(&self.state);
        state.retired.remove(&key);
        state.retired_tasks.remove(&key);
        state.tables.insert(key, table)
    }

    /// Lookup and lazy-install are serialized against explicit activation.
    /// This prevents a concurrent miss from replacing a freshly remapped table
    /// with an older snapshot loaded from disk.
    pub fn lookup_or_install(
        &self,
        loader: &ContainerTaskLoader,
        runtime_image: &str,
        task_oid: u16,
    ) -> Result<Option<Arc<LoadedTaskImage>>, ContainerTaskLoadError> {
        let id = decode_sha256(runtime_image)?;
        let mut state = write_unpoisoned(&self.state);
        if state.retired.contains(&id) {
            return Ok(None);
        }
        if let Some(table) = state.tables.get(&id) {
            return Ok(table.lookup(task_oid));
        }
        let table = loader.load_runtime_image(id)?;
        let task = table.lookup(task_oid);
        state.tables.insert(id, table);
        Ok(task)
    }

    pub fn lookup(
        &self,
        runtime_image_sha256: &[u8; 32],
        task_oid: u16,
    ) -> Option<Arc<LoadedTaskImage>> {
        let state = read_unpoisoned(&self.state);
        if state.retired.contains(runtime_image_sha256) {
            return None;
        }
        state
            .tables
            .get(runtime_image_sha256)
            .and_then(|table| table.lookup(task_oid))
    }

    pub fn lookup_hex(
        &self,
        runtime_image: &str,
        task_oid: u16,
    ) -> Result<Option<Arc<LoadedTaskImage>>, ContainerTaskLoadError> {
        let id = decode_sha256(runtime_image)?;
        Ok(self.lookup(&id, task_oid))
    }

    pub fn remove(&self, runtime_image_sha256: &[u8; 32]) -> Option<Arc<RuntimeImageTaskTable>> {
        write_unpoisoned(&self.state)
            .tables
            .remove(runtime_image_sha256)
    }

    /// Retire every image that is no longer active. In-flight Task Arc
    /// references survive removal independently of the lookup table.
    pub fn retain_runtime_images(
        &self,
        active_runtime_images: &std::collections::BTreeSet<[u8; 32]>,
    ) -> usize {
        let mut state = write_unpoisoned(&self.state);
        let removed: Vec<_> = state
            .tables
            .keys()
            .filter(|id| !active_runtime_images.contains(*id))
            .copied()
            .collect();
        for id in &removed {
            if let Some(table) = state.tables.remove(id) {
                state.retired_tasks.entry(*id).or_default().extend(
                    table
                        .images
                        .iter()
                        .map(|task| (task.cti_sha256(), Arc::downgrade(task))),
                );
            }
            state.retired.insert(*id);
        }
        removed.len()
    }

    /// Reclaim retired CTI cache entries only after every in-flight
    /// Arc<LoadedTaskImage> for that image has been released. Keep the retired
    /// identity fence even after disk GC so stale calls cannot resurrect it.
    /// The compiler's pending-transaction guard blocks GC during publication.
    pub fn garbage_collect_retired(
        &self,
        loader: &ContainerTaskLoader,
    ) -> Result<(usize, usize), String> {
        let mut state = write_unpoisoned(&self.state);
        let ready = state
            .retired_tasks
            .iter()
            .filter(|(_, tasks)| tasks.iter().all(|(_, weak)| weak.strong_count() == 0))
            .map(|(id, _)| *id)
            .collect::<std::collections::BTreeSet<_>>();
        if ready.is_empty() {
            return Ok((0, 0));
        }

        let assembler = ContainerTaskAssembler::new(&loader.cache_root);
        let _publication_lock = assembler.lock_index()?;
        let mut index = assembler.load_index()?;
        let old = index
            .iter()
            .filter(|(key, _)| ready.contains(&key.runtime_image_sha256))
            .map(|(key, _)| *key)
            .collect::<Vec<_>>();
        for key in &old {
            assembler.stage_invalidate(&mut index, key.runtime_image_sha256, key.task_oid)?;
        }
        if !old.is_empty() {
            assembler.replace_index(&index)?;
        }

        // An orphan binary is removed only if no published RuntimeImage still
        // addresses its hash and no retired execution retains a strong Arc.
        let published = index
            .iter()
            .map(|(_, entry)| entry.cti_sha256)
            .collect::<std::collections::BTreeSet<_>>();
        let mut removed_blobs = 0;
        for id in &ready {
            if let Some(tasks) = state.retired_tasks.get(id).cloned() {
                for (hash, _) in tasks {
                    if published.contains(&hash) {
                        continue;
                    }
                    let path = assembler.blob_path(&hash);
                    match std::fs::remove_file(&path) {
                        Ok(()) => removed_blobs += 1,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => {
                            return Err(format!(
                                "could not garbage collect retired CTI {}: {error}",
                                path.display()
                            ))
                        }
                    }
                }
                state.retired_tasks.remove(id);
            }
        }
        Ok((ready.len(), removed_blobs))
    }

    pub fn registered_runtime_images(&self) -> Vec<[u8; 32]> {
        read_unpoisoned(&self.state)
            .tables
            .keys()
            .copied()
            .collect()
    }
}

fn read_unpoisoned<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    match lock.read() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn write_unpoisoned<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    match lock.write() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn decode_sha256(value: &str) -> Result<[u8; 32], ContainerTaskLoadError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ContainerTaskLoadError::InvalidRuntimeImage(
            "Runtime Image identity must be 64 hexadecimal characters".into(),
        ));
    }
    let bytes = hex::decode(value).map_err(|error| {
        ContainerTaskLoadError::InvalidRuntimeImage(format!(
            "failed to decode Runtime Image SHA-256: {error}"
        ))
    })?;
    bytes.try_into().map_err(|_| {
        ContainerTaskLoadError::InvalidRuntimeImage(
            "Runtime Image identity must contain exactly 32 bytes".into(),
        )
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainerTaskLoadError {
    InvalidRuntimeImage(String),
    RuntimeImageNotFound(String),
    InvalidIndex(String),
    Io(String),
    HashMismatch(String),
    MalformedCti(String),
    IdentityMismatch(String),
    AbiMismatch(String),
}

impl fmt::Display for ContainerTaskLoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRuntimeImage(message) => {
                write!(formatter, "invalid Runtime Image: {message}")
            }
            Self::RuntimeImageNotFound(image) => {
                write!(
                    formatter,
                    "Runtime Image {image} has no Container Task index entries"
                )
            }
            Self::InvalidIndex(message) => {
                write!(formatter, "invalid Container Task index: {message}")
            }
            Self::Io(message) => formatter.write_str(message),
            Self::HashMismatch(message) => write!(formatter, "CTI hash mismatch: {message}"),
            Self::MalformedCti(message) => write!(formatter, "malformed CTI: {message}"),
            Self::IdentityMismatch(message) => {
                write!(formatter, "CTI identity mismatch: {message}")
            }
            Self::AbiMismatch(message) => write!(formatter, "CTI ABI mismatch: {message}"),
        }
    }
}

impl std::error::Error for ContainerTaskLoadError {}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use container_ipc::{CtiNodeKind, CtiSection, CtiSectionKind};

    use super::*;
    use crate::{ContainerTaskAssemblyInput, ContainerTaskIndexEntry};

    fn temp_root(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "rbe-cti-loader-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    fn push_u16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_be_bytes());
    }

    fn push_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_be_bytes());
    }

    fn required_sections(
        runtime_image_sha256: [u8; 32],
        task_oid: u16,
        semantic_sha256: [u8; 32],
    ) -> Vec<CtiSection> {
        let mut oid_table = Vec::new();
        push_u16(&mut oid_table, 1);
        push_u16(&mut oid_table, task_oid);
        push_u16(&mut oid_table, 0);
        push_u16(&mut oid_table, 0);

        let mut graph = Vec::new();
        push_u16(&mut graph, 1);
        push_u16(&mut graph, 0);
        push_u32(&mut graph, 0);
        push_u32(&mut graph, 1);
        push_u32(&mut graph, 0);
        push_u16(&mut graph, CtiNodeKind::Return as u16);
        push_u16(&mut graph, 0);
        for _ in 0..4 {
            push_u32(&mut graph, u32::MAX);
        }

        let mut slot_layout = Vec::new();
        push_u16(&mut slot_layout, 1);
        push_u16(&mut slot_layout, 0);
        push_u32(
            &mut slot_layout,
            container_ipc::CTI_DEFAULT_ARENA_BYTES as u32,
        );
        push_u16(&mut slot_layout, container_ipc::CTI_MAX_SLOTS as u16);
        push_u16(&mut slot_layout, 0);

        let mut capabilities = Vec::new();
        push_u16(&mut capabilities, 1);
        push_u16(&mut capabilities, 0);

        let mut code = Vec::new();
        push_u16(&mut code, 1);
        push_u16(&mut code, 1);
        code.push(0);
        code.extend_from_slice(&[0; 3]);
        code.extend_from_slice(&[0; 32]);
        push_u32(&mut code, 0);
        code.push(0);
        push_u32(&mut code, 0);

        let mut resource_policy = Vec::new();
        push_u16(&mut resource_policy, 1);
        push_u16(&mut resource_policy, 0);
        push_u32(
            &mut resource_policy,
            container_ipc::CTI_DEFAULT_ARENA_BYTES as u32,
        );
        push_u32(&mut resource_policy, 0);
        resource_policy.extend_from_slice(&0u64.to_be_bytes());

        let mut log_events = Vec::new();
        push_u16(&mut log_events, container_ipc::CTI_LOG_ABI_VERSION);
        push_u16(&mut log_events, 0);

        let mut source_files = Vec::new();
        push_u16(&mut source_files, 1);
        push_u16(&mut source_files, 0);
        push_u32(&mut source_files, 0);

        let mut source_map = Vec::new();
        push_u16(&mut source_map, 1);
        push_u16(&mut source_map, 0);
        push_u32(&mut source_map, 0);

        let mut error_sites = Vec::new();
        push_u16(&mut error_sites, 1);
        push_u16(&mut error_sites, 0);
        push_u32(&mut error_sites, 0);

        let mut dependencies = Vec::new();
        push_u16(&mut dependencies, 1);
        push_u16(&mut dependencies, 0);
        push_u32(&mut dependencies, 0);
        push_u32(&mut dependencies, 0);

        let mut checksums = Vec::new();
        push_u16(&mut checksums, 1);
        push_u16(&mut checksums, CTI_COMPILER_ABI_VERSION);
        checksums.extend_from_slice(&runtime_image_sha256);
        checksums.extend_from_slice(&semantic_sha256);
        checksums.extend_from_slice(&[0; 32]);

        let data = [
            (CtiSectionKind::OidTable, oid_table),
            (CtiSectionKind::Graph, graph),
            (CtiSectionKind::SlotLayout, slot_layout),
            (CtiSectionKind::Capabilities, capabilities),
            (CtiSectionKind::Code, code),
            (CtiSectionKind::ResourcePolicy, resource_policy),
            (CtiSectionKind::LogEvents, log_events),
            (CtiSectionKind::SourceFiles, source_files),
            (CtiSectionKind::SourceMap, source_map),
            (CtiSectionKind::ErrorSites, error_sites),
            (CtiSectionKind::Dependencies, dependencies),
            (CtiSectionKind::Checksums, checksums),
        ];
        data.into_iter()
            .map(|(kind, data)| CtiSection::required(kind, data))
            .collect()
    }

    fn input(
        runtime_image_sha256: [u8; 32],
        task_oid: u16,
        semantic: u8,
        capability_abi: u16,
    ) -> ContainerTaskAssemblyInput {
        let semantic_sha256 = [semantic; 32];
        ContainerTaskAssemblyInput {
            task_oid,
            capability_abi,
            runtime_image_sha256,
            task_semantic_sha256: semantic_sha256,
            entry_node: 0,
            target_id: crate::container_task_sections::current_target_id(),
            flags: 0,
            sections: required_sections(runtime_image_sha256, task_oid, semantic_sha256),
        }
    }

    fn commit(
        assembler: &ContainerTaskAssembler,
        input: ContainerTaskAssemblyInput,
    ) -> crate::ContainerTaskCacheCommit {
        let mut index = assembler.load_index().unwrap();
        assembler.assemble_and_commit(&mut index, input).unwrap()
    }

    #[test]
    fn loader_builds_fixed_oid_table_and_resolves_task() {
        let root = temp_root("lookup");
        let runtime_image = [7; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        commit(
            &assembler,
            input(runtime_image, 31_844, 1, CAPABILITY_ABI_VERSION),
        );

        let table = ContainerTaskLoader::new(&root)
            .load_runtime_image(runtime_image)
            .unwrap();
        assert_eq!(table.slot_count(), TASK_SLOT_COUNT);
        assert_eq!(table.len(), 1);
        assert_eq!(table.lookup(31_844).unwrap().task_oid(), 31_844);
        assert!(table.lookup(31_845).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn malformed_inner_graph_is_rejected_before_task_table_publication() {
        let root = temp_root("malformed-graph");
        let runtime_image = [12; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        let mut task = input(runtime_image, 31_844, 7, CAPABILITY_ABI_VERSION);
        let graph = task
            .sections
            .iter_mut()
            .find(|section| section.kind == CtiSectionKind::Graph.code())
            .unwrap();
        graph.data[0..2].copy_from_slice(&2u16.to_be_bytes());
        commit(&assembler, task);

        let error = ContainerTaskLoader::new(&root)
            .load_runtime_image(runtime_image)
            .unwrap_err();
        assert!(matches!(error, ContainerTaskLoadError::MalformedCti(_)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn malformed_capability_table_is_rejected_before_task_table_publication() {
        let root = temp_root("malformed-capabilities");
        let runtime_image = [13; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        let mut task = input(runtime_image, 31_844, 8, CAPABILITY_ABI_VERSION);
        let capabilities = task
            .sections
            .iter_mut()
            .find(|section| section.kind == CtiSectionKind::Capabilities.code())
            .unwrap();
        capabilities.data.extend_from_slice(&[0, 1]);
        commit(&assembler, task);

        let error = ContainerTaskLoader::new(&root)
            .load_runtime_image(runtime_image)
            .unwrap_err();
        assert!(matches!(error, ContainerTaskLoadError::MalformedCti(_)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn resource_policy_arena_must_not_exceed_slot_layout_before_publication() {
        let root = temp_root("resource-slot-arena-mismatch");
        let runtime_image = [20; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        let mut task = input(runtime_image, 31_844, 15, CAPABILITY_ABI_VERSION);
        let policy = task
            .sections
            .iter_mut()
            .find(|section| section.kind == CtiSectionKind::ResourcePolicy.code())
            .unwrap();
        policy.data[4..8].copy_from_slice(
            &((container_ipc::CTI_DEFAULT_ARENA_BYTES + 1) as u32).to_be_bytes(),
        );
        commit(&assembler, task);

        let error = ContainerTaskLoader::new(&root)
            .load_runtime_image(runtime_image)
            .unwrap_err();
        assert!(matches!(error, ContainerTaskLoadError::MalformedCti(_)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unsupported_header_flags_are_rejected_before_task_table_publication() {
        let root = temp_root("unsupported-header-flags");
        let runtime_image = [18; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        let mut task = input(runtime_image, 31_844, 13, CAPABILITY_ABI_VERSION);
        task.flags = 1;
        commit(&assembler, task);

        let error = ContainerTaskLoader::new(&root)
            .load_runtime_image(runtime_image)
            .unwrap_err();
        assert!(matches!(error, ContainerTaskLoadError::MalformedCti(_)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn foreign_target_identity_is_rejected_before_task_table_publication() {
        let root = temp_root("foreign-target");
        let runtime_image = [19; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        let mut task = input(runtime_image, 31_844, 14, CAPABILITY_ABI_VERSION);
        task.target_id = crate::container_task_sections::current_target_id() ^ 1;
        commit(&assembler, task);

        let error = ContainerTaskLoader::new(&root)
            .load_runtime_image(runtime_image)
            .unwrap_err();
        assert!(matches!(error, ContainerTaskLoadError::MalformedCti(_)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn malformed_oid_table_is_rejected_before_task_table_publication() {
        let root = temp_root("malformed-oid-table");
        let runtime_image = [15; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        let mut task = input(runtime_image, 31_844, 10, CAPABILITY_ABI_VERSION);
        let oid_table = task
            .sections
            .iter_mut()
            .find(|section| section.kind == CtiSectionKind::OidTable.code())
            .unwrap();
        oid_table.data[4..6].copy_from_slice(&1u16.to_be_bytes());
        oid_table.data.extend_from_slice(&0u16.to_be_bytes());
        commit(&assembler, task);

        let error = ContainerTaskLoader::new(&root)
            .load_runtime_image(runtime_image)
            .unwrap_err();
        assert!(matches!(error, ContainerTaskLoadError::MalformedCti(_)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn checksum_identity_is_verified_before_task_table_publication() {
        let root = temp_root("checksum-identity");
        let runtime_image = [16; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        let mut task = input(runtime_image, 31_844, 11, CAPABILITY_ABI_VERSION);
        let checksums = task
            .sections
            .iter_mut()
            .find(|section| section.kind == CtiSectionKind::Checksums.code())
            .unwrap();
        checksums.data[4..36].fill(0);
        commit(&assembler, task);

        let error = ContainerTaskLoader::new(&root)
            .load_runtime_image(runtime_image)
            .unwrap_err();
        assert!(matches!(error, ContainerTaskLoadError::MalformedCti(_)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn malformed_slot_layout_is_rejected_before_task_table_publication() {
        let root = temp_root("malformed-slot-layout");
        let runtime_image = [17; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        let mut task = input(runtime_image, 31_844, 12, CAPABILITY_ABI_VERSION);
        let layout = task
            .sections
            .iter_mut()
            .find(|section| section.kind == CtiSectionKind::SlotLayout.code())
            .unwrap();
        layout.data[4..8].copy_from_slice(&0u32.to_be_bytes());
        commit(&assembler, task);

        let error = ContainerTaskLoader::new(&root)
            .load_runtime_image(runtime_image)
            .unwrap_err();
        assert!(matches!(error, ContainerTaskLoadError::MalformedCti(_)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn corrupt_cti_blob_is_rejected_before_decode() {
        let root = temp_root("corrupt");
        let runtime_image = [8; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        let committed = commit(
            &assembler,
            input(runtime_image, 31_844, 2, CAPABILITY_ABI_VERSION),
        );
        fs::write(&committed.blob_path, b"not-a-cti").unwrap();

        let error = ContainerTaskLoader::new(&root)
            .load_runtime_image(runtime_image)
            .unwrap_err();
        assert!(matches!(error, ContainerTaskLoadError::HashMismatch(_)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn index_to_header_semantic_mismatch_is_rejected() {
        let root = temp_root("semantic-mismatch");
        let runtime_image = [9; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        commit(
            &assembler,
            input(runtime_image, 31_844, 3, CAPABILITY_ABI_VERSION),
        );
        let mut index = assembler.load_index().unwrap();
        let (key, original) = index
            .iter()
            .next()
            .map(|(key, entry)| (*key, entry.clone()))
            .unwrap();
        index.insert(
            key,
            ContainerTaskIndexEntry {
                task_semantic_sha256: [99; 32],
                ..original
            },
        );
        assembler.replace_index(&index).unwrap();

        let error = ContainerTaskLoader::new(&root)
            .load_runtime_image(runtime_image)
            .unwrap_err();
        assert!(matches!(error, ContainerTaskLoadError::IdentityMismatch(_)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unsupported_capability_abi_is_rejected() {
        let root = temp_root("abi");
        let runtime_image = [10; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        commit(
            &assembler,
            input(
                runtime_image,
                31_844,
                4,
                CAPABILITY_ABI_VERSION.saturating_add(1),
            ),
        );

        let error = ContainerTaskLoader::new(&root)
            .load_runtime_image(runtime_image)
            .unwrap_err();
        assert!(matches!(error, ContainerTaskLoadError::AbiMismatch(_)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn hot_cutover_retains_old_loaded_task_arc() {
        let root = temp_root("cutover");
        let runtime_image = [11; 32];
        let assembler = ContainerTaskAssembler::new(&root);
        commit(
            &assembler,
            input(runtime_image, 31_844, 5, CAPABILITY_ABI_VERSION),
        );
        let loader = ContainerTaskLoader::new(&root);
        let registry = RuntimeImageTaskRegistry::new();
        registry.install_from_cache(&loader, runtime_image).unwrap();
        let old_task = registry.lookup(&runtime_image, 31_844).unwrap();
        let old_hash = old_task.cti_sha256();

        commit(
            &assembler,
            input(runtime_image, 31_844, 6, CAPABILITY_ABI_VERSION),
        );
        registry.install_from_cache(&loader, runtime_image).unwrap();
        let new_task = registry.lookup(&runtime_image, 31_844).unwrap();

        assert_ne!(old_hash, new_task.cti_sha256());
        assert_eq!(old_task.cti_sha256(), old_hash);
        assert_eq!(old_task.task_semantic_sha256(), [5; 32]);
        assert_eq!(new_task.task_semantic_sha256(), [6; 32]);
        let _ = fs::remove_dir_all(root);
    }
}
