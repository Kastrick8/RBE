# `pm-global` (`process_manager_global`) — Unified Process Manager

![Crate](https://img.shields.io/badge/Crate-pm--global-7c3aed?style=flat-square) ![Lib](https://img.shields.io/badge/Lib-process__manager__global-blue?style=flat-square) ![Location](https://img.shields.io/badge/Path-global%2Fpm-brightgreen?style=flat-square)

Source: [`global/pm/Cargo.toml`](../../global/pm/Cargo.toml) · [`global/pm/src/lib.rs`](../../global/pm/src/lib.rs)

## Purpose

Centralizes child-process launching, restarting, stopping, status polling, orphan protection, and one-time [`ipc-global`](ipc-global.md) `SessionSeed` stdin delivery across RBE (`backend`, `service`, `container`, and managed `les` runtimes like Node.js, Bun, and Python).

## Public API

- `ProcessSpec::new(program)` — launch an executable with no arguments.
- `ProcessSpec::new_with_args(program, args)` — launch an executable with explicit arguments (e.g., `node worker.js` on LES).
- `.cwd(dir)`, `.clear_env()`, `.env(key, val)`, `.with_ipc_seed(seed)` — builder options for isolated execution and out-of-band 32-byte `SessionSeed` stdin piping (never CLI args or env vars).
- `ProcessManager::start(id, spec)` — spawn and register a named process, returning its OS PID.
- `ProcessManager::stop(id, grace)` — terminate cleanly within `grace`, then force-kill.
- `ProcessManager::restart(id, grace)` — stop and re-launch using the stored `ProcessSpec`.
- `ProcessManager::status(id)` / `pid(id)` / `list()` / `stop_all(grace)` — non-blocking lifecycle inspection and bulk teardown.

## Safety & Orphan Protection

- Every child is spawned with `kill_on_drop(true)`.
- On Linux, `pre_exec` installs `PR_SET_PDEATHSIG(SIGKILL)` so children terminate immediately if their parent crashes.
- `SessionSeed` bytes are written once to an anonymous stdin pipe and the write half is immediately shut down.
