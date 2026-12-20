# Native Service lowering and relocation boundary

Status: implementation boundary and acceptance contract for extending the native Service subset. This document does not claim the unsupported lowering paths are implemented.

## Current executable subset

RELC currently emits native fragments only for callable linked REL roots that:

- are a Function, FirstClassFunction, ModuleExport, or ServiceExport;
- have no parameters;
- have no linked-symbol dependencies, or only statically resolved zero-argument calls to exports in the same Service;
- have no host capability requirements;
- optimize to one provably equivalent Boolean return or one zero-argument call to a statically resolved same-Service export.

Native Service selection is all-or-nothing per Service. Every public export and every lifecycle root must lower; otherwise the entire Service remains evaluator-backed. The current worker ABI dispatches zero-argument Boolean entries. x86_64 callers preserve the Boolean result in the integer return register and use ABI-specific stack adjustment (Windows x64 shadow space/alignment or System V alignment). Parameterized lifecycle methods and non-Boolean bodies remain evaluator-backed.

## Relocation contract already enforced

OID record validation and the Service OID adapter currently recognize:

- `REL32_TO_OID`: a four-byte relative OID target patch, only when the target OID is in the record's declared dependency closure.
- `ABS64_TO_DATA`: an eight-byte service-data-base patch using the v1 data-base marker.
- `CALL_TARGET`: now accepted for the x86_64 `E8 rel32` instruction form only. The relocation must point at the four-byte displacement, its target must be in the record's declared dependency set, and the adapter rejects any other opcode/architecture. It is translated into the assembler's pinned-OID relative relocation.
- `CONST_ADDRESS` and `JUMP_TABLE`: still rejected because v1 does not define sufficient target-specific semantics.

Patch bounds, overlap, target membership, entry bounds, and target identity are validated before assembly. Unsupported relocation classes must remain hard failures or explicit evaluator fallback; never reinterpret them as a different patch kind.

## Linked-call lowering now implemented

The compiler resolves a direct `Ident()` call through the current Service's export-name-to-canonical-symbol map. It emits a symbolic call relocation only when the caller's linked `required_symbols` independently contains that exact canonical target. Materialization resolves the symbol against the same binding set, adds the target OID to the dependency closure, and writes a `CALL_TARGET` relocation. Missing or undeclared targets remain evaluator fallback; there is no numeric-OID guessing or zero target.

The current emitted call subset is deliberately narrow: one zero-argument call returned directly from a zero-argument Boolean function. The x86_64 emitter supports `msvc`, `gnu`, and `musl` ABI stack setup; the adapter verifies the displacement is immediately after `E8`, and the assembler performs the pinned-OID range-checked patch. Calls on other architectures/ABIs remain evaluator-backed.

## Remaining work before broad linked calls can lower natively

The narrow direct-call path is implemented, but general linked calls still need:

1. **Call ABI expansion:** argument and return-value classification, register/stack assignment, caller/callee-saved registers, and unwind/exception behavior beyond the current zero-argument Boolean return subset.
2. **Call-site encoding expansion:** AArch64 call-site encoding is not implemented; additional x86_64 call forms are not implemented.
3. **Dependency closure:** every target must be a materialized callable OID in the same pinned generation, and every relocation target must be declared in the source record's dependency set.
4. **Service-local dispatch:** internal calls must not escape the assembled Service payload or cross into another Service's private address space.
5. **Failure semantics:** native calls must preserve REL error/return behavior; unsupported callees must force whole-Service evaluator fallback rather than creating a mixed table with unresolved native edges.
6. **Verification:** add end-to-end worker execution tests for emitted call chains, plus cross-platform ABI tests and forward/backward range-boundary coverage. Unit coverage now checks symbolic resolution, dependency enforcement, OID materialization, and the x86_64 `E8 rel32` adapter path.

## Lifecycle and parameter marshalling

The existing Service lifecycle contract permits zero or one parameter, but the native worker ABI currently accepts zero-argument Boolean hooks only. Expanding this requires a typed REL value ABI and explicit marshalling for lifecycle context/event values. It must preserve the evaluator's optional-hook behavior and Boolean success/failure contract. Do not silently ignore a lifecycle parameter or substitute a default value.

## Safe selection rule

Until the call ABI, data ABI, and lifecycle marshalling are defined and tested for a target, unsupported roots remain evaluator-backed. The Service must not be partially native merely because some exports compiled successfully. Native selection should continue to report a precise fallback reason per Service.
