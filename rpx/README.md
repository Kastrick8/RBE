# `/rpx/` — Standalone RBE CLI (Repo-Split Ready)

`/rpx/` is isolated as a self-contained CLI package so it can be split directly into its own repository (`kastrick8/rpx`) with an independent release cycle from RBE.

## Capabilities
- **Machine-Wide `PATH` Installation (`rpx self-install`)**: Installs to `C:\Program Files\RBE\bin\rpx.exe` + `HKLM` system `Path` on Windows, or `/usr/local/bin/rpx` on Linux/macOS, with portable `.zip`/`.tar.gz` fallback for OSes without an installer.
- **RBE Acquisition (`rpx install-rbe`)**: Downloads prebuilt RBE binaries from GitHub Releases or clones source and builds locally via `build.py --full` (`--from-source`).
- **Package Client & Universal Logger (`rpx init-client`)**: Initializes the machine's permanent `IDTID` (`package/core/idtid`), loads `package.rbe.json` (`package/core/client`), and emits structured Rich frames via `engine/crates/logger` (`rbe-logger`).
