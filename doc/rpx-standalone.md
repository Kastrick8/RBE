# Standalone `/rpx/` CLI & VS Code / `rel-lsp` Sync

## 1. Standalone `/rpx/` (`rpx/`)

`/rpx/` is isolated as a self-contained CLI package ready to split into its own repository (`kastrick8/rpx`) so `rpx` and `RBE` maintain independent update cycles:

- **Machine-Wide `PATH` Installation (`rpx self-install`)**:
  - Windows: `C:\Program Files\RBE\bin\rpx.exe` + system `HKLM` `Path` registration.
  - Linux / macOS: `/usr/local/bin/rpx`.
  - Portable fallback: `.zip` / `.tar.gz` archives for OSes without an installer.
- **RBE Acquisition (`rpx install-rbe`)**: Downloads prebuilt RBE binaries from GitHub Releases or clones source and builds locally via `build.py --full` (`--from-source`).
- **Universal Logger & Package Client (`rpx init-client`)**: Wired directly to `engine/crates/logger` (`rbe-logger`) and `package/core/{idtid,client,downloader}`.

## 2. VS Code Extension (`editors/vscode-rel/`) & `rel-lsp`

- `editors/vscode-rel` v0.2.0 adds `.rbe.docker` language support, TextMate highlighting for `rbe.sys.*` and `builtins::script`, and built-in JSON Schema validation for `package.host` and `package.rbe.json`.
- `engine/crates/rel-lsp/src/completion.rs` removes the deprecated `script.runRust` reference and documents `builtins::script` across both `.module` and `.service` (Node.js, Bun, Python, PyPy, Codon, and LES → `S` `.sh`/`.bat`/`.ps1`) plus `rbe.sys.les.*` and `rbe.sys.pkg-server.*` namespaces.
