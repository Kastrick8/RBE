## 2026-12-22 — Contain CTI Cleanup adapter panics

### Tracking IDs Resolved
- **A-31 (High — cleanup isolation):** A panic in one Cleanup adapter could unwind TaskExecution before later cleanup scopes were attempted. Cleanup dispatch now uses a panic boundary, records the affected scope as failed, and continues through the remaining hooks. Added a regression test that verifies the panic becomes a returned cleanup error and the Cleanup node is marked failed.

### Files Changed
- `container/controller/src/container_task_execution.rs` — commit `b2bc5e676eab6becb0bd3506e32b3c3f0fa9ec3d` contains cleanup adapter panics and adds the regression test.
- `doc/internal/container-integrity.md` — documents cleanup panic isolation.
- `doc/internal/health-audit.md` — records A-31.
- `doc/internal/commit-details.md` — this entry.

### Verification
- Container CI run 713 passed on code head `cde174a71af1dded1a69c9074d7604309cb32bd7`: workspace formatting, `cargo check`, Clippy with warnings denied, and the full Container test suite.
- Main RBE CI run 3375: Engine, Engine AArch64, Windows x86_64 native-platform, and all workspace/package/SDK jobs passed. macOS x86_64 native-platform tests were still running at the time of this entry.
- Local Rust checks: not run; no local Cargo toolchain is available in this session.

---

## 2026-12-10 — Repair CTI regression fixtures and macOS archive test roots

### Tracking IDs
- None. These are test-harness corrections for existing CTI and workspace-archive invariants; no runtime behavior or security policy changed.

### Files Changed
- `container/controller/src/container_task_execution.rs` — commit `03878bfcf1cae010194442c1cccd24c7079821bb` moves the dependency-cycle fixture off the entry node and makes the cycle reachable; commit `5791c218c00b95a23a2ebbbda0e57b084db219b0` applies rustfmt's required layout.
- `les/runtime/src/lib.rs` — commit `c6d83908471a901e6a9b35a13f801605c501e3b2` canonicalizes the test temporary root so macOS's symlinked `/var` path does not fail the archive's intentional no-symlink checks.
- `doc/internal/commit-details.md` — records the test-only corrections and verification state.

### Verification
- Container CI: passed on `5791c218c00b95a23a2ebbbda0e57b084db219b0` and again on `c6d83908471a901e6a9b35a13f801605c501e3b2`.
- Main RBE CI: passed on `c6d83908471a901e6a9b35a13f801605c501e3b2`.
- Install Runtime CI: passed on `c6d83908471a901e6a9b35a13f801605c501e3b2`.
- Deployment Worker CI: passed on `c6d83908471a901e6a9b35a13f801605c501e3b2`.
- Runtime binary snapshot matrix: still running on `c6d83908471a901e6a9b35a13f801605c501e3b2`.
- Local Cargo checks: not run; no local Cargo toolchain is available in this session.

---

## 2026-12-10 — Reject CTI entry nodes with prerequisites

### Tracking IDs Resolved
- **A-30 (High — CTI entry scheduling validity):** GRAPH loading now rejects an entry node with dependencies. TaskExecution seeds only the entry, so its prerequisite set could never be satisfied. Added a regression test.

### Files Changed
- `container/controller/src/container_task_execution.rs` — entry dependency validation and regression test.
- `doc/internal/health-audit.md` — records A-30.
- `doc/internal/container-integrity.md` — documents the entry invariant.
- `doc/internal/commit-details.md` — this entry.

### Verification
- GitHub CI: pending for this commit.
- Local Rust checks: not run; no local Cargo toolchain is available in this session.

---

## 2026-12-10 — Apply rustfmt to A-29 regression fixture

### Tracking IDs
- **A-29:** Formatting-only correction to the new disconnected-node regression fixture after GitHub CI reported the exact rustfmt diff. No behavior changed.

### Files Changed
- `container/controller/src/container_task_execution.rs` — apply rustfmt's chained-call layout.
- `doc/internal/commit-details.md` — this entry.

### Verification
- Main RBE CI identified the formatting mismatch; format check is rerun on this commit.
- Container CI for the prior A-29 commit was still running when this correction was prepared.

---

## 2026-12-10 — Reject disconnected CTI graph nodes

### Tracking IDs Resolved
- **A-29 (High — CTI graph completeness):** GRAPH loading now builds reachability across compiler-authored activation edges and scheduling dependencies. Every node must be reachable from the entry; acyclic but disconnected nodes are rejected before Task execution. Added a malformed-CTI regression test.

### Files Changed
- `container/controller/src/container_task_execution.rs` — graph reachability validation and regression test.
- `doc/internal/health-audit.md` — records A-29.
- `doc/internal/container-integrity.md` — documents the reachability rule.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- GitHub CI: pending for this commit.
- Local Rust checks: not run; no local Cargo toolchain is available in this session.

---

## 2026-12-10 — Cross-check CTI resource and slot arena limits

### Tracking IDs Resolved
- **A-28 (High — CTI resource policy consistency):** The loader now requires RESOURCE_POLICY.arena_limit not to exceed SLOT_LAYOUT capacity. TaskExecution allocates its arena using the stricter resource-policy limit; a policy that exceeds the slot layout fails before RuntimeImage Task-table publication.

### Files Changed
- `container/controller/src/container_task_sections.rs` — cross-section arena-limit check.
- `container/controller/src/container_task_execution.rs` — exposes the shared slot-layout decoder within the Controller crate.
- `container/controller/src/container_task_loader.rs` — avoids duplicate slot-layout decoding and adds a mismatch regression test.
- `doc/internal/health-audit.md` and `doc/internal/container-integrity.md` — record the invariant.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI: **passed** (format, workspace check, Clippy, and tests) on `7ec9fc5c2173981f077430015f810357b2996689`.
- Main RBE CI: **passed** (engine format, Clippy, tests, and all other workspace jobs) on `7ec9fc5c2173981f077430015f810357b2996689`.
---

## 2026-12-10 — Bound CTI source-map and diagnostic metadata

### Tracking IDs Resolved
- **A-27 (Medium — diagnostic metadata hardening):** Added fixed upper bounds for SOURCE_FILES, SOURCE_MAP, and ERROR_SITES entries. SOURCE_MAP source and symbol identities now reject oversized, whitespace-padded, or control-character values before metadata enters the loaded Task.

### Files Changed
- `container/controller/src/container_task_diagnostics.rs` — bounded entry counts and strict source/symbol validation with regression tests.
- `doc/internal/health-audit.md` — records A-27.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI: **passed** (format, workspace check, Clippy, and tests).
- Main RBE CI: **passed** (engine format, Clippy, tests, and all other workspace jobs).
- Verified on implementation head `28e0da3ab6f697c028bccf2658cec2add8b0aea2`.

---

## 2026-12-10 — Require exact target ABI for native Service admission

### Tracking IDs Resolved
- **A-26 (High — native Service target compatibility):** Native Service selection now requires the complete OidTarget to equal the current worker target, including ABI. A same-OS/architecture/pointer-width target with a different ABI remains evaluator-backed.

### Files Changed
- `engine/crates/route-engine/src/rel_native_service_select.rs` — exact target comparison and cross-ABI regression test.
- `doc/internal/health-audit.md` — records A-26.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI: **passed** (format, workspace check, Clippy, and tests).
- Main RBE CI: **passed** (engine format, Clippy, tests, and all other workspace jobs).
- Verified on final implementation head `326f4768fdba75379774d97a57d80b03def75a4f`.

---

## 2026-12-10 — Enforce CTI header target and flag identity

### Tracking IDs Resolved
- **A-25 (High — CTI target identity):** Loader validation now rejects non-zero v1 header flags, reserved TaskOID zero, and a target fingerprint that does not match the current OS/architecture/ABI/pointer-width/endianness identity. This prevents a target-specific CTI from being published to a runtime built for a different target.

### Files Changed
- `container/controller/src/container_task_sections.rs` — header validation and target fingerprint calculation.
- `container/controller/src/container_task_loader.rs` — fixture target identity and publication regression tests.
- `doc/internal/health-audit.md` — records A-25.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Pending GitHub Actions for this commit.

---

## 2026-12-10 — Validate CTI SLOT_LAYOUT before Task-table publication

### Tracking IDs Resolved
- **A-23 (High — CTI slot layout):** Reused the execution slot-layout decoder during loader validation. Invalid ABI/reserved fields, arena bounds, slot counts, and trailing bytes now reject a CTI before its Task image enters the RuntimeImage table. TaskExecution obtains its limits from the same decoder.

### Files Changed
- `container/controller/src/container_task_execution.rs` — shared slot-layout decoder and validation entry point.
- `container/controller/src/container_task_loader.rs` — validate SLOT_LAYOUT before publication.
- `doc/internal/health-audit.md` and `doc/internal/container-integrity.md` — record the load-time boundary.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI: **passed** (format, workspace check, Clippy, and tests).
- Main RBE CI: **passed** (engine format, Clippy, tests, and all other workspace jobs).
- Verified on final implementation head `326f4768fdba75379774d97a57d80b03def75a4f`.

---

## 2026-12-10 — Validate remaining CTI identity and policy sections before publication

### Tracking IDs Resolved
- **A-24 (High — CTI inner-section integrity):** Added strict structural validation for OID_TABLE, RESOURCE_POLICY, DEPENDENCIES, CHECKSUMS, and optional DEBUG_NAMES. CHECKSUMS must match the CTI RuntimeImage/semantic identity and the CODE artifact digest. Unsupported resource-policy flags/limits remain rejected rather than interpreted.
- Wired the existing SLOT_LAYOUT validator into the loader, so it now runs before a Task can enter the RuntimeImage table.
- Removed the obsolete phase-numbered loader comment.

### Files Changed
- `container/controller/src/container_task_sections.rs` — new strict CTI payload validators and regression tests.
- `container/controller/src/lib.rs` — registers the validation module.
- `container/controller/src/container_task_loader.rs` — validates SLOT_LAYOUT and remaining compiler-owned sections before publication.
- `doc/internal/health-audit.md` — records A-24.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Pending GitHub Actions for this commit.

---

## 2026-12-09 — CTI v1 fixture rustfmt correction (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-22:** Applied the root workspace rustfmt wrapping to the compiler-ABI checksum and the loader's slot/resource-policy fixture fields. No behavior changed.

### Files Changed
- `container/bin/src/main.rs` — checksum fixture formatting.
- `container/controller/src/container_task_loader.rs` — slot/resource-policy fixture formatting.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI format/check/Clippy passed; test run found and identified the stale placeholder fixture, which has been replaced with valid CTI v1 data.
- Main CI found only these rustfmt differences; Clippy/tests were skipped.
- CI for the corrected fixture pending.

---

## 2026-12-09 — Update container-bin CTI execution fixture (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-22:** Replaced the execute-task test's placeholder one-byte section payloads with a structurally valid CTI v1 fixture. The stricter loader remains enabled; the integration test now exercises real graph/capability/code/diagnostic payload decoding.

### Files Changed
- `container/bin/src/main.rs` — valid required-section fixture for the RuntimeImage + TaskOID resolution test.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI for the strict loader correctly failed the old placeholder fixture with `MalformedCti: truncated CTI section`.
- CI for the corrected fixture pending.

---

## 2026-12-09 — Scope CTI loader fixture imports to tests (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-22:** Moved fixture-only CTI section/node imports into the test module so production builds do not carry unused imports. No behavior changed.

### Files Changed
- `container/controller/src/container_task_loader.rs` — import scope correction.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- A-22 loader validation CI pending.

---

## 2026-12-09 — CTI loader fixture cleanup (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-22:** Removed the obsolete raw section-flag import after switching loader fixtures to the canonical `CtiSection::required` constructor. No behavior changed.

### Files Changed
- `container/controller/src/container_task_loader.rs` — test import cleanup.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Previous branch head `66b1cb8`: Container CI and main CI **passed**.
- CI for A-22 inner-section validation pending.

---

## 2026-12-09 — Validate CTI inner sections before task-table publication (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-22 (High — CTI load integrity):** ContainerTaskLoader now validates the compiled graph, capability metadata, CODE payload, and diagnostic dictionary/source-map/error-site sections before a LoadedTaskImage is returned for RuntimeImage task-table publication. Loader fixtures now contain structurally valid v1 sections, with regression tests for malformed graph and capability payloads.

### Files Changed
- `container/controller/src/container_task_loader.rs` — load-time inner-section validation and valid v1 fixture/test cases.
- `doc/internal/container-integrity.md` — documented validation-before-publication boundary.
- `doc/internal/health-audit.md` — recorded A-22.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Previous branch head `66b1cb8`: Container CI pending; main CI pending.
- CI for load-time validation pending.

---

## 2026-12-09 — CTI capability parser rustfmt correction (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-21:** Applied the root workspace rustfmt output to the new capability decoder, its imports, and Controller exports. No behavior changed.

### Files Changed
- `container/controller/src/container_task_capabilities.rs` — formatting-only correction.
- `container/controller/src/container_task_execution.rs` — import ordering.
- `container/controller/src/lib.rs` — export ordering.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI for A-21: format, check, Clippy, and tests **passed**.
- Main engine CI: format check found only the listed rustfmt differences; Clippy/tests were skipped.
- CI for this correction pending.

---

## 2026-12-09 — Decode and validate CTI capability metadata (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-21 (High — CTI capability table):** Added a typed CAPABILITIES decoder that validates contiguous slot IDs, node-kind/requirement agreement, bounded identities, canonical source ownership, the PublicHttp namespace, and exact section consumption. TaskExecution now validates and retains the table; the direct WASM shortcut checks the parsed table rather than trusting only its count. Declarations remain metadata, not authority.

### Files Changed
- `container/controller/src/container_task_capabilities.rs` — typed capability table decoder and malformed-section tests.
- `container/controller/src/container_task_execution.rs` — parse/store capability table before execution and use it for direct-WASM admission.
- `container/controller/src/lib.rs` — module and public exports.
- `container/bin/src/main.rs` — use the validated TaskExecution table for capability-free admission.
- `doc/internal/container-integrity.md` — capability-table validation/security contract.
- `doc/internal/health-audit.md` — recorded A-21.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- OID validation CI formatting follow-up pending at the time this change was prepared.
- CI for CTI capability parsing pending.

---

## 2026-12-09 — OID validation final rustfmt correction (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-20:** Applied the remaining rustfmt-required multiline assertion wrapping. No behavior changed.

### Files Changed
- `engine/crates/route-engine/src/service_oid.rs` — formatting-only correction.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Prior formatting correction still failed only two rustfmt assertion-wrap differences; Clippy/tests were skipped.
- CI for this correction pending.

---

## 2026-12-09 — OID validation rustfmt correction (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-20:** Applied the repository rustfmt output to the new OID validation and regression tests. No behavior changed.

### Files Changed
- `engine/crates/route-engine/src/service_oid.rs` — formatting-only correction.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Initial A-20 CI: engine format check failed only on rustfmt differences; Clippy/tests were skipped. Other jobs were green or still running.
- CI for this formatting correction pending.

---

## 2026-12-09 — Validate OID relocation ranges and dependency closure (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-20 (High — OID record safety):** Validate dependency OIDs for self-reference, duplicates, reserved/sentinel slots, and validate the supported REL32/ABS64 patch widths, REL32 target closure, data-base marker, non-overlapping patch ranges, and executable entry offsets. Unsupported relocation classes remain rejected by the existing assembler adapter rather than being guessed.

### Files Changed
- `engine/crates/route-engine/src/service_oid.rs` — strict OID record validation and regression tests.
- `doc/internal/oid-compiler-cache.md` — record/relocation validation contract.
- `doc/internal/health-audit.md` — recorded A-20.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Previous branch head `7946eb7`: full main CI **passed**.
- CI for OID record validation pending.

---

## 2026-12-09 — Native Service target-gate formatting follow-up (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-19:** Applied rustfmt's required wrapping to the cross-target fallback assertions. No behavior changed.

### Files Changed
- `engine/crates/route-engine/src/rel_native_service_select.rs` — formatting-only correction.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Previous branch head `a4b2513`: Container CI and main CI **passed**.
- Target-gate main CI: **failed only at rustfmt** in the new fallback assertions; Clippy/tests were skipped.
- CI for this formatting correction pending.

---

## 2026-12-09 — Native Service worker target compatibility gate (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-19 (High — native worker target mismatch):** Native selection now requires the current worker to support the target and the Runtime Image OS, architecture, pointer width, and endianness to match the executing host. Cross-target/unsupported hosts retain the whole Service on evaluator execution rather than receiving an unusable native bootstrap. Added portable selection tests and an explicit cross-target regression test.

### Files Changed
- `engine/crates/route-engine/src/rel_native_service_select.rs` — fail-safe host/Runtime Image target gate and tests.
- `doc/service-runtime.md`, `doc/internal/oid-compiler-cache.md` — documented target compatibility requirement.
- `doc/internal/health-audit.md` — recorded A-19.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Previous branch head `a4b2513`: Container CI **passed** (format/check/Clippy/tests); main CI **passed** (format/Clippy/tests).
- CI for the target-compatibility gate pending.

---

## 2026-12-09 — CTI admission-test formatting follow-up (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-18:** Applied rustfmt's preferred single-line assignment in the exact single-WASM graph fixture. No behavior changed.

### Files Changed
- `container/controller/src/container_task_execution.rs` — formatting-only correction.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI for the strict-admission implementation: **passed** (format, check, Clippy, tests).
- Main CI: **failed only at engine `cargo fmt --all -- --check`** on the fixture assignment; engine Clippy/tests were skipped.
- CI for this formatting correction pending.

---

## 2026-12-09 — CTI graph validation formatting follow-up (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-17 / A-18:** Applied rustfmt's required wrapping to the dependency-cycle error and interruption test closure; clarified the test fixture comment now that its terminal node may be RETURN or FAIL. No behavior changed.

### Files Changed
- `container/controller/src/container_task_execution.rs` — formatting/comment-only correction.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI for the dependency-cycle/error-propagation implementation: **passed** (format, check, Clippy, tests).
- Main CI for that commit: cancelled after the engine formatting check reported these Container-source formatting differences; engine checks were skipped.
- CI for the strict-admission + formatting correction pending.

---

## 2026-12-09 — Strict CTI single-WASM admission (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-18 (High — CTI admission):** Tightened the direct isolated-worker shortcut to require the exact one-WASM/RETURN/optional-shared-FAIL graph. All exceptional edges must target the same FAIL node, RETURN must depend on the WASM node, and no extra/unhandled graph nodes are allowed. Added tests for valid admission, misdirected timeout edges, and orphan capability nodes.

### Files Changed
- `container/controller/src/container_task_execution.rs` — exact graph-shape validation and admission tests.
- `doc/internal/container-integrity.md` — documented the direct WASM boundary.
- `doc/internal/health-audit.md` — recorded A-18.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- CI for the preceding CTI hardening commit: Container check/Clippy passed; test job was still running at last inspection. Main CI pending.
- CI for this admission-boundary commit pending.

---

## 2026-12-09 — CTI dependency-cycle test compile correction (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-17:** Replaced `unwrap_err()` in the dependency-cycle test because its success type (`TaskExecution`) intentionally does not implement `Debug`. The test now explicitly matches the error result; production code is unchanged.

### Files Changed
- `container/controller/src/container_task_execution.rs` — test-only error extraction correction.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI for the first graph-hardening commit: **failed in test compilation only** because `unwrap_err()` imposed an unnecessary `Debug` bound on `TaskExecution`; format and dependency resolution passed.
- Main CI for the preceding lifecycle change: **passed**.
- CI for this correction pending.

---

## 2026-12-09 — CTI fixture wire-order correction (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-17:** Corrected the test fixture to serialize dependency IDs after the four fixed graph-edge fields, matching CTI GRAPH v1's wire layout. This is a test-fixture correction; production parsing/validation behavior is unchanged.

### Files Changed
- `container/controller/src/container_task_execution.rs` — corrected test-only GRAPH section field order.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- The preceding lifecycle implementation's main CI: **passed** (format, Clippy, tests).
- CI for the CTI graph hardening/fixed-fixture commit pending.

---

## 2026-12-09 — CTI dependency validation and failure propagation (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-17 (High — CTI graph correctness):** Added independent dependency-DAG cycle validation at CTI load time. Preserved the original dispatch/cancellation/deadline cause while following a compiler-declared FAIL edge instead of replacing it with a generic failure. Added runtime tests for cancellation and dispatch failure propagation plus dependency-cycle rejection.

### Files Changed
- `container/controller/src/container_task_execution.rs` — dependency-cycle validation, causal error propagation, and tests.
- `doc/internal/container-integrity.md` — documented both graph-validation domains and FAIL behavior.
- `doc/internal/health-audit.md` — recorded A-17.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- CI for the previous lifecycle commit: main formatting and Clippy passed; engine tests were running at last inspection. Container CI had passed on the CTI changes.
- CI for this CTI hardening commit pending.

---

## 2026-12-09 — Native Service lifecycle formatting follow-up (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-16:** Applied rustfmt's requested multiline layout to the new native lifecycle selection assertions. No runtime behavior changed.

### Files Changed
- `engine/crates/route-engine/src/rel_native_service_select.rs` — formatting-only correction.
- `doc/internal/health-audit.md` — architectural finding range now includes A-15 and A-16.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI for the lifecycle implementation commit: pending at last inspection.
- Main CI: **failed only at engine `cargo fmt --all -- --check`**, reporting the lifecycle test layout; Clippy/tests were skipped.
- CI for this formatting correction pending.

---

## 2026-12-09 — Native Service lifecycle leaf support + CTI test formatting (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-16 (High — native Service lifecycle):** Extended all-or-nothing native Service selection to include lifecycle roots when the hook is a zero-argument Boolean leaf. Lifecycle symbols remain separate from public exports, retain their Function OIDs through the existing native launch/bootstrap tables, and execute through the worker's verified native entry offsets. Parameterized or otherwise unsupported hooks continue to force whole-Service evaluator fallback.
- **A-15:** Corrected the final rustfmt layout in the new no-edge CTI behavioral test.

### Files Changed
- `engine/crates/route-engine/src/rel_native_service_select.rs` — lower and retain supported lifecycle roots; preserve evaluator fallback for unsupported hooks.
- `engine/crates/route-engine/src/service_native_worker.rs` — dispatch verified native lifecycle entries and test Boolean result handling.
- `doc/service-runtime.md`, `doc/internal/oid-compiler-cache.md` — document the exact native ABI boundary.
- `doc/internal/health-audit.md` — record A-16.
- `container/controller/src/container_task_execution.rs` — rustfmt correction.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Previous Container CI: **passed**.
- Previous main CI: **failed only at rustfmt** in the new CTI no-edge test closure; engine Clippy/test were skipped.
- CI for this combined implementation/formatting commit pending.

---

## 2026-12-09 — CTI behavioral-test formatting follow-up (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-15:** Applied rustfmt's requested multiline layout to the new CTI graph fixtures and panic closures. No runtime behavior changed.

### Files Changed
- `container/controller/src/container_task_execution.rs` — formatting-only correction to the new graph-runner tests.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI for the behavioral-test commit: **passed**.
- Main CI: **failed only at engine `cargo fmt --all -- --check`**, with formatting diffs in the newly added tests; check/clippy/test for engine were skipped.
- CI for this formatting correction pending.

---

## 2026-12-09 — CTI interruption behavior tests (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-15:** Added end-to-end unit coverage through `TaskExecution::run` for compiler-declared cancellation and timeout edges, including the no-edge terminal-error path. A test-only immutable image constructor keeps the fixture isolated from production loading/publication.

### Files Changed
- `container/controller/src/container_task_execution.rs` — actual graph-runner interruption tests.
- `container/controller/src/container_task_loader.rs` — test-only CTI image fixture constructor.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Container CI on the preceding implementation commit: **passed** (format, check, Clippy, tests).
- Main CI formatting and Clippy on the preceding commit: **passed**; workspace tests were still running at last inspection.
- CI for this expanded test commit pending.

---

## 2026-12-09 — CTI formatting verification follow-up (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-15:** Adjusted the new CTI interruption tests to rustfmt's canonical layout after the first main CI run correctly rejected three long `assert_eq!` expressions. No runtime behavior changed.

### Files Changed
- `container/controller/src/container_task_execution.rs` — rustfmt-only correction.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Initial Container CI: **passed** (format, check, Clippy, tests).
- Initial main CI: **failed only at engine `cargo fmt --all -- --check`**, reporting the three formatting differences above; remaining engine steps were skipped.
- Re-run of Container CI and main CI pending this formatting correction.

---

## 2026-12-09 — CTI interruption-edge execution (feat/service-cti-runtime-completion)

### Tracking IDs Resolved
- **A-15 (High — CTI interruption control flow):** Fixed `TaskExecution::run` returning immediately after arming a compiled cancellation/timeout edge. The interrupted node is now terminal for dependency accounting, its declared exceptional edge is scheduled, and the handler path is allowed to execute once without being immediately interrupted again. If no matching edge exists, the original terminal cancellation/deadline error is preserved. Added focused tests for interruption precedence, edge selection, and missing-edge behavior.

### Files Changed
- `container/controller/src/container_task_execution.rs` — exceptional-edge routing, one-shot interruption state, and unit tests.
- `doc/internal/health-audit.md` — recorded A-15 as fixed.
- `doc/internal/container-integrity.md` — documented CTI execution boundary and interruption behavior.
- `doc/internal/commit-details.md` — this entry.

### Verification Run
- Pending GitHub Actions Container CI and workspace CI for this commit. No local Cargo build is claimed.

---

# RBE — Commit Details Ledger

> **Mandatory rule (`AGENTS.md` §2.4 & `CLAUDE.md`):** Every commit MUST prepend a new section at the top of this file recording the exact tracking IDs (`H-XX` health, `A-XX` architecture, `M-XX` maintenance/feature), files changed, behavioral changes, and verification commands run.

---

## 2026-12-04 — Repository Health Checkup Phase 1 + Critical Security & Panic Hardening (`fix/repository-health-build-py`)

### Tracking IDs Resolved
- **H-01 (Critical — Container CI Clippy):** Extracted `ActiveTaskPinMap` type alias in [`container/bin/src/main.rs`](../../container/bin/src/main.rs) (`CTI_ACTIVE_TASKS`, `active_task_pins()`), clearing `clippy::type_complexity` so Container CI reaches `cargo test`.
- **H-02 (High — CI Coverage Blind Spots):**
  - Added least-privilege [`workspaces-ci.yml`](../../.github/workflows/workspaces-ci.yml) (`permissions: contents: read`) running `cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` for `global/`, `service/`, `atomic-io/`, `error-client/`, `storage-sync-journal/`, and `lib/`.
  - Added `pull_request` trigger to [`group-memory-ci.yml`](../../.github/workflows/group-memory-ci.yml).
  - Fixed 2 `clippy::manual_is_multiple_of` lints in [`global/ipc/src/lib.rs`](../../global/ipc/src/lib.rs) caught by the new `global/` Clippy check.
- **H-03 (High — Obsolete Write-Enabled Workflows):** Removed `.github/workflows/one-shot-phase6-process-bench.yml`, `.github/workflows/tls-lock-refresh-once.yml`, and `.github/scripts/phase6_process_bench_patch.py` per `AGENTS.md` §5.
- **H-04 (High — Lockfile Policy):** Reconciled [`.gitignore`](../../.gitignore) to remove duplicate `container/Cargo.lock` and explicitly unignore all 4 tracked lockfiles (`!engine/Cargo.lock`, `!container/Cargo.lock`, `!atomic-io/Cargo.lock`, `!sdk/rbe-sdk/Cargo.lock`); refreshed `engine/Cargo.lock` and `container/Cargo.lock`.
- **H-05 (Medium — macOS Matrix Cancellations):** Set `fail-fast: false` and `timeout-minutes: 45` on [`runtime-binaries.yml`](../../.github/workflows/runtime-binaries.yml) and [`sdk-toolchain.yml`](../../.github/workflows/sdk-toolchain.yml).
- **H-06 (Medium — Zero-Test Crates & Unused Dependencies):**
  - Removed 3 unused direct dependencies: `anyhow` from `engine/crates/config/Cargo.toml`, `tower` from `engine/crates/security/Cargo.toml`, and `error-client` from `vault/core/Cargo.toml`.
  - Added unit tests to [`global/paths/src/lib.rs`](../../global/paths/src/lib.rs) (`paths-global`) and [`lib/src/main.rs`](../../lib/src/main.rs) (`engine-lib`), bringing test coverage to **58/58 Cargo packages**.
- **H-07 (Medium — Documentation Count Drift):** Reconciled package/manifest counts (`58` packages / `64` manifests including `6` workspaces) across [`README.md`](../../README.md) and [`doc/README.md`](../README.md).
- **A-08 (Critical — Hardcoded Default RootAdmin Password):** Added 192-bit CSPRNG `generate_ephemeral_bootstrap_password()` (+ unit test) in [`package/core/server/src/lib.rs`](../../package/core/server/src/lib.rs) and replaced the hardcoded `"change-me"` fallback in both [`package/core/server/src/main.rs`](../../package/core/server/src/main.rs) and [`lib/src/main.rs`](../../lib/src/main.rs).
- **A-14 (Low–Med — Security-Boundary `.unwrap()` Panics):** Replaced all 15 non-test `.lock().unwrap()` calls in [`engine/crates/security/src/counter.rs`](../../engine/crates/security/src/counter.rs), [`engine/crates/security/src/ip_strikes.rs`](../../engine/crates/security/src/ip_strikes.rs), [`container/environment/src/abuse.rs`](../../container/environment/src/abuse.rs), and [`container/environment/src/registry.rs`](../../container/environment/src/registry.rs) with poison-recovering `.lock().unwrap_or_else(|e| e.into_inner())`.
- **M-01 (Process / Agent Governance):** Created [`doc/internal/health-audit.md`](health-audit.md) and [`doc/internal/commit-details.md`](commit-details.md); updated [`AGENTS.md`](../../AGENTS.md) and [`CLAUDE.md`](../../CLAUDE.md) so every future commit updates this ledger.

### Newly Audited & Tracked for Next Phases (Not Changed in This Commit)
- **H-08:** 15 oversized Rust files >1,500 lines.
- **H-09:** 66/70 `unsafe` blocks lack nearby `// SAFETY:` comments.
- **A-01 – A-07, A-09 – A-13:** Cross-workspace logger/engine cycle (`A-01`), `les ↔ package` cycle (`A-02`), `engine-rel` compiler/runtime split (`A-03`), `backend` 3-binary split (`A-04`), live `pm-global`/`ipc-global` cutover (`A-05`), duplicate `rpx` binaries (`A-06`), dependency major-version alignment (`A-07`), 25 `OnceLock<Mutex<...>>` global statics (`A-09`), `engine-core` kitchen-sink split (`A-10`), production shell spawns (`A-11`), sync `thread::sleep` in `binary_updates.rs` (`A-12`), and `build.rs` compile-time coupling (`A-13`).

### Verification Run
- `cargo fmt --all -- --check` across all 18 workspaces and standalone manifests — **passed**.
- `cargo clippy --workspace --all-targets --locked -- -D warnings` on `engine/` and `container/` — **passed (0 warnings)**.
- `cargo clippy --all-targets -- -D warnings` + `cargo test` on `global/`, `service/`, `lib/`, `engine-server-security`, `container-environment`, and `rbe-package-server` — **passed**.
- Markdown relative-link audit across the entire repository (outside `doc/archive/`) — **0 broken links**.
