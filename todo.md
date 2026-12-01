# RBE — Master TODO & Planned Upgrades

> Active engineering backlog for `kastrick8/rbe`. Keep completed items pruned and move finished architecture specs into `doc/`.

## 1. Docker / VM Isolation Controller (`.rbe.docker` + `settings.json`)

* \[ \] **Admin-space authorization gate:** Require explicit Admin-space permission before `backend` (Controller) can provision or manage containers/VMs via a Docker socket or VM interface.

* \[ \] **`settings.json` toggle & runtime mode:** Add top-level Docker/VM controller settings supporting:

  * `enabled: bool` (fail-closed `false` by default)

  * `isolation_mode`: `"shared"` (1 single container for all services) vs `"per-service"` (dedicated VM/container per `.service`)

  * `interface`: Docker socket / OCI runtime / VM provider endpoint

* \[ \] **`.rbe.docker` descriptor file:** Pair `.rbe.docker` with `settings.json` to control:

  * Service naming convention (e.g., `auth.service` + `auth.rbe.docker`)

  * Per-service enable/disable flag (`enabled = true | false`)

  * Resource allocation overrides (CPU/RAM bounds) separate from the primary `Container` process

* \[ \] **Controller vs Execution Core boundary:**

  * `backend` remains the Controller that reads `settings.json` + `.rbe.docker`, validates Admin-space authority, and provisions/attaches the target container or VM.

  * `container-runtime` remains the Execution Core running inside each provisioned container/VM for all service logic, tasks, and outputs.

## 2. LES (Language Executor System) — `les/`

* \[x\] Create dedicated `les/` workspace with `les/README.md`, `les-core`, and `les-scripter` (`LES -> S`).

* \[x\] Drop `rbe.sys.rust` from LES runtime targets (RBE itself is compiled Rust; no need to compile Rust scripts as managed runtimes).

* \[ \] Wire `les-core` into `install-request` and `install-runtime` to replace legacy `rbe.sys.rust` enum variants and enable OS/hardware-gated Node.js & Bun.js version selection.

* \[ \] Add `.tar.gz` and `.tar.xz` archive extraction to `install-runtime/src/system_runtime.rs` (currently ZIP/raw only).

* \[ \] Add `rbe.sys.codon` (compiled fast-Python alternative for long-running compute tasks) registry manifests alongside `rbe.sys.python` and `rbe.sys.pypy`.

* \[ \] Bind `les-scripter` (`.sh`, `.bat`, `.ps1`) directly into `container-runtime` (`container-bin` + `sandbox-primitives`) with capability-gated execution and zero ambient `PATH` fallback.

* \[ \] Add standalone `rpx runtime hydrate` CLI command for prehydrating LES runtimes in production builds.

## 3. Existing RBE Cleanup & Remaining Fixes

* \[ \] **FLD-033 (`route-engine/src/discovery.rs`):** Reject duplicate `Authorization` and `Proxy-Authorization` headers instead of comma-joining them.

* \[ \] **Managed package builds (`LIB-022` / `LIB-025`):** Connect `backend install` to the managed build executor instead of rejecting packages that declare build steps.

* \[ \] **REL host builtins:** Complete REL evaluator dispatch, Container one-shot script binding, and Route-WASM archive warming (`doc/rel-host-capability-status.md`).

* \[ \] **Dead-code audit:** Review and either wire or remove `#[allow(dead_code)]` items in `engine/crates/backend/src/main.rs` (`er_recovery`, `hot_reload`, `service_boot`, `service_control`, `service_mother`) and `sdk-backend/src/toolchain_install.rs` (`install_rel_lsp_binary`).