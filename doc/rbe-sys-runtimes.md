# LES — RBE Language Executor System (`les/` & `container/integrate/`)

RBE's **Language Executor System (LES)** consolidates all managed runtime definitions, downloader/hydrator code, install orchestration, and OS script planning under [`les/`](../les/README.md), and wires them into the standalone [`container/`](../container/README.md) runtime under `container/integrate/`:

## Workspace Layout

### `les/`
- `les/core` (`les-core`) — runtime identities, OS/hardware compatibility, and version policy
- `les/scripter` (`les-scripter`) — **LES → `S`** (`.sh`, `.bat`, `.ps1`) container-bound script planning
- `les/request` (`rbe-install-request`) — install request grammar & manifest requests (moved from `install-request/`)
- `les/executor` (`rbe-install-executor`) — pinned toolchain & worker staging (moved from `install-executor/`)
- `les/orchestrator` (`rbe-install-orchestrator`) — install graph planning (moved from `install-orchestrator/`)
- `les/runtime` (`rbe-install-runtime`) — HTTPS downloader, SHA-256 verifier, and hydrator (moved from `install-runtime/`)

### `container/integrate/` (renamed from `container-runtime/`)
- `container/integrate/les/i/` (`container-les-integration`) — `settings.json` `les` group parser, `"nodejs:24.x.x^^"` generation-rolling version syntax, `builtins::script` dispatch for **both `.module` and `.service`**, and `rbe.sys.les.lc.<lang>` Language Cache planning
- `container/integrate/service/i/` (`container-service-integration`) — binds `.service` (and `.module`) units into `container` workers with `builtins::script` and `rbe.sys.les.lc` env propagation
- `container/integrate/backend/i/` (`container-backend-integration`) — `backend` Controller auto-detection, `settings.json` auto-enable + clean relaunch signal, and `rbe.sys.les` / `rbe.sys.les.lc` startup hydration task

> **Change note:** `rbe.sys.rust` has been removed from LES. RBE itself is compiled Rust, so Rust script compilation is no longer treated as a managed runtime target.

## `engine/settings.json` `les` Group

```json
"les": {
	"enable": false,
	"autoDetect": true,
	"cacheNamespace": "rbe.sys.les",
	"languageCacheNamespace": "rbe.sys.les.lc",
	"scripter": {
		"language-to-have": [
			"nodejs:24.x.x^^",
			"python",
			"cython"
		]
	},
	"languageCache": {
		"compression": "zstd",
		"warmWorkers": true,
		"v8CompileCache": true
	}
}
```

- **`les.enable`**: When `true`, `backend` runs the LES startup hydration task to download/cache runtimes under `rbe.sys.les` and warm dependency caches under `rbe.sys.les.lc`.
- **`les.autoDetect`**: When `les.enable` is `false` and `autoDetect` is `true`, `container-backend-integration` scans `.module` and `.service` units for JS/TS/Python/OS scripts, flips `les.enable` to `true`, appends detected languages to `les.scripter.language-to-have`, and signals a clean relaunch.
- **`les.scripter.language-to-have`**: Accepts bare language names (`"nodejs"`, `"bunjs"`, `"python"`, `"pypy"`, `"cython"`, `"codon"`) or versioned specs. The `^^` suffix (e.g. `"nodejs:24.x.x^^"`) tracks the latest release on that major generation line.

## `builtins::script` (`.module` + `.service`)

Both `.module` and `.service` units invoke managed languages and OS scripts through `builtins::script`:

| Identity | Runtime | Version Policy | Default Extensions |
| --- | --- | --- | --- |
| `rbe.sys.nodejs` | Node.js | Any version supported on the running `(os, arch)` or `major.x.x^^` | `.js`, `.mjs`, `.cjs` |
| `rbe.sys.bunjs` | Bun | Any version supported on the running `(os, arch)` or `major.x.x^^` | `.ts`, `.mts`, `.cts` |
| `rbe.sys.python` | CPython | Pinned managed runtime manifest | `.py` |
| `rbe.sys.pypy` | PyPy (JIT) | Pinned managed runtime manifest | Explicit `builtins::script` PyPy call |
| `rbe.sys.codon` | Codon / Cython | Pinned managed runtime manifest | Explicit long-running Python compute |
| `LES → S` | Container OS Scripter | Host-native shell inside `container` | `.sh`, `.bat`, `.ps1` |

## Language Cache (`rbe.sys.les.lc.<lang>`)

- **Node.js (`rbe.sys.les.lc.nodejs(<sha256>)`)**: Content-addressed by `package.json` SHA-256. Cold storage uses `node_modules.tar.zst` (Zstandard); at container startup, `container` hydrates the warm directory once and binds `NODE_PATH` (CJS) + `NODE_COMPILE_CACHE` (V8 bytecode cache) into pooled warm workers.
- **Python / PyPy (`rbe.sys.les.lc.python(<sha256>)`)**: Content-addressed by dependency manifest SHA-256, binding `PYTHONPATH` and `PYTHONPYCACHEPREFIX` into warm workers.

## Planned Docker / VM Isolation

Admin-gated `.rbe.docker` + `settings.json` container/VM provisioning is tracked in [`todo.md`](../todo.md).
