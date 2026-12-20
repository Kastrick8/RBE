# Native Service lowering and relocation boundary

Status: implementation boundary and acceptance contract for extending the native Service subset. This document does not claim the unsupported lowering paths are implemented.

## Current executable subset

RELC currently emits native fragments only for callable linked REL roots that:

- are a Function, FirstClassFunction, ModuleExport, or ServiceExport;
- have no parameters;
- have no linked-symbol dependencies;
- have no host capability requirements;
- optimize to one provably equivalent Boolean return.

Native Service selection is all-or-nothing per Service. Every public export and every lifecycle root must lower; otherwise the entire Service remains evaluator-backed. The current worker ABI dispatches zero-argument Boolean entries. Parameterized lifecycle methods and non-Boolean bodies remain evaluator-backed.

## Relocation contract already enforced

OID record validation and the Service OID adapter currently recognize:

- `REL32_TO_OID`: a four-byte relative OID target patch, only when the target OID is in the record's declared dependency closure.
- `ABS64_TO_DATA`: an eight-byte service-data-base patch using the v1 data-base marker.
- `CALL_TARGET`, `CONST_ADDRESS`, and `JUMP_TABLE`: rejected by the Service adapter because v1 does not define sufficient target-specific semantics.

Patch bounds, overlap, target membership, entry bounds, and target identity are validated before assembly. Unsupported relocation classes must remain hard failures or explicit evaluator fallback; never reinterpret them as a different patch kind.

## Required work before linked calls can lower natively

A linked-call implementation needs a versioned, target-specific contract for:

1. **Call ABI:** argument and return-value classification, register/stack assignment, stack alignment, caller/callee-saved registers, and unwind/exception behavior.
2. **Call-site encoding:** exact instruction template and patch location for each supported target. A generic `REL32_TO_OID` data patch is not automatically a valid function call.
3. **Dependency closure:** every target must be a materialized callable OID in the same pinned generation, and every relocation target must be declared in the source record's dependency set.
4. **Service-local dispatch:** internal calls must not escape the assembled Service payload or cross into another Service's private address space.
5. **Failure semantics:** native calls must preserve REL error/return behavior; unsupported callees must force whole-Service evaluator fallback rather than creating a mixed table with unresolved native edges.
6. **Verification:** assembler tests for forward/backward calls, addends, out-of-range displacements, alignment, duplicate/overlapping patches, missing targets, and target ABI mismatch; worker tests must execute the emitted call chain.

## Lifecycle and parameter marshalling

The existing Service lifecycle contract permits zero or one parameter, but the native worker ABI currently accepts zero-argument Boolean hooks only. Expanding this requires a typed REL value ABI and explicit marshalling for lifecycle context/event values. It must preserve the evaluator's optional-hook behavior and Boolean success/failure contract. Do not silently ignore a lifecycle parameter or substitute a default value.

## Safe selection rule

Until the call ABI, data ABI, and lifecycle marshalling are defined and tested for a target, unsupported roots remain evaluator-backed. The Service must not be partially native merely because some exports compiled successfully. Native selection should continue to report a precise fallback reason per Service.
