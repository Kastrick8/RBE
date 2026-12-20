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

The Controller advances the compiler-authored CTI graph and does not invent recovery behavior. Before dispatch and immediately after a synchronous adapter returns, cancellation or the execution deadline is checked against the currently running node. If observed, the runner selects that node's corresponding `cancelled` or `timeout` edge (cancellation wins if both are observed), marks the interrupted node terminal for dependency accounting, and schedules the declared handler edge instead of committing the adapter result. This post-dispatch check cannot preempt a blocked callback; adapters still need their own in-flight fuel, wall-clock, and interrupt enforcement. The exceptional path is routed only once so cleanup/error-handling nodes can execute even while the cancellation flag remains set or the original deadline has elapsed. If the node has no matching exceptional edge, execution returns the corresponding cancellation/deadline error. Capability-bearing nodes remain subject to the existing trusted-adapter boundary; this change does not grant capabilities or expand the standalone WASM admission policy.

## CTI graph validation and failure propagation

The Controller validates two distinct directed graphs before execution: activation edges (`success`, `failure`, `timeout`, `cancelled`) and scheduling dependencies. Cycles in either graph are rejected while loading the CTI, including cycles in otherwise unreachable nodes. Cycle validation uses iterative topological traversal rather than recursive graph walks, so a maximum-sized compiler graph cannot exhaust the Controller thread stack during validation. At runtime, a dispatch or interruption cause is carried through its compiler-declared failure edge and returned if that path reaches `FAIL`; a missing failure edge remains a direct terminal error. A node's output becomes the current Task output only after it has been staged successfully in the TaskArena and output slot, so a failure handler cannot observe bytes from a node whose output publication failed. This preserves the actual execution cause without allowing the CTI to invent host authority.

## Production CTI graph execution boundary

Production Task submission runs the compiler-authored graph through `TaskExecution`. GRAPH ABI v2 adds an explicit per-node binding record (artifact index, entry OID, capability slot, input/output Slot IDs, and cleanup-scope ID); GRAPH v1 remains readable as a legacy scheduling-only format and is not admitted by the production dispatcher. The current production adapter admits a deterministic single-parent chain of `WASM_BLOCK` nodes that all reference the embedded CODE artifact at index 0, with each node reading and writing only its declared arena-backed Slots, plus one bound `RETURN` and any explicitly referenced unbound `FAIL` control nodes. Fan-out and joins remain supported by the generic scheduler, but are not admitted to the production WASM shortcut until the input-binding ABI can represent and marshal multi-parent inputs. The scheduler owns node state, activation, failure routing, cancellation/timeout edges, output publication, and terminal result publication. Each WASM node is submitted to the existing isolated Environment/Swamp worker; its immutable Task pin remains held until that inner worker result is reaped.

The graph execution has its own IPC execution ID and retained result state. `AwaitResult` polls the graph result, `Cancel` sets the graph cancellation flag and interrupts the active Environment execution, and completed graph results are retained for a bounded interval. Unknown/expired graph IDs return `NOT_FOUND` rather than remaining pending forever.

GRAPH v2 validates binding presence and node-kind compatibility, Slot bounds, capability-slot bounds, Service OID range, reserved fields, and non-sentinel cleanup-scope IDs before execution. A ServiceCall binding must identify exactly one target form: either a linked REL OID or a trusted capability slot; the two cannot be mixed. Production currently enables only the shared-artifact WASM DAG subset. ServiceCall, QuickDB, CapabilityCall, Condition, and Cleanup records have typed binding shapes, but their trusted production adapters and operation-specific semantics are not yet enabled; those nodes fail closed rather than being treated as WASM or having host authority inferred.

## CTI capability table validation

The Controller decodes every CAPABILITIES entry before constructing per-request TaskExecution state. Slot IDs must be contiguous and ordered; the declared capability kind must agree with its CTI node kind; owner and operation identities must be bounded, nonempty UTF-8 without control characters; source owners must be nonempty, unique, and canonically ordered. Public HTTP declarations must use the frozen `public-http` owner. This parser validates metadata only: capability declarations do not grant access, and the existing Runtime Image/SourceId/Environment-generation authorization checks remain mandatory. Until trusted Service/QuickDB/host-capability adapters are wired, any nonempty table remains ineligible for the direct isolated-WASM shortcut.

## CTI inner-section validation before publication

A CTI container hash and header are necessary but not sufficient for loading. Before a decoded image can enter the RuntimeImage + TaskOID table, the loader validates the v1 header flags and current target fingerprint; GRAPH (including activation and dependency DAGs); SLOT_LAYOUT; CAPABILITIES; CODE header/hash/length; OID_TABLE; RESOURCE_POLICY; DEPENDENCIES; CHECKSUMS against the RuntimeImage, Task semantic identity, compiler ABI, and CODE artifact; optional DEBUG_NAMES; and LOG_EVENTS/SOURCE_FILES/SOURCE_MAP/ERROR_SITES metadata. Diagnostic source-file, source-map, and error-site entry counts are capped at 65,536; logical paths are normalized; source/symbol identities are bounded and reject control characters. Unsupported resource-policy flags/limits and unknown header flags fail closed. A malformed or foreign-target payload therefore rejects the entire Runtime Image table load; it cannot be lazily discovered after a worker has already received the Task. TaskExecution uses the same slot-layout decoder as the loader, avoiding a second interpretation of arena/slot limits. The loader also requires RESOURCE_POLICY.arena_limit not to exceed SLOT_LAYOUT capacity, and TaskExecution uses the stricter resource-policy limit for its arena. Per-execution state such as arena allocation and deadline setup remains request-local. A timeout that cannot be represented by the platform monotonic clock is rejected during TaskExecution construction rather than panicking while calculating the deadline.


## CTI graph reachability

GRAPH validation rejects nodes that cannot be reached from the entry through either a compiler-authored activation edge (`success`, `failure`, `timeout`, or `cancelled`) or a scheduling dependency (parent-to-dependent). This is separate from cycle detection: a graph may be acyclic and still contain a disconnected node that no execution path can visit. Such a CTI is rejected before Task publication rather than allowing the runtime to silently ignore part of the compiled image.


The GRAPH entry node must also have an empty dependency set. TaskExecution seeds only that node. Runtime state is tracked per node (Pending, Armed, Ready, Running, Completed, Failed, Interrupted, or Returned) alongside a remaining-dependency counter. When a node reaches terminal completion, each dependency successor's counter is decremented once; an activated successor enters the FIFO ready queue only when its counter reaches zero. This prevents duplicate activation/re-execution and keeps joins pending until their last dependency completes. The current dispatcher is synchronous, so ready branches execute serially in deterministic queue order; this implements dependency fan-out and join correctness, not concurrent branch execution. Cancellation and deadline checks occur between dispatch calls; a future in-flight WASM/Service adapter must provide its own interrupt/fuel/wall-clock enforcement because this synchronous callback cannot preempt a blocked dispatch. Cleanup currently relies on explicit compiler-authored exceptional edges; the automatic cleanup-scope metadata/executor from the CTI design is not implemented in this graph ABI yet. GRAPH ABI v2 now carries explicit per-node binding metadata and TaskExecution stages each node's output into its declared Slot before dependent nodes run. The currently enabled production subset is a shared-CODE-artifact WASM chain; arbitrary multi-artifact execution, typed multi-input joins, and trusted Service/QuickDB/capability/cleanup adapters remain outside that subset. An entry with prerequisites is rejected during CTI loading rather than failing after execution begins.
