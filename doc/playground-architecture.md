# PlayGround, warm execution pools, telemetry and compiled routes

**Status:** architecture proposal; not implemented.  
**Recorded:** 2026-12-01  
**Origin:** RBE runtime architecture discussion.

This document records the direction for replacing the OS-centric “sandbox” framing with a general machine execution environment named **PlayGround**. It is a design note, not a claim that the described pools, metrics, log store or .croute pipeline already exist.

## 1. PlayGround replaces the generic Sandbox concept

PlayGround is the machine-level execution environment for RBE. It should be designed for servers and ordinary machines, rather than assuming Windows Server or any one operating system.

The OS-specific isolation mechanisms remain implementation backends. The public runtime concept is the same across platforms:

- **Memory pools:** capacity reserved or pre-committed ahead of task admission, with explicit per-pool limits and accounting.
- **CPU / execution pools:** worker slots and scheduling budgets kept ready for incoming work.
- **Warm workers:** long-lived worker processes with the runtime initialized before a request arrives.
- **Isolation backends:** platform-specific controls behind a common PlayGround policy and lifecycle interface.

The goal is to reduce avoidable setup and allocation latency. It cannot remove actual hardware contention or guarantee admission when the machine is out of capacity. PlayGround should reserve available resources early and apply backpressure when its configured capacity is exhausted, rather than pretending the hardware is unlimited.

### Resource-pool behavior

Each pool needs:
- a configured capacity and a currently available/reserved/active count;
- admission limits and queue/backpressure behavior;
- per-task ownership and cleanup;
- idle reclamation and pressure response;
- metrics for allocation latency, wait time, exhaustion and reclamation;
- isolation between tenants or execution classes where required.

Memory pre-allocation should be measured against the OS's actual commitment and overcommit semantics. “Reserved” virtual address space is not automatically equivalent to physically resident memory.

## 2. Warm worker lifecycle and dynamic WASM

A warm worker should keep expensive process/runtime initialization alive, but it should not assume that every future WASM module is known when the worker starts.

Proposed lifecycle:

1. Start a worker process for a PlayGround execution class.
2. Initialize the runtime engine, host-call ABI, linker/import registry, logging and sandbox backend.
3. Keep the worker idle and ready to accept a task.
4. When a route is dispatched, resolve its compiled route artifact and module dependencies.
5. Load or reuse the compiled module from a bounded cache.
6. Create a fresh invocation state (Store and Instance for Wasmtime) for that task.
7. Execute under the task's limits and capability set.
8. Tear down invocation-local state and return the worker to the ready pool.

The module cache key must include at least the compiled artifact hash, runtime/compiler compatibility identity, host-call ABI version, enabled features and target compatibility. Cache entries need a memory budget and eviction policy.

A fresh Store/Instance per invocation is the initial isolation boundary. Reusing linear memory between unrelated invocations or trying to reset it with copy-on-write tricks should not be the default design.

The worker process itself can stay warm across tasks. A hard parent watchdog/process kill remains necessary even if guest-level interruption is added.

## 3. RELC module linking and .croute

RELC already owns WASM compilation. The missing layer is integration between compiled modules and the Container/route runtime.

The desired flow is:

1. A route declares the module exports it imports.
2. The compiler/linker resolves those imports against the selected module versions.
3. It validates export names, signatures, capabilities and host ABI compatibility.
4. It compiles or links the route together with the required module exports.
5. It emits a ready-to-execute .croute artifact backed by compiled WASM.

Illustrative syntax only (not finalized):

    import[storage.table] from storage.module

The intended behavior is that the route is compiled with the selected storage.table export available through the module boundary. The exact REL grammar and whether the compiler statically links, packages multiple compiled modules, or uses a runtime module table remain open design decisions.

A .croute should carry enough metadata to reject stale or incompatible artifacts before execution:

- route artifact and source identity;
- hashes/versions of all linked module dependencies;
- export/import bindings and function signatures;
- RELC/compiler version and target identity;
- host-call ABI version;
- required capabilities and resource profile;
- integrity checksum or signature where required.

The route artifact should be executable without recompiling its module dependencies on every request. Dynamic module loading remains possible for artifacts not already resident in the worker cache.

## 4. Structured telemetry and dashboard

Telemetry should be a first-class RBE runtime subsystem, not only diagnostic log output.

Proposed storage root:

    rbe.sys.c.tel/
    ├── telemetry.json
    ├── metrics/
    │   ├── minute/
    │   └── hourly/
    └── logs/
        └── YYYY/MM/DD/
            └── segment-*.jsonl

The root telemetry.json is a current dashboard snapshot. It should be inexpensive to read and safe to regenerate from the underlying counters/segments where feasible.

### Dashboard metrics

- **Success rate / error rate:** counts and ratios over a defined rolling window.
- **EHPM:** endpoint hits per minute.
- **Top routes:** route identity and hit count, with bounded cardinality.
- **Latency:** at least p50, p95 and p99 by route or route class.
- **Worker pools:** warm, busy, idle, starting, unhealthy and capacity-exhausted workers.
- **Queueing:** queue depth, queue wait time and admission rejections.
- **Resource use:** memory pool usage/pressure, CPU time and WASM fuel where available.
- **Runtime health:** worker restarts, sandbox setup failures, module-cache hit/miss and compilation/load durations.

Metrics need explicit aggregation windows, update cadence, reset semantics and cardinality limits. EHPM should be a measured rate over a documented interval, not a lifetime counter mislabeled as a per-minute rate.

### Container request logs

Store structured per-request records in append-only JSONL segments. A record can include:
- timestamp, request ID/trace ID and worker ID;
- route, method, protocol and outcome;
- request and response headers;
- status code and response size;
- queue wait, execution duration and total duration;
- selected resource/capability profile;
- bounded error details and relevant runtime diagnostics.

“Everything” must not mean secrets or unbounded payload capture. Authorization, cookies, API keys, session identifiers and other sensitive headers must be redacted by default. Request/response bodies should be opt-in, size-limited and governed by retention policy. Logs need rotation, quotas, integrity handling and a clear failure policy when storage is full.

## 5. Cross-platform isolation boundary

PlayGround owns a common policy interface, but platform enforcement stays native:

- Linux: namespaces, seccomp, Landlock and cgroup controls where supported.
- Windows: Job Objects, restricted tokens and AppContainer capabilities where supported.
- macOS: the supported process/sandbox mechanisms available to the deployment model.

A platform backend must report exactly which controls were applied. Unsupported controls must not be silently treated as successful isolation. Resource pools and warm workers are independent of a specific OS sandbox implementation.

## 6. Suggested implementation sequence

1. **PlayGround contract:** resource classes, pool lifecycle, admission/backpressure, worker lifecycle and platform capability reporting.
2. **Warm worker prototype:** persistent child worker, runtime initialization once, fresh invocation state per task, hard watchdog retained.
3. **Dynamic module cache:** bounded compiled-module cache and compatibility-aware keys.
4. **RELC integration:** formal import/export syntax, dependency resolution, ABI/capability validation and .croute artifact metadata.
5. **Telemetry pipeline:** structured events and metrics first, then JSON snapshot and rotating request-log segments.
6. **Dashboard:** success/error rates, EHPM, top routes, latency, pool state and runtime health.

## 7. Relationship to current crate inventory

The crate audit identifies rbe-group-memory (group-memory/) as currently disconnected from Cargo's executable dependency graph. It may be a candidate implementation home for part of PlayGround's memory-pool work, but its present API and design must be reviewed before wiring it into production. Keeping it outside default builds prevents its dependencies from being compiled until a real consumer exists.

The existing container/crates/execution-engine remains the WASM execution integration point. The Container/route-linking layer should consume RELC artifacts rather than duplicate RELC's compiler implementation.
