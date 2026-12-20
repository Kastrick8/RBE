# OID feature information

Status: design contract for the OID cache compatibility/telemetry sidecar. This does not change the OID index, record format, or native ABI.

## Runtime file

RELC may maintain `.cache/compiler/oid/feature.info` beside the authoritative `index`. The file is a replaceable, atomically-written observation record. It is not an allocator, identity source, Vault authority, or permission grant. If it is missing, malformed, stale, or incompatible, the compiler/runtime must be able to rebuild it from the index and live process state.

The OID index remains authoritative for slot ownership and generation. Vault remains authoritative for trusted index state. `feature.info` must never override either.

## Version and compatibility fields

The first schema should include:

- `schemaVersion`: version of this sidecar schema.
- `oidIndexFormatVersion`: observed index format version.
- `oidNativeAbiVersion`: observed native OID ABI version.
- `oidWidthBits`: width of the encoded OID value (currently 16).
- `oidCompilerAbi`: exact compiler ABI identifier.
- `indexGeneration`: OID index generation observed when this snapshot was written.
- `target`: OS, architecture, ABI, pointer width, and endianness.
- `writerVersion`: RELC/RBE build identifier that wrote the snapshot.
- `lastObservedAtUnixMs`: UTC Unix-epoch milliseconds of the latest successful observation.

The width is explicit even though it is derivable from the current ABI. A future 64-bit OID transition must not infer the old width from the new process's native pointer width.

## Capacity and allocation telemetry

Record bounded counters, not per-operation histories:

- total slots in each OID class/range;
- allocated and free package OIDs;
- allocated and free linked-REL OIDs;
- active Runtime Image pins and active native Service worker leases;
- current and high-water index generation;
- number of records materialized, updated, retired, and reclaimed since the counter epoch;
- cache bytes by index, records, and assembled Service artifacts;
- last successful allocation/reconciliation time and last cache rebuild time.

Counters are diagnostic. They must not be used to decide whether an OID is free; that decision comes from the validated index and pin registry. Do not persist source contents, secrets, capability tokens, or user payloads in this file.

## Legacy server compatibility

A future OID-width migration must use an explicit protocol handshake. Each running server/worker reports the OID ABI identifier, width, index format, and generation it understands. A newer compiler may retain a legacy 16-bit view only while the old server/worker is alive and only if every OID used by that process is representable and its pinned index generation remains available.

Rules:

1. Never truncate a 64-bit OID into a 16-bit value.
2. Never reinterpret an old OID under a new address-space map.
3. Keep the legacy index/record view immutable for the lifetime of processes pinned to it.
4. Allocate new-width OIDs in a separately versioned index/ABI namespace; do not mix widths in one record table.
5. Reject a handshake when the peer's ABI is unknown or when a required OID cannot be represented.
6. Retire the legacy view only after all server, worker, and Runtime Image leases for it have ended.

The sidecar can help identify the last observed ABI and live compatibility population, but it is not proof that a process is alive. The lifetime/pin registry and worker handshakes provide that proof.

## Update and recovery behavior

Write the sidecar atomically after a successful index transaction or telemetry snapshot. Include the index generation it describes. Readers must treat a generation mismatch as stale metadata and recompute it; they must not repair or roll back the authoritative index from sidecar values.

A crash between index commit and sidecar replacement is expected and safe. The next process reconstructs the sidecar. Sidecar write failure must not turn a successfully committed index transaction into an ambiguous partial commit; report telemetry failure separately.

## Current implementation boundary

The current index uses `u16` OIDs and has a fixed 65,536-slot map. The existing Runtime Image pinning prevents retired dynamic OIDs from being reused while old images/workers still hold them. `engine-rel::oid_feature_info` now provides a versioned JSON snapshot writer/reader, atomic replacement, index-generation matching, OID range allocation counts, materialized-record inventory, per-kind counts, and cache byte accounting. The snapshot records the current package/REL allocation counts, materialized record inventory, per-record-kind counts, and index/record byte usage. Live Runtime Image pins, native worker leases, cumulative update/retire/reclaim counters, allocation timestamps, rebuild timestamps, and assembled Service artifact bytes are represented as unavailable (`null`) until their authoritative registries/accounting APIs are exposed. The generation high-water field currently records the observed generation; historical high-water tracking remains unavailable. The writer is an explicit telemetry operation; callers must invoke it after a successful index transaction or when a fresh snapshot is needed. Its failure must be handled separately from the already-committed index.\n\nThe process handshake, dual-width compatibility adapter, and immutable legacy-index lease registry are not implemented. The current snapshot records the observed 16-bit ABI only; it does not claim to make a 64-bit migration safe by itself.
