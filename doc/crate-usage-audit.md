# RBE Cargo / crate usage audit

**Audit snapshot:** 2026-12-01  
**Source revision:** \`fix/repository-health-build-py\` at \`64048c8701f3b6f591c446de82835ff45066b401\`  
**Purpose:** identify packages and third-party dependencies, distinguish reachable build graph from workspace membership, and establish a safe dependency-reduction workflow.

This is a manifest and build-configuration audit. It is **not** a source-level proof that every declared external dependency is used. The repository could not be built or scanned with Cargo in this inspection session, so no dependency is labelled safe to delete solely from a manifest read.

## 1. Inventory totals

| Item | Count |
|---|---:|
| Cargo manifests | 59 |
| Package manifests | 55 |
| Virtual workspace roots | 4 |
| Workspace members | 42 |
| Standalone or workspace-excluded packages | 13 |
| Distinct direct third-party dependency package names | 52 |

The four independent workspaces are \`engine/\`, \`container/\`, \`les/\`, and \`package/\`. Each uses resolver 2. None currently sets \`default-members\`.

## 2. Internal RBE packages

These are local packages declared by RBE. A package being a workspace member does not, by itself, make it a dependency of a selected executable. Cargo builds the selected package and its dependency closure; a virtual workspace root without \`default-members\` selects all members when invoked without a package selector.

### Engine workspace — 13 members

| Package | Manifest |
|---|---|
| \`backend\` | \`engine/crates/backend\` |
| \`api\` | \`engine/crates/api\` |
| \`core-lib\` | \`engine/crates/core\` |
| \`security\` | \`engine/crates/security\` |
| \`config\` | \`engine/crates/config\` |
| \`supervisor\` | \`engine/crates/supervisor\` |
| \`logging\` | \`engine/crates/logging\` |
| \`rbe-logger\` | \`engine/crates/logger\` |
| \`route-engine\` | \`engine/crates/route-engine\` |
| \`rel-lsp\` | \`engine/crates/rel-lsp\` |
| \`service-runtime\` | \`engine/crates/service-runtime\` |
| \`video-manager\` | \`engine/crates/video-manager\` |
| \`cloud-node\` | \`engine/crates/cloud-node\` |

### Container workspace — 10 members

| Package | Manifest |
|---|---|
| \`sandbox-primitives\` | \`container/crates/sandbox-primitives\` |
| \`resource-limits\` | \`container/crates/resource-limits\` |
| \`execution-engine\` | \`container/crates/execution-engine\` |
| \`ipc-protocol\` | \`container/crates/ipc-protocol\` |
| \`container-runtime-core\` | \`container/crates/container-runtime-core\` |
| \`container-bin\` | \`container/crates/container-bin\` |
| \`environments\` | \`container/crates/environments\` |
| \`container-les-integration\` | \`container/integrate/les/i\` |
| \`container-service-integration\` | \`container/integrate/service/i\` |
| \`container-backend-integration\` | \`container/integrate/backend/i\` |

### LES workspace — 6 members

| Package | Manifest |
|---|---|
| \`les-core\` | \`les/core\` |
| \`les-scripter\` | \`les/scripter\` |
| \`rbe-install-request\` | \`les/request\` |
| \`rbe-install-executor\` | \`les/executor\` |
| \`rbe-install-orchestrator\` | \`les/orchestrator\` |
| \`rbe-install-runtime\` | \`les/runtime\` |

### Package workspace — 13 members

| Package | Manifest |
|---|---|
| \`rbe-package-idtid\` | \`package/core/idtid\` |
| \`rbe-package-client\` | \`package/core/client\` |
| \`rbe-package-downloader\` | \`package/core/downloader\` |
| \`rbe-package-server\` | \`package/core/server\` |
| \`rbe-library-package\` | \`package/format\` |
| \`rbe-library-installer\` | \`package/installer\` |
| \`rbe-library-lock\` | \`package/lock\` |
| \`rbe-package-manager\` | \`package/manager\` |
| \`rbe-project-package\` | \`package/project\` |
| \`rbe-library-registry\` | \`package/registry\` |
| \`rbe-library-resolver\` | \`package/resolver\` |
| \`rbe-library-transaction\` | \`package/transaction\` |
| \`rbe-package-attestation\` | \`package/attestation\` |

### Standalone / excluded packages — 13

| Package | Manifest | Current manifest-graph role |
|---|---|---|
| \`atomic-io\` | \`atomic-io\` | Shared path dependency used across engine, container, package, vault and LES components |
| \`error-client\` | \`error-client\` | Shared issue-reporting client used by backend, container and vault |
| \`rbe-group-memory\` | \`group-memory\` | No incoming Cargo path-dependency edge found; not listed as a \`build.py\` component |
| \`rbe-lib\` | \`lib\` | Standalone binary; listed in \`build.py\` component registry |
| \`rbe-rpx-cli\` | \`rpx\` | Documented standalone RPX CLI; not currently mapped to its own manifest by \`build.py\` |
| \`runtime-paths\` | \`runtime-paths\` | Shared path helper used by engine and container |
| \`rbe-sdk\` | \`sdk/rbe-sdk\` | SDK contract dependency used by package resolver/transaction |
| \`storage-sync-journal\` | \`storage-sync-journal\` | Shared journal used by container runtime and cloud-node |
| \`vault-process\` | \`vault-process\` | Vault process layer used by backend/core |
| \`vault\` | \`vault\` | Shared credential/encrypted-storage layer used by backend and container |
| \`rpx\` | \`engine/crates/rpx\` | Excluded authoring/tool binary; dependency of \`sdk-backend\` |
| \`sdk-backend\` | \`engine/crates/sdk-backend\` | Excluded SDK backend binary; depends on the excluded \`rpx\` package |
| \`sdk-package\` | \`engine/crates/sdk-package\` | Excluded narrow package/component checker used by backend and authoring tools |

The standalone/excluded classification means these packages are not normal members of one of the four workspaces. It does **not** mean Cargo cannot compile them: a selected package can still pull a path dependency into its graph, and a standalone binary can be built through an explicit manifest path.

## 3. Third-party dependency inventory

The following are the 52 distinct direct external package names found in the inspected manifests. Versions and features vary by manifest; this list is a package-name inventory, not a claim that every package is linked into every RBE executable.

| Area | Direct external crates |
|---|---|
| Async, HTTP and networking | \`axum\`, \`futures-util\`, \`hickory-resolver\`, \`http\`, \`notify\`, \`reqwest\`, \`tokio\`, \`tokio-rustls\`, \`tokio-stream\`, \`tokio-util\`, \`tower\`, \`tower-http\`, \`tower-lsp\`, \`url\`, \`webpki-roots\`, \`windows-sys\` |
| Serialization, formats and versioning | \`serde\`, \`serde_json\`, \`serde_yaml\`, \`toml\`, \`semver\`, \`zip\`, \`unicode-normalization\` |
| Cryptography, identity and secret handling | \`aes-gcm\`, \`argon2\`, \`ed25519-dalek\`, \`hmac\`, \`rand\`, \`secrecy\`, \`sha2\`, \`subtle\`, \`zeroize\`, \`hex\`, \`keyring\`, \`rpassword\` |
| Storage and OS interfaces | \`fs2\`, \`libc\`, \`memmap2\`, \`rusqlite\` |
| Logging and error handling | \`anyhow\`, \`chrono\`, \`thiserror\`, \`tracing\`, \`tracing-subscriber\` |
| WASM and compilation | \`wasm-encoder\`, \`wasmparser\`, \`wasmtime\`, \`wat\` |
| Pattern matching | \`fancy-regex\`, \`regex\` |
| Concurrency | \`arc-swap\` |
| Other | \`uuid\` |

Additional notes:
- \`wat\` and \`wasmparser\` are declared as development dependencies in the inspected manifests; they should not enter ordinary production dependency graphs unless another normal dependency pulls them independently.
- \`windows-sys\` and \`libc\` are target-gated in the manifests where applicable.
- \`rand_core\` appears as an \`ed25519-dalek\` feature, not as a separately declared direct dependency.
- Most \`reqwest\` declarations already use \`default-features = false\` and request explicit TLS/JSON/stream/blocking capabilities. Preserve that discipline.
- \`execution-engine\` explicitly disables Wasmtime default features and enables only \`std\`, \`anyhow\`, \`runtime\`, and \`cranelift\`; its manifest comment says this avoids the optional Wasmtime cache layer and \`zstd-sys\` in cross-builds.

## 4. Confirmed build-graph findings

### A. Workspace roots default to every member

All four workspace roots use resolver 2 and omit \`default-members\`. Cargo's documented behavior for a virtual workspace is to select all members when a command is run at that root without \`-p\` or \`--workspace\` selection. This is the clearest way unrelated packages get included in a broad build.

**Recommended default entrypoints** (proposal; check developer expectations before changing):
- \`engine/Cargo.toml\`: default to \`crates/backend\`. Build \`rel-lsp\`, \`cloud-node\`, SDK tools and the logger explicitly when selected as deliverables.
- \`container/Cargo.toml\`: default to \`crates/container-bin\`.
- \`package/Cargo.toml\`: default to \`core/server\` for the package-host build; use explicit \`-p\` for other package tools.
- \`les/Cargo.toml\`: default to \`runtime\`.

This changes only implicit workspace-root commands. Explicit \`cargo build --workspace\` and \`cargo test --workspace\` still select all members.

### B. Container integration packages are not in the executable dependency closure

The manifests show this chain:

\`\`\`text
container-backend-integration
  ├── container-service-integration
  │     └── container-les-integration
  └── container-les-integration
\`\`\`

No inspected executable manifest (\`container-bin\` or engine \`backend\`) depends on \`container-backend-integration\` or \`container-service-integration\`. The integration chain is therefore not part of those production dependency closures; it is built by workspace-wide selection or explicit package selection. The \`les-core\` / \`les-scripter\` packages are currently pulled into this chain, not the main LES runtime manifest.

**Recommendation:** keep the integration packages while their intended contract is unresolved, but do not include them in the normal container default build. Either wire the backend integration into the actual backend entrypoint if it is meant to be live, or keep it as an explicitly tested integration package.

### C. \`group-memory\` is dormant from Cargo's perspective

No incoming path-dependency edge to \`rbe-group-memory\` was found in the inspected Cargo manifests, and it is not listed in \`build.py\`'s component registry. It will not be pulled into the normal engine/container/package/LES executable graphs.

**Recommendation:** do not delete it yet. The proposed PlayGround memory-pool work may be its intended home. Keep it out of default builds until it is integrated or explicitly selected.

### D. Package transaction crate has no incoming path edge

No inspected manifest depends on \`rbe-library-transaction\`. It is a workspace member and will be compiled by a package workspace-wide build, but is not currently in the manifest dependency closure of the listed application entrypoints.

**Recommendation:** confirm whether this is an intended public/internal API boundary. If not, remove it from the workspace only after checking direct source/build-script invocations and tests. Otherwise retain it but avoid compiling it in default package-host builds.

### E. Build component mapping needs a small correction pass

- \`build.py\` maps the \`rpx\` component to \`engine/crates/rpx/Cargo.toml\`.
- The repository's \`doc/rpx-standalone.md\` describes the root \`rpx/\` package as the standalone CLI, whose manifest package name is \`rbe-rpx-cli\`.
- The root \`rpx/\` package is not a component entry in the inspected \`build.py\` registry. The existing mapping therefore appears to target the excluded authoring \`rpx\` binary rather than the documented standalone CLI. Verify intended artifact names before changing it.
- \`build.py\` includes \`lib\` in \`COMPONENTS\`, but \`lib\` is absent from \`COMPONENT_ORDER\`; it can be named explicitly but is omitted from the ordered/TUI component list.

### F. Cloud-node default features are already being controlled

The backend depends on \`cloud-node\` with \`default-features = false\`. The cloud-node binary requires the \`client\` feature, and that feature enables optional \`reqwest\` and \`tokio-util\`. This is a good example of keeping an optional binary/client stack out of the backend dependency closure.

## 5. Dependency reduction candidates — do not auto-delete

| Priority | Candidate | Why it matters | Safe next step |
|---|---|---|---|
| High | \`tokio = { features = ["full"] }\` in engine workspace dependencies | Any selected graph inheriting this declaration activates Tokio's broad feature set, even where a crate needs only a subset. | Replace the workspace-wide \`full\` set with the smallest shared baseline; add exact per-crate features after source/API audit. Verify all OS targets. |
| High | Missing \`default-members\` in all four workspaces | Bare workspace-root commands select all members. | Add the proposed defaults above; retain explicit all-workspace test jobs. |
| High | \`container/integrate/*\` disconnected integration chain | Workspace-wide container builds compile these packages even though the production executable manifests do not depend on them. | Exclude from default build, not from the workspace test matrix. |
| Medium | \`thiserror\` 1.x and 2.x | The engine workspace declares 1.x while LES, package and container integration manifests declare 2.x. A combined executable graph can compile both major versions. | Check API compatibility and unify to 2.x where supported; run all affected workspace tests. |
| Medium | \`tower-http\` \`compression-full\` | Enables the full compression codec set and may bring unnecessary codec dependencies into the API binary. | Inspect the actual middleware and supported response encodings; enable only required codecs. |
| Medium | \`rusqlite\` with \`bundled\` in \`video-manager\` | Builds bundled SQLite native code; it can be a noticeable build cost. | Keep if portable embedded SQLite is required; otherwise compare system SQLite support and target packaging before changing. |
| Medium | \`keyring\` 2.x in \`vault\` | OS credential providers are essential but platform backend features should be reviewed. | Inspect selected keyring platform features and verify credential-store behavior on Windows/Linux/macOS. |
| Medium | \`axum\` 0.7 vs 0.8 | Different major versions exist in separate engine and package-host code paths. | Do not blindly align; first check whether any single target actually resolves both versions. |
| Low | \`group-memory\` / \`memmap2\` | The package is currently not in an executable dependency closure. | Retain for the planned PlayGround design, or remove both only if that design no longer needs it. |
| Low | \`rbe-library-transaction\` | No incoming path-dependency edge found. | Confirm whether callers are planned or external; remove from workspace membership only if genuinely abandoned. |

No third-party crate is yet confirmed removable by source analysis. The table above distinguishes build-cost/feature candidates from unused-dependency proof.

## 6. Cargo tools and commands to make the audit definitive

Run these separately for each workspace; the four workspaces do not share one Cargo resolution graph.

### Package and dependency graph

\`\`\`sh
cargo metadata --manifest-path engine/Cargo.toml --format-version 1 --no-deps
cargo metadata --manifest-path container/Cargo.toml --format-version 1 --no-deps
cargo metadata --manifest-path les/Cargo.toml --format-version 1 --no-deps
cargo metadata --manifest-path package/Cargo.toml --format-version 1 --no-deps
\`\`\`

Use resolved metadata (without \`--no-deps\`) when the transitive graph and enabled features are required. Use \`--filter-platform <triple>\` for target-specific graphs.

### Unused and misplaced dependencies

\`\`\`sh
cargo install cargo-shear --locked
cargo shear

cargo install cargo-machete --locked
cargo machete
cargo machete --with-metadata
\`\`\`

Run read-only analysis first. Do not use \`cargo shear --fix\` or \`cargo machete --fix\` until every reported dependency has been reviewed. Metadata mode may resolve all features and can update lockfiles; run it only after the workspace lockfiles are present and the diff is reviewed.

Optional, stricter check (requires nightly):

\`\`\`sh
cargo +nightly udeps
\`\`\`

### Built-in Cargo lints

Cargo supports the \`unused_dependencies\` and \`unused_workspace_dependencies\` lints (Cargo 1.79+). They are useful guardrails but incomplete: the dependency lint only checks selected packages/targets and does not fully cover path dependencies or dev-dependencies. Run it alongside the external scanners, not instead of them.

### Feature and duplicate analysis

\`\`\`sh
cargo tree --manifest-path engine/Cargo.toml -p backend -e features -i tokio
cargo tree --manifest-path engine/Cargo.toml -p backend -e features -i tower-http
cargo tree --manifest-path engine/Cargo.toml -d
cargo tree --manifest-path container/Cargo.toml -p container-bin -e features
cargo tree --manifest-path package/Cargo.toml -p rbe-package-server -e features
cargo tree --manifest-path les/Cargo.toml -p rbe-install-runtime -e features
\`\`\`

Use \`cargo tree -d\` to find duplicate versions and \`cargo tree -e features -i <crate>\` to see why a feature is enabled.

### Correct package selection for builds

Prefer explicit package selection for production artifacts:

\`\`\`sh
cargo build --manifest-path engine/Cargo.toml -p backend --bin backend --release
cargo build --manifest-path container/Cargo.toml -p container-bin --bin container-bin --release
cargo build --manifest-path package/Cargo.toml -p rbe-package-server --release
cargo build --manifest-path les/Cargo.toml -p rbe-install-runtime --release
\`\`\`

The canonical cross-platform entrypoint remains \`python build.py\`; it already uses \`-p\` for the selected package in its component command builder. Avoid changing that to \`--workspace\` for production builds.

## 7. Lockfile / reproducibility gap

At this snapshot, the recursive repository tree contains only:
- \`atomic-io/Cargo.lock\`
- \`sdk/rbe-sdk/Cargo.lock\`

The four workspace roots do not have committed lockfiles:
- \`engine/Cargo.lock\`
- \`container/Cargo.lock\`
- \`les/Cargo.lock\`
- \`package/Cargo.lock\`

These are application/workspace build roots and should have their generated lockfiles committed before relying on \`--locked\` for reproducible CI. Generate them with the current manifests and toolchain, review the full diff, and do not synthesize or hand-edit lock contents.

## 8. Recommended implementation order

1. Commit and verify the four workspace lockfiles.
2. Add explicit \`default-members\` to all four workspace manifests.
3. Run \`cargo shear\` and \`cargo machete\` across all nested packages; review every result manually.
4. Enable Cargo's unused dependency/workspace dependency lints where the supported Cargo baseline permits.
5. Reduce Tokio features crate-by-crate; inspect \`tower-http\` codecs next.
6. Unify \`thiserror\` major versions if tests confirm compatibility.
7. Fix the \`build.py\` \`rpx\` mapping and add \`lib\` to the component order if that is the intended user-facing build menu.
8. Re-run selected production builds and full workspace tests on Windows, Linux and macOS.

## 9. Evidence and references

Repository evidence is from the source revision named at the top of this file:
- \`engine/Cargo.toml\`, \`container/Cargo.toml\`, \`les/Cargo.toml\`, \`package/Cargo.toml\`
- All 55 package manifests listed in the inventory above
- \`build.py\` component registry and Cargo command construction
- \`doc/rpx-standalone.md\`

Cargo behavior and tool documentation:
- Cargo workspaces / default members: https://doc.rust-lang.org/cargo/reference/workspaces.html
- Cargo build package selection: https://doc.rust-lang.org/cargo/commands/cargo-build.html
- Cargo metadata: https://doc.rust-lang.org/cargo/commands/cargo-metadata.html
- Cargo tree / feature graph: https://doc.rust-lang.org/cargo/commands/cargo-tree.html
- Cargo resolver and feature unification: https://doc.rust-lang.org/cargo/reference/resolver.html
- Cargo lints, including \`unused_dependencies\`: https://doc.rust-lang.org/cargo/reference/lints.html
- Cargo build performance and dependency/feature reduction: https://doc.rust-lang.org/cargo/guide/build-performance.html
- cargo-machete: https://github.com/bnjbvr/cargo-machete
- cargo-shear: https://github.com/Boshen/cargo-shear
- cargo-udeps: https://github.com/est31/cargo-udeps

**Status:** inventory and manifest-level reachability review complete; source-level unused dependency scan, Cargo metadata resolution, lockfile generation, and build benchmarks remain to be run.
