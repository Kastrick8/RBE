# Azol (RBE) Non-Graphics GPU Acceleration & QuickDB Tiered Index Architecture Plan

This document specifies the complete architecture for optional, crash-isolated, non-graphics GPU compute acceleration in **Azol** (formerly RBE), integrated with **CTI / TEE (`Environment -> Swamp -> Worker`)**, **QuickDB**, and **`pattern_engine`**.

---

## 1. Core Architectural Principles & Non-Goals

- **Batched SIMT Coprocessor, Never the HTTP Server:** CPUs optimize for low-latency, branchy logic (HTTP parsing, routing, `FieldManager`, `rate_limit.rs`, OS syscalls). GPUs optimize for lockstep SIMT throughput (32-thread NVIDIA warps / 64-thread AMD wavefronts running the exact same instruction across massive contiguous arrays) and high-bandwidth memory (GDDR6/HBM).
- **The PCIe Crossover Rule:** Every discrete-GPU dispatch pays a host-to-device transfer and kernel-launch tax (~0.10–0.20 ms plus payload transfer over PCIe). A GPU only beats CPU when work is **heavily batched**, **math-dense**, or queries **large data kept resident in VRAM**.
- **Optional Turbocharger with Zero-Downtime TEE Fallback:** If no GPU is attached, the batch is below the crossover threshold, VRAM is full, or the GPU sidecar crashes/restarts, the exact same workload splits across Azol's existing **TEE (`TaskExecution` -> `Environment -> Swamp -> Worker`)** physical-core CPU pool with zero user code changes.
- **Strict Process Isolation:** `engine/crates/backend` never loads Vulkan, CUDA, or `wgpu` in-process. All GPU code runs in a separately signed sidecar binary (`dep/gpu-worker(.exe)`), verified and supervised using the exact SHA-256 + Ed25519 binding and exponential-backoff supervision model from `doc/internal/container-integrity.md`.
- **Zero Per-Row Metadata Bloat:** Schema versions, format magic, bit-widths, and quantization parameters live **once** in a 64-byte file/fragment header—never repeated per row.

### Strictly CPU-Only Subsystems (Do Not Offload to GPU)
- **HTTP routing, `FieldManager`, `rate_limit.rs` (`WindowedCounter`):** Single-request lookups take nanoseconds to microseconds on CPU; PCIe round-trips would be 50x–100x slower.
- **`global/ipc` (`AES-256-GCM`) & `vault/core` encryption:** Modern x86_64 (AES-NI) and ARM64 (Armv8 Crypto Extensions) encrypt 4 KB IPC frames at multi-GB/s with near-zero latency.
- **Small single-key `quickdb.rs` Bloom filter checks (<= 8 MiB):** A single lookup is a handful of L1/L2 cache hits on CPU.
- **Container & LES orchestration (`swamp.rs`, `service-controller`, `les/executor`):** Process spawning, sandboxing, and IPC scheduling are kernel/I/O-bound.

---

## 2. Non-Graphics GPU Workloads Mapped to Azol Crates

| Workload | Target Azol Crates | Minimum Batch / Condition | Typical Speedup vs. CPU | CPU-Only TEE Fallback |
| :--- | :--- | :--- | :--- | :--- |
| **QuickDB Hardware-Accelerated Index** | `engine/crates/route-engine/src/quickdb.rs`, `group-memory`, `atomic-io` | 1 query on VRAM-resident Tier 0 sub-image | 10x–40x+ | Independent 64-byte Tier 1 CPU cache-line index across Swamps |
| **CTI `Compute` Capability** | `container/controller/src/container_task_capabilities.rs`, `container_task_execution.rs`, `resource-limits`, `swamp.rs` | Pure data-parallel array (`10k+` elements) | 10x–50x | Mandatory `CODE` WASM artifact split across CPU Swamps |
| **Native Local AI / Embeddings / Reranking** | `service/controller`, `les/executor`, `group-memory` | 1 inference / embedding call (weights pinned in VRAM) | 10x–100x+ | Quantized CPU inference across Swamps |
| **Batched Crypto & Signature Verification** | `password_crypto.rs` (Argon2id), `cloud-node/src/crypto.rs` & `package/core/server` (Ed25519) | 100–10,000+ Ed25519 sigs; Argon2id bursts (note: 64 MiB/hash caps VRAM to ~100–300 concurrent) | 5x–30x (Ed25519) + CPU isolation | Bounded CPU worker pool (`MAX_WORKERS` semaphore) |
| **Bulk Storage Hashing & Compression** | `storage-sync-journal/src/lib.rs`, `cloud-node`, `archive.rs` | 10+ MiB blobs on wide PCIe (`4.0 x8+`) or VRAM-chained ops | 3x–10x (desktop PCIe only) | CPU SHA-NI / Zstd across Swamps (faster than GPU on narrow PCIe) |
| **Micro-Batched Security & Telemetry Analytics** | `security/src/ip_strikes.rs`, `core/src/metrics.rs` | Millions of buffered log rows / time-window histograms | 5x–20x | Periodic background CPU sweep |
| **Bulk Structured Ingest** | `cloud-node/src/registry_ingest.rs` | Multi-megabyte NDJSON / CSV batch streams | 3x–8x | CPU SIMD parsing (`simd-json`) |
| **Data-Parallel RELC Lowering** | `engine/crates/route-engine` (`relc`, `wasm_compiler.rs`, `native-service-lowering.md`) | Pure array `map`/`filter`/`reduce` lowered to WGSL/SPIR-V | 10x–50x | WASM / native CPU lowering |

---

## 3. End-to-End GPU Sidecar + CTI / TEE Architecture

```mermaid
flowchart LR
    REQ["HTTP / Service Request"] --> BE["backend (Pure CPU)"]
    BE --> DISP["TEE TaskExecution Dispatcher"]
    DISP --> GATE{"GPU healthy AND<br/>batch >= threshold?"}

    GATE -- "Yes (Fast Path)" --> SHM["group-memory mmap Ring<br/>+ global/ipc Control"]
    SHM --> GPU["dep/gpu-worker Sidecar<br/>(Signed SHA-256 + Ed25519)"]
    GPU --> VRAM["Capped VRAM Arena<br/>(Chunked 50-100ms Dispatches)"]

    GATE -- "No / Offline / Crash" --> SWAMP["TEE Environment<br/>Swamp Fan-Out (K Physical Cores)"]
    SWAMP --> WASM["Isolated WASM / Native Workers<br/>(Disjoint Input Slices)"]

    VRAM --> JOIN["TaskArena Output Slot"]
    WASM --> JOIN
    JOIN --> BE
```

### Crash-Proof Sidecar & Failure Matrix
The GPU sidecar runs as a standalone supervised binary (`dep/gpu-worker(.exe)`) managed by `global/pm` and `global/supervisor`. Control frames (`job_id`, `op`, `shm_offset`, `len`, `deadline_ms`) traverse `global/ipc` (`AES-256-GCM`); bulk byte arrays traverse zero-copy `group-memory` (`memmap2`) ring buffers.

| Failure / Edge Case | What Happens in `dep/gpu-worker` | What Happens in `backend` / `TaskExecution` |
| :--- | :--- | :--- |
| **No GPU present (headless VPS)** | Sidecar not started | Dispatcher routes 100% to TEE CPU Swamps / Tier 1 |
| **Driver segfault / `VK_ERROR_DEVICE_LOST`** | Only sidecar dies; `supervisor` respawns with exponential backoff (250 ms -> 30 s) | Zero dropped HTTP connections; pure CTI node transparently retries on TEE CPU Swamps before deadline |
| **Windows TDR / Linux GPU Watchdog** | Prevented by slicing dispatches into ~50–100 ms chunks; if triggered, sidecar resets | In-flight pure node falls back to TEE CPU Swamps |
| **VRAM OOM / Arena Full** | Pre-allocated VRAM cap (e.g., 50–65% of card) rejects admission *before* kernel launch | Dispatcher immediately routes job to TEE CPU Swamps |
| **Untrusted User CTI Shader** | `wgpu` + Naga compiles WGSL with automatic bounds checks and no raw pointers | Enforced VRAM & dispatch-time budgets via `container/crates/resource-limits` |

### Dual-Artifact CTI Nodes & VRAM Slot Chaining
- Extend `CompiledCapabilityKind` in `container/controller/src/container_task_capabilities.rs` with `Compute`.
- For pure, side-effect-free, data-parallel CTI nodes, RELC emits **both**:
  - **Mandatory `CODE` artifact (WASM):** Always present for TEE CPU Swamps.
  - **Optional `GPU_CODE` artifact (WGSL / SPIR-V):** Executed when a GPU sidecar is attached.
- **VRAM Slot Chaining:** When consecutive nodes (`Node A -> Node B -> Node C`) in a CTI `GRAPH ABI v2` chain are all GPU-capable, intermediate `TaskArena` slots stay pinned in VRAM (`GpuResidentSlot`) inside the sidecar—copying bytes back to host RAM only when a CPU-only node (`RETURN`, `ServiceCall`, `CapabilityCall`) consumes them.

---

## 4. Hardware Calibration & Real-World Crossover Benchmarks

At boot, `dep/gpu-worker` runs a ~50 ms calibration probe measuring:
1. Effective PCIe Host-to-Device and Device-to-Host bandwidth (`GB/s`).
2. Kernel launch + round-trip latency (`ms`).
3. Effective VRAM bandwidth (`GB/s`) vs. host TEE CPU Swamp throughput.

This automatically tunes the CPU-vs-GPU crossover per machine—critical when comparing a desktop server against an edge box like a **Raspberry Pi 5 + external RTX 5050**:

- **Raspberry Pi 5:** Broadcom BCM2712, 4x Arm Cortex-A76 @ 2.4 GHz (4 TEE Swamps) with Armv8 AES/SHA Crypto Extensions, ~11.2 GB/s LPDDR4X host RAM, single PCIe 2.0/3.0 x1 lane (~450–850 MB/s effective).
- **NVIDIA GeForce RTX 5050 (Blackwell):** 2,560 CUDA cores, 80 5th-gen Tensor Cores (421 AI TOPS), 8 GB GDDR6 @ 320 GB/s (~28x Pi 5 RAM bandwidth), 130 W TGP (requires external PSU; note ARM64 Linux PCIe/BAR quirks on Pi 5).

| Azol Workload | Pi 5 TEE (4 Swamps) | Pi 5 + RTX 5050 (PCIe 3.0 x1) | Winner & Bottleneck |
| :--- | :--- | :--- | :--- |
| **Ed25519 Batch** (10,000 sigs, 1.28 MB) | ~220–280 ms | **~7–9 ms** *(~1.7 ms PCIe + ~6 ms GPU)* | **RTX 5050 (~30x faster)** — tiny payload, heavy curve math |
| **QuickDB VRAM Index** (1.5 GB slice, 16 queries) | ~300–500 ms | **~6–13 ms** *(~0.2 ms PCIe + ~8 ms GDDR6)* | **RTX 5050 (~40x faster)** — 320 vs. 11.2 GB/s bandwidth |
| **Local AI (7B–8B Q4 in VRAM)** | ~3–6 tok/s | **~50–70 tok/s** | **RTX 5050 (~12x faster)** — Tensor Cores + GDDR6 |
| **SHA-256 Sync** (64 MiB chunks) | **~40–55 ms** *(Armv8 SHA)* | ~83 ms *(~79 ms PCIe + ~4 ms GPU)* | **Pi 5 CPU (~1.7x faster)** — PCIe 3.0 x1 straw kills streaming |
| **AES-GCM IPC** (16x 4 KB frames) | **~0.03 ms** *(Armv8 AES)* | ~0.35 ms *(launch + PCIe)* | **Pi 5 CPU (>10x faster)** — hardware AES beats PCIe |

---

## 5. QuickDB Independent Multi-Tier Architecture (50 GB – 1 TB+)

QuickDB uses **two independent hardware-specialized index formats** that both point **directly to Tier 2 (NVMe)**:
- **Tier 0 (GPU VRAM):** Only built, loaded, and executed when a GPU is attached. Optimized for coalesced linear SIMT scans at 320+ GB/s.
- **Tier 1 (CPU Host RAM):** Built strictly for CPU TEE Swamps. Optimized for 64-byte cache-line navigation, SIMD early-reject, and zero lock contention.
- **Tier 2 (NVMe Disk):** Authoritative 50 GB – 1 TB+ store holding full raw JSON, text, binary, and `fp32` records via `group-memory` file-backed `mmap` / `pread`.

```mermaid
flowchart TB
    Q["Query (Text or JSON)<br/>+ Shared CPU Dictionary"] --> PE["pattern_engine (CPU)<br/>Category Scope + Sub-Image Router"]

    PE -- "GPU Present" --> T0["Tier 0: GPU VRAM Sub-Image<br/>(128-bit vec4&lt;u32&gt; / 96-bit SoA)"]
    PE -- "CPU-Only (TEE)" --> T1["Tier 1: CPU Host RAM Sub-Image<br/>(64-Byte Cache-Line Aligned)"]

    T0 --> SCORE["pattern_engine Disambiguator (CPU)<br/>Coverage + Conflict Penalty + IDF"]
    T1 --> SCORE

    SCORE -- "Confirmed Top-K row_ids" --> T2["Tier 2: Authoritative NVMe Store<br/>(50 GB - 1 TB+ Full Records)"]
    SCORE -. "Tied / Weak Score Only" .-> PE
```

### 5.1 Shared 64-Byte Table / Fragment Header (Zero Per-Row Bloat)
Stored **once** at offset `0x00..0x3F` of every `.qdb0` (Tier 0) or `.qdb1` (Tier 1) fragment file.

```text
Offset  Size   Field
------  -----  ------------------------------------------------------------------
0x00     4 B   Magic bytes ("QDB0" for GPU fragment, "QDB1" for CPU fragment)
0x04     2 B   Format version (u16)
0x06     1 B   Index profile (0=Bridge128, 1=PQ12, 2=HybridFilter, 3=PatternTrigram, 4=Structured)
0x07     1 B   Token ID width (2=u16, 4=u32, 8=u64; u24 intentionally skipped on GPU)
0x08     4 B   Category ID (u32)
0x0C     4 B   Sub-image / Anchor ID (u32; 0 = _other fallback bucket)
0x10     8 B   Entry count N (u64)
0x18     8 B   Generation / monotonic epoch (u64)
0x20     4 B   Tier 2 fixed stride bytes (0 = variable-length with embedded u48 offset)
0x24     4 B   CRC32 / BLAKE3 header checksum
0x28    24 B   Profile-specific params (quantization codebook ID, shard bounds, reserved)
```

### 5.2 Unified Text + JSON Flattener & Auto-Widening Dictionary
Every unique word, number, and JSON field path is stored **once** in a shared CPU dictionary (1M unique tokens ~ 15 MB). No raw strings ever enter Tier 0 or Tier 1.

```text
Input JSON:
  { "brand": "NVIDIA", "gpu": { "series": "RTX", "model": 5090 } }

Flattened Token Stream (pure integer IDs):
  [ 101 ("brand"), 3 ("NVIDIA"), 102 ("gpu.series"), 4 ("RTX"), 103 ("gpu.model"), 5 (5090) ]
```

- **Auto-Widening Bit-Width (`u16 -> u32 -> u64`):**
  - Tables with <= 65,535 unique tokens start at **`u16`** (64-bit bridge slot = 8 bytes/entry, 2x density).
  - Crossing 65,535 unique tokens automatically promotes to **`u32`** (128-bit `vec4<u32>` slot = 16 bytes/entry, up to 4.29B unique tokens).
  - **`u24` is intentionally skipped on GPU** to avoid unaligned bit-shifting and boundary splits.
  - Promotion builds the wider fragment asynchronously per segment and swaps atomically via `ArcSwap` (zero query downtime).
- **O(1) Deletes:** Tracked in a separate 1-bit-per-row `alive[N/32]` bitset (~4 MB per 33M rows) so all 96/128 index bits stay 100% search data.

### 5.3 Tier 0 — GPU VRAM Byte-Level Layouts

#### Layout A: 128-Bit Skip-Gram Bridge (`vec4<u32>`, 16 Bytes, Native Aligned Load)
Preserves word/JSON order and automatically discovers missing middle tokens (e.g., querying `"nvidia 5090"` -> `(3, 5)` matches `prev=3, cur=4, next=5`, discovering bridge `4 = "RTX"`).

```text
Offset  Hex (row 42, "ASUS GeForce NVIDIA RTX 5090")      Field Breakdown
------  -----------------------------------------------   -------------------------------------
0x00:   00 00 00 03  00 00 00 04  00 00 00 05  00 00 00 2A
        ^^^^^^^^^^^  ^^^^^^^^^^^  ^^^^^^^^^^^  ^^^^^^^^^^^
        prev_id=3    cur_id=4     next_id=5    row_id=42
        ("NVIDIA")   ("RTX")      ("5090")     (direct Tier 2 row)
```

GPU per-row scoring (branchless SIMT):
- Direct token hit (`cur_id` in query): `+1`
- Exact adjacent pair (`prev_id` + `cur_id` or `cur_id` + `next_id`): `+3`
- Exact 1-hop bridge (`prev_id == q0 && next_id == q1`): `+5` (emits discovered `cur_id` bridge)

#### Layout B: 96-Bit Structure-of-Arrays (SoA, 3 Contiguous `u32` Arrays)
Avoids 12-byte unaligned cache-line splits by splitting `word0`, `word1`, and `word2` into three flat arrays so each 32-thread GPU warp reads 128 bytes in one coalesced GDDR6 fetch:

```text
VRAM Array A (word0[0..N]):  ... | idx 41: 12 B4 09 C1 | idx 42: A7 3C 91 E2 | idx 43: ...
VRAM Array B (word1[0..N]):  ... | idx 41: 88 A1 73 04 | idx 42: 5D 08 F4 B1 | idx 43: ...
VRAM Array C (word2[0..N]):  ... | idx 41: 6C 22 50 9D | idx 42: C2 9E 04 7A | idx 43: ...
```

Supported 96-bit SoA profiles (selected by header byte `0x06`):
- **Pure Similarity (PQ12 / SimHash):** 12x `u8` Product Quantization codes (12 KB lookup table in GPU shared memory) or 96 raw sign bits (`3x XOR + popcnt`).
- **Hybrid Filter + Search:** `word0` = `8b category | 8b flags | 16b range`, `word1..word2` = 64-bit search code (warp skips `word1..word2` if `word0` fails).
- **Sound Pattern / Trigram Prefilter ("Trust me bro" filter for `"nvidia 5090"`):**
  - `word0` = `15b 3-char prefix ("nvi") | 5b word len (6) | 12b tail hash ("dia")` -> `0x6D50_64E2`
  - `word1` = exact `u32` number (`5090`) -> `0x0000_13E2`
  - `word2` = 32-bit trigram signature mask (`"nvi","vid","idi","dia","509","090"`) -> `0x8420_91A5`
  - GPU check: `((word2[i] & q_mask) == q_mask) && (word1[i] == 5090)` (zero false negatives; minimum 3 chars or exact number required).

### 5.4 Tier 1 — CPU Host RAM Byte-Level Layout (Zero-Bloat 64-Byte Cache Line)
Every entry is `#[repr(C, align(64))]`—matching **1 exact CPU cache line** on x86_64 and ARM64. Sharded per TEE Swamp for lock-free L2 cache hits, using software prefetching (`_mm_prefetch` / `prfm pldl1keep`) and branchy tree/graph navigation instead of brute-force linear scans.

```text
Offset  Hex Bytes (row 42, 64 bytes = 1 CPU cache line)     Zero-Bloat Field Breakdown
------  -----------------------------------------------     -------------------------------------------
0x00:   A7 3C 91 E2 5D 08 F4 B1 C2 9E 04 7A 19 03 8B 4F     [00..15] Full 128-bit SIMD early-reject tag
                                                                     (1 native NEON / SSE / AVX2 load)

0x10:   7F 12 E8 44 9B 05 C1 3A 6D F0 22 8E 14 A9 55 0C     [16..31] 16-byte fine payload (PQ/Int8/tokens)

0x20:   3B 81 04 D2 66 90 1A FE 00 00 00 11 00 00 00 29     [32..39] +8 bytes fine payload (24 B total)
                                                            [40..43] graph / tree neighbor 0 (idx 17)
                                                            [44..47] graph / tree neighbor 1 (idx 41)

0x30:   00 00 01 C4 00 00 08 02 00 00 00 04 A2 10 03 E8     [48..51] graph / tree neighbor 2 (idx 452)
                                                            [52..55] graph / tree neighbor 3 (idx 2050)
                                                            [56..61] u48 Tier 2 NVMe offset (303,632; <=256 TB)
                                                            [62..63] u16 Tier 2 record length (1,000 B)
```
*(If Tier 2 uses fixed-stride records, bytes `0x38..0x3F` are omitted and reclaimed for 32 bytes of fine payload or 2 additional neighbor links. For exact multi-word text lookups, Tier 1 pairs with a compact dictionary -> Roaring Bitmap inverted index.)*

---

## 6. `pattern_engine` & 1 TB Lazy Persistent Sub-Image Lifecycle

At **1 TB** (~330M rows, ~21 GB flat Tier 0 index), a monolithic index overflows 8 GB VRAM and cannot be rebuilt on restart. `pattern_engine` solves this with **auto-discovered sub-images**, **lazy on-demand fragmentation**, and **atomic disk persistence**.

```mermaid
flowchart LR
    Q["Query: 'nvidia 5090'<br/>Dict -> (3, 5)"] --> PE["pattern_engine<br/>Route: gpu/nvidia"]
    PE --> LRU{"Sub-Image in<br/>VRAM / RAM LRU?"}

    LRU -- "Warm Hit (~1.1 ms GPU / ~4.8 ms TEE)" --> SCAN["Scan 180 MB Fragment<br/>-> Top ~64 Candidates"]
    LRU -- "Cache Miss" --> DISK{"Saved .qdb0/.qdb1<br/>on NVMe?"}

    DISK -- "Yes (Post-Restart, ~6.5 ms)" --> LOAD["mmap / Page-In from NVMe<br/>(Zero 1 TB Rebuild)"]
    LOAD --> SCAN

    DISK -- "No (1st Cold Query, ~165 ms)" --> BUILD["Lazy Fragment Build from Tier 2<br/>+ atomic-io Save to NVMe"]
    BUILD --> SCAN

    SCAN --> DISAMB["pattern_engine Disambiguate<br/>Coverage + Conflict + IDF"]
    DISAMB --> T2["Tier 2 NVMe Exact Top-K Fetch"]
```

### Disambiguation & Proof (`ASUS GeForce NVIDIA RTX 5090` vs. `ASUS GeForce AMD RTX 5090`)
- **One-Shot Candidate Sweep:** Tier 0/1 returns the top ~64–128 candidates in a single pass—no PCIe ping-ponging.
- **Coverage & Conflict Penalty:** Both candidates match `5090` (`5`) and bridge `RTX` (`4`), so `5090` alone is insufficient proof. `row 42` covers **both** `NVIDIA` (`3`) and `5090` (`5`) with zero conflicts; `row 99` misses `3` and contains competing token `AMD` (`7`) in the brand slot, receiving a heavy conflict penalty.
- **Automatic Rarity Weighting (IDF):** Dictionary frequencies automatically down-weight common tokens (`"ASUS"`, `"Pro"`) and up-weight rare, specific token pairs (`NVIDIA` + `5090`).
- **Conditional Query Expansion:** Only if top scores are tied or weak does `pattern_engine` expand the query using learned co-occurrence bridges (e.g., pulling in `4 = RTX`) for a second targeted lookup.

### Auto-Sub-Category Discovery & Guardrails
- **Incremental Streaming Counters (No Boot-Time Full Scan):** As rows are ingested, `pattern_engine` tracks lightweight token frequency, positional predictability, and **co-occurrence exclusivity** (Pointwise Mutual Information).
- **Stop-Word Rejection:** Frequent generic words (`"Pro"`, `"Black"`, `"Edition"`) co-occur across all brands (low exclusivity) and are rejected. High-exclusivity anchors (`"NVIDIA"` strongly predicts `"RTX"`/`"GeForce"` and rarely co-occurs with `"Radeon"`) are promoted to sub-categories (`gpu/nvidia`, `gpu/amd`).
- **Fragmentation Bounds:** Only split when an anchor owns >= 2% of its parent category; cap at 32–64 sub-images per category; route all remaining rows to `<category>/_other`.

### Persistence, Crash Safety & Write Synchronization
- **Atomic On-Disk Fragments (`atomic-io`):** Every lazily built sub-image (`gpu_nvidia.qdb0`, `gpu_nvidia.qdb1`) and the `pattern-image` manifest are written atomically to NVMe with generation IDs and checksums. Restarts reload manifests and hot fragments directly from NVMe with **zero 1 TB rebuild**.
- **Fixed VRAM / RAM LRU Eviction:** Hot sub-images stay pinned in the GPU sidecar's capped VRAM arena (e.g., 5 GB of 8 GB); cold sub-images evict cleanly and page back in from NVMe when queried again.
- **Write / Delete Sync Without Doubling Write Latency:** New inserts append to a small in-memory **delta buffer** (searched alongside the active sub-image in microseconds) and merge into the persisted `.qdb0`/`.qdb1` fragments asynchronously during background compaction, while deletes flip a single bit in the `alive[N/32]` bitset.