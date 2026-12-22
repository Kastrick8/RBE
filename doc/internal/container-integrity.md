# Container dependency integrity

The production backend requires a separately packaged container executable.
The container is **not** embedded inside `backend.exe`.

## Release layout

```text
dist/<target>/
├── backend.exe       # Windows example
├── settings.json
├── api/
├── module/
└── dep/
    └── container.exe
```

Linux uses `backend` and `container` instead of `.exe`.

## Build-time binding

The combined build must compile `container` (`container/bin/`, binary `container-bin`) first and set:

```text
RBE_CONTAINER_BIN_PATH=<exact-built-container-binary>
```

When that variable is present, `engine/crates/backend/build.rs`:

1. SHA-256 hashes the exact container bytes.
2. Determines the build ID from `RBE_BUILD_ID`, or the current Git commit when unset.
3. Records the Rust target triple.
4. Loads `RBE_CONTAINER_SIGNING_PRIVATE_KEY` from the release environment.
5. Creates an Ed25519 signature over the canonical statement:

```text
RBE-CONTAINER-INTEGRITY-V1
sha256=<container-sha256>
build_id=<build-id>
target=<target-triple>
```

The backend executable contains the resulting SHA-256, build ID, target, public key, and signature as generated Rust constants.

The private signing key is never written into the repository, backend binary, container binary, `dist/`, or an integrity sidecar file.

## Runtime verification

Before starting the container process, the backend resolves:

```text
<backend-directory>/dep/container(.exe)
```

It refuses to start the backend if the dependency is missing, the SHA-256 differs, the embedded metadata signature is invalid, or the backend was compiled without a bound container signature.

The verification order is:

```text
container exists
    ↓
SHA-256 matches
    ↓
Ed25519 signature verifies
    ↓
container process starts
```

The signature covers the container hash **and** build/target identity, preventing a valid signature from one build from being reused with mismatched metadata.

## Signing key

The release environment must provide a 32-byte Ed25519 private key as 64 hexadecimal characters:

```powershell
$env:RBE_CONTAINER_SIGNING_PRIVATE_KEY = "<64-hex-characters>"
```

A release/CI secret store should provide this value. It must never be committed.

For a production release, the corresponding public key is compiled into `backend.exe` and may safely be distributed with the binary.

## Important

Changing or replacing `dep/container(.exe)` after the build causes backend startup to fail. Changing the expected hash/signature requires rebuilding `backend.exe` with the release signing key.

A simple self-hash of `backend.exe` is intentionally **not** used: such a self-reference is circular. Authenticating the backend itself requires an external code-signing mechanism in addition to this container dependency signature.

## Runtime crash supervision

The verified container dependency is now supervised continuously, not only at
scheduled refresh time. Backend polls the owned child at a bounded interval. An
unexpected exit keeps the existing `ContainerClient` generation unavailable only
until a cryptographically verified replacement becomes healthy; backend then
atomically retargets the shared client to the replacement endpoint. Rapid
failures use exponential backoff from 250 ms up to 30 seconds, and a process
that survives the stable window resets accumulated crash attempts.

Scheduled rolling refresh remains a separate path: backend asks the healthy
container to drain, starts and verifies a replacement, switches IPC, and only
then releases the old process. A planned refresh is therefore not reported as a
crash and does not inflate crash-loop attempts.

When HostBootstrap granted CONTROL ER, an unexpected container exit also emits
a bounded authenticated `ProcessExitReport` before replacement. The report
contains only the stable component/image identity, PID, exit code or Unix
signal, uptime, previous recovery attempts, endpoint generation, configured
environment count, runtime phase, supervision scope, and a fixed activity label.
The container authentication token, request payloads, execution data, Vault
credentials, Runtime ENV values, and worker memory are never included. CONTROL
ER may increase the minimum recovery delay, but it cannot exceed the local
30-second cap or permanently stop this critical process; BASIC/dead/timed-out
ER falls back to the local supervisor.


## CTI graph interruption behavior

The Controller advances the compiler-authored CTI graph and does not invent recovery behavior. Cancellation and the execution deadline are checked before dispatch and after each parallel ready-node batch. If an interruption is observed after a batch, every in-flight node in that batch is marked interrupted and follows its own corresponding `cancelled` or `timeout` edge (cancellation wins if both are observed); no output from that interrupted batch is committed. The exceptional path is routed only once. If any in-flight node has no matching exceptional edge, execution returns the corresponding cancellation/deadline error. This post-dispatch check cannot preempt a blocked callback; each adapter still needs its own in-flight fuel, wall-clock, and interrupt enforcement. Capability-bearing nodes remain subject to the existing Runtime Image/SourceId/Environment-generation broker authorization.

## CTI graph validation and failure propagation

The Controller validates two distinct directed graphs before execution: activation edges (`success`, `failure`, `timeout`, `cancelled`) and scheduling dependencies. Cycles in either graph are rejected while loading the CTI, including cycles in otherwise unreachable nodes. Cycle validation uses iterative topological traversal rather than recursive graph walks, so a maximum-sized compiler graph cannot exhaust the Controller thread stack during validation. At runtime, a dispatch or interruption cause is carried through its compiler-declared failure edge and returned if that path reaches `FAIL`; a missing failure edge remains a direct terminal error. A node's output becomes the current Task output only after it has been staged successfully in the TaskArena and output slot, so a failure handler cannot observe bytes from a node whose output publication failed. This preserves the actual execution cause without allowing the CTI to invent host authority.

## Production CTI graph execution boundary

Production Task submission runs the compiler-authored GRAPH v2 DAG through `TaskExecution::run_parallel`. GRAPH v1 remains readable as a legacy scheduling-only format and is not admitted by the production dispatcher. Per-node bindings identify CODE artifact index, entry OID, capability slot, input/output Slot IDs, and cleanup-scope identity. The loader validates binding presence, node-kind compatibility, Slot bounds, capability-slot bounds, Service OID range, reserved fields, and cleanup-scope sentinels before publishing a Task.

The production adapter currently admits:
- `WASM_BLOCK` nodes using the embedded CODE artifact, dispatched through the isolated Environment/Swamp worker.
- `CapabilityCall` nodes for Public HTTP and Video operations, and `ServiceCall` nodes bound to a Service capability slot. Both are authorized by the existing CapabilityBroker and trusted host dispatcher; a declaration alone never grants access.
- Service export wrappers. Native exports retain the symbolic export OID until assembly resolves it against the authoritative OID index, writes the numeric `oid-<n>` operation into the Service capability slot, and dispatches through ServiceManager's OID IPC. The native Service process accepts only a public export OID present in its verified bootstrap. Interpreted exports use the exported function name and route through ServiceManager's normal Service IPC, keeping QuickDB and other Service-local behavior inside `ServiceProgramExecutor`.
- `QuickDb` nodes routed as explicit `quickdb-<operation>` Service capabilities to the owning Service process. Each QuickDB node carries a non-sentinel cleanup-scope ID and must have a matching Cleanup node. Filter names are namespaced by graph execution ID and scope ID, so concurrent executions cannot collide.
- `Condition` nodes that consume the strict Boolean byte values `true` or `false` and follow only their selected compiler-authored branch. The unselected branch remains pending even when both arms declare the condition as a scheduling dependency.
- `Cleanup` nodes bound to the owning Service's `cleanup` capability. TaskExecution invokes these hooks automatically after success, failure, timeout, or cancellation, in descending scope-ID order. A panicking Cleanup adapter is converted into a scoped cleanup failure; the Controller continues attempting later scopes instead of unwinding the TaskExecution. The Service process drops only QuickDB filters created by that execution/scope pair.
- One bound `RETURN` and explicitly referenced unbound `FAIL` control nodes.

A Service OID operation is not an arbitrary symbol lookup: the host bridge validates the REL OID range and the native executor resolves it only against public exports. The current native ABI remains zero-argument Boolean; non-empty argument lists fail closed. Explicit graph-level Storage capability nodes are not admitted yet. WASM workers can still use the existing Environment-owned Storage path.

Ready nodes are dispatched in bounded parallel batches (production currently uses four workers), sorted by node ID, and results are committed in that same deterministic order. Dependency successors are released only after successful parent completion and output staging; failed or interrupted parents cannot release a join with missing inputs. Output Slots must be unique within a parallel graph. Multi-parent WASM nodes set `input_slot = CTI_NO_SLOT`; the Controller builds a versioned `CtiMultiInput` bundle containing ascending source-node IDs, Slot type tags, and length-prefixed arena-backed payloads. This defines input semantics for fan-out and joins instead of silently choosing one parent output. Multi-parent inputs are not yet admitted for host-capability/Service/QuickDB adapters, whose payload contracts remain single-parent. The current bundle supports arena-backed Slot values; scalar typed-value marshalling remains a separate ABI extension.

The graph execution has its own IPC execution ID and retained result state. `AwaitResult` polls the graph result, `Cancel` sets the graph cancellation flag and interrupts active Environment executions, and completed graph results are retained for a bounded interval. Unknown/expired graph IDs return `NOT_FOUND`.

Cleanup-scope execution is automatic for admitted QuickDB graphs: every QuickDB scope must have exactly one matching Cleanup node, and the Controller runs those hooks after every terminal path. The current compiler graph builder can emit the paired QuickDB/Cleanup shape, but automatic source-level scope synthesis and resource-lifetime analysis are still incomplete. Cleanup currently releases Service-local QuickDB filters; generic Environment-owned resource cleanup and explicit Storage graph nodes remain unsupported.

## CTI capability table validation

The Controller decodes every CAPABILITIES entry before constructing per-request TaskExecution state. Slot IDs must be contiguous and ordered; the declared capability kind must agree with its CTI node kind; owner and operation identities must be bounded, nonempty UTF-8 without control characters; source owners must be nonempty, unique, and canonically ordered. Public HTTP declarations must use the frozen `public-http` owner. This parser validates metadata only: capability declarations do not grant access, and the existing Runtime Image/SourceId/Environment-generation authorization checks remain mandatory. Production Service, QuickDB, Public HTTP, and Video graph calls are converted into exact broker grants and re-authorized for each dispatch. Storage remains Environment-owned and is available through the existing WASM worker adapter; an explicit graph-level Storage node is still rejected.

## CTI inner-section validation before publication

A CTI container hash and header are necessary but not sufficient for loading. Before a decoded image can enter the RuntimeImage + TaskOID table, the loader validates the v1 header flags and current target fingerprint; GRAPH (including activation and dependency DAGs); SLOT_LAYOUT; CAPABILITIES; CODE header/hash/length; OID_TABLE; RESOURCE_POLICY; DEPENDENCIES; CHECKSUMS against the RuntimeImage, Task semantic identity, compiler ABI, and CODE artifact; optional DEBUG_NAMES; and LOG_EVENTS/SOURCE_FILES/SOURCE_MAP/ERROR_SITES metadata. Diagnostic source-file, source-map, and error-site entry counts are capped at 65,536; logical paths are normalized; source/symbol identities are bounded and reject control characters. Unsupported resource-policy flags/limits and unknown header flags fail closed. A malformed or foreign-target payload therefore rejects the entire Runtime Image table load; it cannot be lazily discovered after a worker has already received the Task. TaskExecution uses the same slot-layout decoder as the loader, avoiding a second interpretation of arena/slot limits. The loader also requires RESOURCE_POLICY.arena_limit not to exceed SLOT_LAYOUT capacity, and TaskExecution uses the stricter resource-policy limit for its arena. Per-execution state such as arena allocation and deadline setup remains request-local. A timeout that cannot be represented by the platform monotonic clock is rejected during TaskExecution construction rather than panicking while calculating the deadline.


## CTI graph reachability

GRAPH validation rejects nodes that cannot be reached from the entry through either a compiler-authored activation edge (`success`, `failure`, `timeout`, or `cancelled`) or a scheduling dependency (parent-to-dependent). This is separate from cycle detection: a graph may be acyclic and still contain a disconnected node that no execution path can visit. Such a CTI is rejected before Task publication rather than allowing the runtime to silently ignore part of the compiled image.


The GRAPH entry node must also have an empty dependency set. TaskExecution seeds only that node. Runtime state is tracked per node (Pending, Armed, Ready, Running, Completed, Failed, Interrupted, or Returned) alongside a remaining-dependency counter. When a node reaches terminal completion, each dependency successor's counter is decremented once; an activated successor enters the FIFO ready queue only when its counter reaches zero. This prevents duplicate activation/re-execution and keeps joins pending until their last dependency completes. Production drains independent ready nodes in bounded parallel batches and commits outputs in deterministic order; generic `run` remains serial. Multi-parent joins receive the versioned typed-source bundle described above. Condition branches are activated only through their selected outcome edge. Cancellation/deadline checks occur between batches; adapters still need their own interrupt/fuel/wall-clock enforcement because the scheduler cannot preempt a blocked callback. Cleanup nodes are implicit terminal hooks rather than ordinary graph successors: the graph loader treats them as reachable, and TaskExecution invokes them once after the primary graph result. Automatic source-level scope synthesis remains incomplete. Production admits brokered Service/QuickDB/host-capability nodes, Condition branches, typed multi-input WASM joins, and explicit QuickDB cleanup hooks. Arbitrary multi-artifact execution, scalar typed-value marshalling, and explicit graph-level Storage nodes remain outside the admitted subset. An entry with prerequisites is rejected during CTI loading rather than failing after execution begins.
