# OID feature information

Status: implemented best-effort telemetry for the current OID ABI. This does not change the OID index, record format, or native ABI.

## Runtime file

RELC maintains `.cache/compiler/oid/feature.info` beside the authoritative `index`. The sidecar is a replaceable, atomically written observation snapshot. It is not an allocator, identity source, Vault authority, or permission grant.

The OID index remains authoritative for slot ownership and generation. Vault remains authoritative for trusted index state. A missing, malformed, stale, or incompatible sidecar is discarded and regenerated from the current cache.

The writer is refreshed after index persistence/replacement and record write/removal. Sidecar failure is intentionally best-effort: it must never turn a successful index or record transaction into a failed/ambiguous transaction.

## Schema

The versioned JSON snapshot records:

- `schemaVersion`: sidecar schema version.
- `oidIndexFormatVersion`, `oidNativeAbiVersion`, `oidWidthBits`, and `oidCompilerAbi`: exact current ABI metadata. OIDs remain 16-bit in this implementation.
- `indexGeneration` and `indexGenerationHighWater`: observed index generation. Historical high-water tracking is not yet available.
- `target`: OS, architecture, ABI, pointer width, and endianness.
- `writerVersion` and `lastObservedAtUnixMs`.
- Fixed Done, RBE core, RBE reserved, and EndPackage slot-class capacities.
- Package and linked-REL slot totals, allocated counts, and free counts.
- Fixed reserved/core slot class capacities.
- Materialized record count, unreadable record count, per-record-kind counts, and index/record byte usage.

The sidecar does not store source contents, secrets, capability tokens, or user payloads.

## Unavailable telemetry

The current code intentionally writes `null` for values that do not yet have an authoritative runtime source:

- active Runtime Image pins;
- active native Service worker leases;
- cumulative updated, retired, and reclaimed record counters;
- last allocation and cache rebuild timestamps;
- assembled Service artifact bytes.

These values must not be guessed from stale cache contents or treated as zero. They can be populated when the corresponding lease registries and accounting APIs become authoritative.

## Staleness and recovery

Readers compare the sidecar's schema, index format, native ABI, compiler ABI, target, and generation against the loaded index. A mismatch means the sidecar is stale and must be rebuilt; it never repairs or rolls back the index.

A crash between index commit and sidecar replacement is expected and safe. The next cache write or explicit telemetry refresh recreates the snapshot. Sidecar write errors remain separate from the committed OID transaction.

## Scope

This sidecar records the current 16-bit OID format; it does not alter the authoritative index or native ABI.
