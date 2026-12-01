# LES — Language Executor System

**LES (Language Executor System)** is RBE's unified managed runtime, downloader, installer, and script-execution workspace. Every part of RBE's language runtime lifecycle lives cleanly under `les/` instead of scattered top-level `install-*` folders.

## Directory Layout

| Folder | Crate ID | Responsibility |
| :--- | :--- | :--- |
| `les/core` | `les-core` | Runtime identity catalog (`NodeJs`, `BunJs`, `Python`, `PyPy`, `Codon`, `Git`), OS/hardware compatibility rules, and cache path planning. |
| `les/scripter` | `les-scripter` | **LES → `S` (Scripter):** Validates and plans `.sh`, `.bat`/`.cmd`, and `.ps1` execution strictly for `container-runtime`. |
| `les/request` | `rbe-install-request` | Install request grammar, registry lookup paths, and system-runtime manifest requests (moved from `install-request`). |
| `les/executor` | `rbe-install-executor` | Pinned toolchain, worker launch, and execution staging plans (moved from `install-executor`). |
| `les/orchestrator` | `rbe-install-orchestrator` | Dependency graph orchestration and install planning (moved from `install-orchestrator`). |
| `les/runtime` | `rbe-install-runtime` | Trusted HTTPS downloader, SHA-256 verifier, archive extractor, and atomic runtime hydrator (moved from `install-runtime`). |

## Supported Runtimes (`les-core`)

> `rbe.sys.rust` has been removed from LES. RBE itself is compiled Rust, so Rust script compilation is intentionally excluded from managed runtime hydration.

| Identity | Runtime | Version Policy | Selection |
| :--- | :--- | :--- | :--- |
| `rbe.sys.nodejs` | Node.js | Any version supported on the running `(os, arch)` | `.js`, `.mjs`, `.cjs` |
| `rbe.sys.bunjs` | Bun | Any version supported on the running `(os, arch)` | `.ts`, `.mts`, `.cts` |
| `rbe.sys.python` | CPython | Pinned managed manifest | `.py` |
| `rbe.sys.pypy` | PyPy (JIT) | Pinned managed manifest | Explicit `script.runPyPy(...)` |
| `rbe.sys.codon` | Codon (compiled Python) | Pinned managed manifest | Explicit long-running Python compute |
| `rbe.sys.git` | Portable Git | Pinned managed manifest | Internal deployment source fetch |

## LES → `S` (Scripter)

`les/scripter` validates OS scripts before handing them to `container-runtime`:

- `.sh` — Linux / macOS
- `.bat`, `.cmd` — Windows
- `.ps1` — Windows / Linux / macOS

All plans require symbolic `$$/` or `??/` paths, fail closed on OS mismatch or traversal, and never spawn host processes outside `container-runtime`.

## Build & Test

```bash
cargo test --manifest-path les/Cargo.toml
```
