# Native Service lowering and relocation boundary

Status: implemented zero-argument Boolean native Service exports on supported x86_64 Unix/Windows and AArch64 Unix targets. Private same-Service helpers may receive one compiler-proven Boolean literal argument; unsupported public signatures remain evaluator-backed.

## Current executable subset

RELC emits native fragments only for callable linked REL roots that:

- are a Function, FirstClassFunction, ModuleExport, or ServiceExport;
- have no host capability requirements;
- optimize to one provably equivalent Boolean return or one statically resolved same-Service call; public Service exports remain zero-argument, while private Function helpers may accept one Boolean parameter only when it is returned unchanged or provably unused;
- lifecycle hooks remain zero-argument at the machine-code boundary and may declare one context parameter only when the compiler proves that parameter is never referenced by the body.

A caller's linked `required_symbols` must independently contain the exact canonical callee. The compiler resolves local export names to canonical symbols, and OID materialization resolves those symbols against the same binding generation. No numeric-OID guessing or zero-target fallback is allowed.

Native Service selection remains all-or-nothing per Service. Every public export and lifecycle root must lower; otherwise the whole Service stays evaluator-backed.

## Call-site ABI

- x86_64 MSVC callers reserve the 32-byte shadow space and maintain 16-byte call alignment.
- x86_64 GNU/musl callers maintain System V stack alignment.
- AArch64 Unix callers preserve x29/x30 around BL and maintain 16-byte SP alignment.
- Private helper Boolean literals are passed in the platform's first integer argument register (RCX on Windows x86_64, RDI on System V x86_64, X0 on AArch64); public Service OID entry calls remain zero-argument. Boolean results remain in the platform integer return register.
- AArch64 native executable mappings synchronize data and instruction caches before becoming executable.

The worker executes x86_64 Unix/Windows and AArch64 Unix payloads. AArch64 Windows remains evaluator-backed. Bootstrap validation requires a non-zero OID index generation, unique OIDs/entry offsets, in-payload entries, and architecture-appropriate instruction alignment (four bytes on AArch64).

## Service OID invocation path

Native Service exports can be invoked through the authoritative REL OID rather than resolving a function name at the call site:

1. For a whole-Service native selection, RELC keeps the export's canonical symbol in the ServiceExport Task plan. Evaluator-backed Services keep the exported function name instead.
2. OID assembly resolves a native-selected symbol against the reconciled OID index and serializes the resulting `oid-<n>` operation into the Service capability slot.
3. The Container dispatches the ServiceCall through CapabilityBroker authorization and the trusted host capability bridge.
4. ServiceManager routes `CallOid` through Service IPC (or Service Mother). The native Service host passes the OID to `NativeServiceExecutor::call_oid`.
5. The executor resolves the OID only against verified public exports in the native worker bootstrap. Lifecycle entries and unknown OIDs are rejected.

The Service OID call path accepts zero arguments and returns a Boolean. The host bridge accepts an empty payload or a JSON argument array, but the native executor rejects non-empty arrays before entering executable memory.

Interpreted Service exports are also represented as brokered ServiceCall Tasks, but use the exported function name as the operation instead of an OID. The ServiceManager routes those calls to the existing `ServiceProgramExecutor`, so the full interpreted function body remains inside its owning Service process.

QuickDB remains Service-local and evaluator-backed. A brokered QuickDB request is routed to the owning Service process, where `ServiceProgramExecutor` operates on that Service's existing `QuickDb` instance. CTI QuickDB operations are namespaced by graph execution and cleanup-scope IDs; matching Cleanup nodes automatically drop the filters created by that scope on success, failure, timeout, or cancellation. The Controller does not maintain a second QuickDB registry, and native Service selection does not claim QuickDB operations are native.

## Relocation contract

OID record validation and the Service OID adapter recognize:

- `REL32_TO_OID`: four-byte relative OID target patch; target must be in the declared dependency closure.
- `ABS64_TO_DATA`: eight-byte service-data-base patch using the v1 data-base marker.
- `CALL_TARGET`: exact x86_64 `E8 rel32` or AArch64 `BL imm26` instruction only. x86_64 points to the four-byte displacement after `E8`; AArch64 points to the aligned four-byte instruction. Both must target a declared dependency.
- `CONST_ADDRESS` and `JUMP_TABLE`: rejected because v1 does not define sufficient target-specific semantics.

The assembler applies architecture-specific relocation math, validates patch bounds, alignment, opcode, signed displacement range, and pinned target membership. OID record validation rejects patches that extend beyond their owning machine-code fragment or overlap another relocation before assembly begins. Unsupported relocation classes remain hard failures or explicit evaluator fallback; they are never reinterpreted as another patch kind.

## End-to-end verification

Tests cover:

- symbolic export-name resolution and canonical dependency enforcement;
- same-generation OID materialization;
- x86_64 and AArch64 call relocation adaptation;
- x86_64 and AArch64 BL/CALL patching in the Service assembler;
- execution of assembled caller-to-callee payloads through the native worker on the matching host architecture;
- canonical Boolean result validation;
- parameterized public Service exports remain evaluator-backed until exact argument arity is carried in the verified worker bootstrap;
- rejection of stale linked-binding OIDs and identity digests before record materialization;
- OID generation overflow rejection without partial ownership mutation;
- native worker rejection of zero-generation and unaligned AArch64 entry bindings.

Architecture-specific execution tests are gated to the matching host. The CI matrix must still compile the AArch64 code on ARM targets.

## Remaining native boundaries

The native ABI remains deliberately narrow. The following are not implemented and must continue to select the evaluator rather than producing partially native Services:

1. Public Service argument/return marshalling and general typed REL values, including register/stack classification. The existing private-helper subset is limited to one Boolean literal argument.
2. Lifecycle context/event marshalling when the parameter is used.
3. Native host-capability stubs and native QuickDB operations. The interpreted Service QuickDB IPC adapter is Service-local and does not make QuickDB native.
4. Additional call forms beyond direct statically named same-Service calls with zero or one Boolean literal argument.
5. REL exception/unwind and non-Boolean error propagation across native call frames.

Do not silently ignore parameters, substitute default values, or bypass the Controller's authority checks.

## Safe selection rule

Until a target's call ABI, data ABI, lifecycle marshalling, and error behavior are implemented and tested, unsupported roots remain evaluator-backed. A Service must never be partially native merely because some exports compiled successfully. Native selection reports a precise fallback reason per Service.
