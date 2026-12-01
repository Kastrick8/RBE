# `package/` — RBE Package Workspace

All RBE package management, registry hosting, downloading, resolution, locking, and machine identity crates live under `package/`.

## Core Crates (`package/core/`)

- **`package/core/idtid` (`rbe-package-idtid`)**: Permanent per-OS-install machine identity (`IDTID` / `x-package-intruder`), Ed25519 signing, network/speed telemetry (`ipv4`, `ipv6`, `networkRouteHint`, `recordedOsBandwidthBps`), and **TLS-first** transport enforcement used by both Global and Private registries.
- **`package/core/client` (`rbe-package-client`)**: Simple client-side `package.rbe.json` loader, post-TLS `IDTID` request signing, RPX index client (`GET /api/rpx/index`), and live SSE subscriber (`GET /api/rpx/events`).
- **`package/core/downloader` (`rbe-package-downloader`)**: Custom resumable (`Range`) package downloader with `IDTID` speed-tuned chunking, streaming SHA-256 + size verification, atomic no-clobber cache promotion, and dynamic progress frame events.
- **`package/core/server` (`rbe-package-server`)**: Self-hosted dynamic package server driven by `package.host` with a dual-port topology (`port` Distribution Plane + `port + 1` local-only Control Gateway), hardcoded `AuthN → AuthZ` Account Management (AM), IP/`IDTID` ACLs, manual + Cloudflare DNS domain linking, resumable `Range` downloads, and live SSE broadcasts.

## Relocated Support Crates

- `package/manager` (`rbe-package-manager`)
- `package/attestation` (`rbe-package-attestation`)
- `package/project` (`rbe-project-package`)
- `package/installer` (`rbe-library-installer`)
- `package/lock` (`rbe-library-lock`)
- `package/format` (`rbe-library-package`)
- `package/registry` (`rbe-library-registry`)
- `package/resolver` (`rbe-library-resolver`)
- `package/transaction` (`rbe-library-transaction`)

See [`doc/package-host.md`](../doc/package-host.md) for the full `package.host`, `IDTID`, AM, and Cloudflare DNS specification.
