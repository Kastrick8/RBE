//! Phase 2 native lowering for linked REL callables. Unsupported semantics remain evaluator-backed.

use std::collections::BTreeMap;

use crate::ast::{Expr, FunctionDef, Statement};
use crate::oid_link::{LinkedRelKind, LinkedRelSymbolSpec};
use crate::oid_materialize::{NativeOidFragment, NativeSymbolicCall};
use crate::rel_optimizer::optimize_function;
use crate::service_oid::{
    lower_native_bool_return, OidError, OidTarget, OID_FLAG_BASELINE_CPU, OID_FLAG_CALLABLE_LEAF,
    OID_FLAG_RETURNS_BOOL,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeRelLowering {
    Native(NativeOidFragment),
    EvaluatorFallback { reason: String },
}

impl NativeRelLowering {
    pub fn fallback_reason(&self) -> Option<&str> {
        match self {
            Self::Native(_) => None,
            Self::EvaluatorFallback { reason } => Some(reason),
        }
    }
}

pub fn lower_linked_rel_function(
    symbol: &LinkedRelSymbolSpec,
    function: &FunctionDef,
    target: &OidTarget,
) -> Result<NativeRelLowering, OidError> {
    lower_linked_rel_function_with_symbols(symbol, function, target, &BTreeMap::new())
}

/// The name map only resolves a local spelling. The linked symbol dependency
/// set must independently contain the canonical target before code is emitted.
/// Lifecycle adapter for hooks whose optional context parameter is provably
/// unused. The worker may omit that argument only after this syntactic proof;
/// any reference keeps the whole Service on the evaluator path.
pub fn lower_linked_rel_lifecycle_function_with_symbols(
    symbol: &LinkedRelSymbolSpec,
    function: &FunctionDef,
    target: &OidTarget,
    callable_symbols: &BTreeMap<String, String>,
) -> Result<NativeRelLowering, OidError> {
    if function.params.is_empty() {
        return lower_linked_rel_function_with_symbols(
            symbol,
            function,
            target,
            callable_symbols,
        );
    }
    if function.params.len() != 1 {
        return Ok(fallback(
            "lifecycle hooks may declare at most one context parameter",
        ));
    }
    let parameter = &function.params[0];
    if statements_reference_identifier(&function.body, parameter) {
        return Ok(fallback(format!(
            "lifecycle context parameter {parameter:?} is used; native argument marshalling is not implemented"
        )));
    }
    let mut parameter_free = function.clone();
    parameter_free.params.clear();
    lower_linked_rel_function_with_symbols(
        symbol,
        &parameter_free,
        target,
        callable_symbols,
    )
}

fn statements_reference_identifier(statements: &[Statement], name: &str) -> bool {
    statements.iter().any(|statement| match statement {
        Statement::Const { value, .. }
        | Statement::Return(value)
        | Statement::Expr(value) => expression_references_identifier(value, name),
        Statement::If {
            condition,
            then_body,
            else_body,
        } => {
            expression_references_identifier(condition, name)
                || statements_reference_identifier(then_body, name)
                || statements_reference_identifier(else_body, name)
        }
    })
}

fn expression_references_identifier(expression: &Expr, name: &str) -> bool {
    match expression {
        Expr::Ident(identifier) => identifier == name,
        Expr::Member(target, _) | Expr::UnaryNot(target) => {
            expression_references_identifier(target, name)
        }
        Expr::Call(callee, arguments) => {
            expression_references_identifier(callee, name)
                || arguments
                    .iter()
                    .any(|argument| expression_references_identifier(argument, name))
        }
        Expr::Object(fields) => fields
            .iter()
            .any(|(_, value)| expression_references_identifier(value, name)),
        Expr::Array(values) => values
            .iter()
            .any(|value| expression_references_identifier(value, name)),
        Expr::Binary { left, right, .. } => {
            expression_references_identifier(left, name)
                || expression_references_identifier(right, name)
        }
        Expr::String(_) | Expr::Number(_) | Expr::Bool(_) | Expr::Null => false,
    }
}

pub fn lower_linked_rel_function_with_symbols(
    symbol: &LinkedRelSymbolSpec,
    function: &FunctionDef,
    target: &OidTarget,
    callable_symbols: &BTreeMap<String, String>,
) -> Result<NativeRelLowering, OidError> {
    if !matches!(
        symbol.kind,
        LinkedRelKind::Function
            | LinkedRelKind::FirstClassFunction
            | LinkedRelKind::ModuleExport
            | LinkedRelKind::ServiceExport
    ) {
        return Ok(fallback(format!(
            "linked REL kind {:?} is not in the native callable subset",
            symbol.kind
        )));
    }
    if symbol.required_symbols.iter().any(|dependency| {
        !callable_symbols
            .values()
            .any(|canonical| canonical == dependency)
    }) {
        return Ok(fallback(
            "linked REL dependencies are outside the resolved same-Service export namespace",
        ));
    }
    if !symbol.capabilities.is_empty() {
        return Ok(fallback(
            "linked REL callable crosses a host capability; native capability stubs are not implemented",
        ));
    }
    if !function.params.is_empty() {
        return Ok(fallback(
            "linked REL callable has parameters; argument marshalling is not implemented",
        ));
    }

    let (optimized, _) = optimize_function(function);
    let (machine_code, symbolic_calls) = match optimized.body.as_slice() {
        [Statement::Return(Expr::Bool(value))] => (lower_native_bool_return(*value, target)?, Vec::new()),
        [Statement::Return(Expr::Call(callee, args))] if args.is_empty() => {
            let Expr::Ident(name) = callee.as_ref() else {
                return Ok(fallback("native Service call target must be a statically named export"));
            };
            let Some(target_symbol) = callable_symbols.get(name) else {
                return Ok(fallback(format!("native Service call target {name:?} is not in the resolved export namespace")));
            };
            if !symbol.required_symbols.contains(target_symbol) {
                return Ok(fallback(format!("native Service call target {name:?} is not in the linked dependency set")));
            }
            let (code, offset) = match (target.arch.as_str(), target.abi.as_str()) {
                ("x86_64", "msvc") => (vec![0x48, 0x83, 0xEC, 0x28, 0xE8, 0, 0, 0, 0, 0x48, 0x83, 0xC4, 0x28, 0xC3], 5),
                ("x86_64", "gnu" | "musl") => (vec![0x48, 0x83, 0xEC, 0x08, 0xE8, 0, 0, 0, 0, 0x48, 0x83, 0xC4, 0x08, 0xC3], 5),
                ("aarch64", "gnu" | "musl" | "native") if target.os != "windows" => {
                    let mut code = Vec::with_capacity(16);
                    // Preserve the caller's frame pointer and link register.
                    // AAPCS64 keeps SP 16-byte aligned across BL calls.
                    for instruction in [
                        0xA9BF_7BFDu32, // stp x29, x30, [sp, #-16]!
                        0x9400_0000u32, // bl <pinned OID>
                        0xA8C1_7BFDu32, // ldp x29, x30, [sp], #16
                        0xD65F_03C0u32, // ret
                    ] {
                        code.extend_from_slice(&instruction.to_le_bytes());
                    }
                    (code, 4)
                }
                _ => return Ok(fallback(format!("native linked calls are unsupported for target {}", target.label()))),
            };
            (code, vec![NativeSymbolicCall { offset, target_symbol: target_symbol.clone(), addend: 0 }])
        }
        _ => return Ok(fallback("callable is outside the constant-Boolean or zero-argument linked-call subset after optimization")),
    };

    let mut fragment = NativeOidFragment::executable(machine_code);
    fragment.symbolic_calls = symbolic_calls;
    fragment.flags = OID_FLAG_BASELINE_CPU
        | OID_FLAG_RETURNS_BOOL
        | if fragment.symbolic_calls.is_empty() {
            OID_FLAG_CALLABLE_LEAF
        } else {
            0
        };
    fragment.alignment = match target.arch.as_str() {
        "aarch64" => 4,
        "x86_64" => 16,
        _ => {
            return Ok(fallback(format!(
                "unsupported native target {}",
                target.label()
            )))
        }
    };
    Ok(NativeRelLowering::Native(fragment))
}

fn fallback(reason: impl Into<String>) -> NativeRelLowering {
    NativeRelLowering::EvaluatorFallback {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::ast::BinaryOp;
    use crate::oid_materialize::materialize_rel_records;
    use crate::rel_oid_bridge::reconcile_rel_cache;
    use crate::service_oid::{OidCache, OidRecordKind, OidRelocationKind};

    fn symbol(kind: LinkedRelKind) -> LinkedRelSymbolSpec {
        LinkedRelSymbolSpec {
            canonical_id: "service_demo_ready".into(),
            kind,
            source_sha256: "a".repeat(64),
            required_symbols: BTreeSet::new(),
            capabilities: BTreeSet::new(),
        }
    }

    fn bool_function(value: bool) -> FunctionDef {
        FunctionDef {
            name: "ready".into(),
            params: Vec::new(),
            body: vec![Statement::Return(Expr::Bool(value))],
        }
    }

    fn project_root(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before UNIX epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "rbe-rel-native-lowering-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn constant_boolean_leaf_emits_real_machine_code() {
        let target = OidTarget::current();
        let symbol = symbol(LinkedRelKind::ServiceExport);
        let true_lowering =
            lower_linked_rel_function(&symbol, &bool_function(true), &target).unwrap();
        let false_lowering =
            lower_linked_rel_function(&symbol, &bool_function(false), &target).unwrap();

        let NativeRelLowering::Native(true_fragment) = true_lowering else {
            panic!("constant true leaf should lower natively");
        };
        let NativeRelLowering::Native(false_fragment) = false_lowering else {
            panic!("constant false leaf should lower natively");
        };
        assert!(!true_fragment.machine_code.is_empty());
        assert!(!false_fragment.machine_code.is_empty());
        assert_ne!(true_fragment.machine_code, false_fragment.machine_code);
        assert_eq!(
            true_fragment.flags,
            OID_FLAG_CALLABLE_LEAF | OID_FLAG_BASELINE_CPU | OID_FLAG_RETURNS_BOOL
        );
        assert!(true_fragment.required_oids.is_empty());
        assert!(true_fragment.relocations.is_empty());
    }

    #[test]
    fn scalar_optimizer_expands_native_leaf_subset_without_widening_abi() {
        let target = OidTarget::current();
        let function = FunctionDef {
            name: "ready".into(),
            params: Vec::new(),
            body: vec![
                Statement::Const {
                    name: "enabled".into(),
                    value: Expr::Bool(true),
                },
                Statement::If {
                    condition: Expr::Binary {
                        left: Box::new(Expr::Number(2.0)),
                        op: BinaryOp::Greater,
                        right: Box::new(Expr::Number(1.0)),
                    },
                    then_body: vec![Statement::Return(Expr::Ident("enabled".into()))],
                    else_body: vec![Statement::Return(Expr::Bool(false))],
                },
            ],
        };

        let lowering =
            lower_linked_rel_function(&symbol(LinkedRelKind::ServiceExport), &function, &target)
                .unwrap();
        let NativeRelLowering::Native(fragment) = lowering else {
            panic!("optimizer-proven Boolean leaf should lower natively");
        };
        assert!(!fragment.machine_code.is_empty());
        assert_eq!(
            fragment.flags,
            OID_FLAG_CALLABLE_LEAF | OID_FLAG_BASELINE_CPU | OID_FLAG_RETURNS_BOOL
        );
        assert!(fragment.required_oids.is_empty());
        assert!(fragment.relocations.is_empty());
    }

    #[test]
    fn aarch64_zero_argument_call_preserves_link_register() {
        let mut target = OidTarget::current();
        target.arch = "aarch64".into();
        target.os = "linux".into();
        target.abi = "gnu".into();
        target.pointer_width = 64;
        target.little_endian = true;

        let caller = LinkedRelSymbolSpec {
            canonical_id: "service_demo_caller".into(),
            kind: LinkedRelKind::ServiceExport,
            source_sha256: "a".repeat(64),
            required_symbols: BTreeSet::from(["service_demo_helper".into()]),
            capabilities: BTreeSet::new(),
        };
        let function = FunctionDef {
            name: "caller".into(),
            params: Vec::new(),
            body: vec![Statement::Return(Expr::Call(
                Box::new(Expr::Ident("helper".into())),
                Vec::new(),
            ))],
        };
        let namespace = BTreeMap::from([("helper".into(), "service_demo_helper".into())]);

        let lowered =
            lower_linked_rel_function_with_symbols(&caller, &function, &target, &namespace)
                .unwrap();
        let NativeRelLowering::Native(fragment) = lowered else {
            panic!("AArch64 zero-argument linked call should lower natively");
        };
        assert_eq!(fragment.alignment, 4);
        assert_eq!(fragment.symbolic_calls[0].offset, 4);
        assert_eq!(fragment.machine_code.len(), 16);
        assert_eq!(
            u32::from_le_bytes(fragment.machine_code[4..8].try_into().unwrap()),
            0x9400_0000
        );
    }

    #[test]
    fn parameters_dependencies_and_capabilities_fallback_explicitly() {
        let target = OidTarget::current();

        let mut with_param = bool_function(true);
        with_param.params.push("value".into());
        let lowered =
            lower_linked_rel_function(&symbol(LinkedRelKind::ServiceExport), &with_param, &target)
                .unwrap();
        assert!(lowered
            .fallback_reason()
            .expect("parameterized function must fallback")
            .contains("marshalling"));

        let mut with_dependency = symbol(LinkedRelKind::ServiceExport);
        with_dependency
            .required_symbols
            .insert("module_math_ready".into());
        let lowered =
            lower_linked_rel_function(&with_dependency, &bool_function(true), &target).unwrap();
        assert!(lowered
            .fallback_reason()
            .expect("dependent function must fallback")
            .contains("dependencies"));

        let mut with_capability = symbol(LinkedRelKind::ServiceExport);
        with_capability.capabilities.insert("network:public".into());
        let lowered =
            lower_linked_rel_function(&with_capability, &bool_function(true), &target).unwrap();
        assert!(lowered
            .fallback_reason()
            .expect("capability function must fallback")
            .contains("capability"));
    }

    #[test]
    fn zero_argument_linked_export_call_emits_symbolic_call_relocation() {
        let target = OidTarget::current();
        if target.arch != "x86_64" || !matches!(target.abi.as_str(), "msvc" | "gnu" | "musl") {
            return;
        }
        let mut caller = symbol(LinkedRelKind::ServiceExport);
        caller.canonical_id = "service_demo_caller".into();
        caller.required_symbols.insert("service_demo_helper".into());
        let function = FunctionDef {
            name: "caller".into(),
            params: Vec::new(),
            body: vec![Statement::Return(Expr::Call(
                Box::new(Expr::Ident("helper".into())),
                Vec::new(),
            ))],
        };
        let namespace = BTreeMap::from([("helper".into(), "service_demo_helper".into())]);
        let lowered =
            lower_linked_rel_function_with_symbols(&caller, &function, &target, &namespace)
                .expect("lower linked call");
        let NativeRelLowering::Native(fragment) = lowered else {
            panic!("verified zero-argument call should lower natively");
        };
        assert_eq!(fragment.symbolic_calls.len(), 1);
        assert_eq!(fragment.symbolic_calls[0].offset, 5);
        assert_eq!(
            fragment.symbolic_calls[0].target_symbol,
            "service_demo_helper"
        );
        assert_eq!(fragment.machine_code[4], 0xE8);
        assert_eq!(fragment.machine_code.last(), Some(&0xC3));
    }

    #[test]
    fn unsupported_body_and_non_leaf_kind_do_not_get_placeholder_code() {
        let target = OidTarget::current();
        let function = FunctionDef {
            name: "ready".into(),
            params: Vec::new(),
            body: vec![Statement::Return(Expr::Null)],
        };
        let lowered =
            lower_linked_rel_function(&symbol(LinkedRelKind::ServiceExport), &function, &target)
                .unwrap();
        assert!(lowered.fallback_reason().is_some());

        let lowered = lower_linked_rel_function(
            &symbol(LinkedRelKind::Method),
            &bool_function(true),
            &target,
        )
        .unwrap();
        assert!(lowered.fallback_reason().is_some());
    }

    #[test]
    fn symbolic_call_materializes_against_the_same_linked_oid_bindings() {
        let root = project_root("symbolic-call");
        let mut cache = OidCache::open_or_rebuild(&root).expect("open OID cache");
        let mut caller = symbol(LinkedRelKind::ServiceExport);
        caller.canonical_id = "service_demo_caller".into();
        caller.required_symbols.insert("service_demo_helper".into());
        let mut helper = symbol(LinkedRelKind::ServiceExport);
        helper.canonical_id = "service_demo_helper".into();
        let desired = vec![caller.clone(), helper.clone()];
        let report = reconcile_rel_cache(&mut cache, &desired, &BTreeSet::new())
            .expect("allocate linked Service OIDs");
        let target = cache.index().target.clone();
        if target.arch != "x86_64" || !matches!(target.abi.as_str(), "msvc" | "gnu" | "musl") {
            let _ = std::fs::remove_dir_all(root);
            return;
        }
        let namespace = BTreeMap::from([("helper".into(), helper.canonical_id.clone())]);
        let caller_fn = FunctionDef {
            name: "caller".into(),
            params: Vec::new(),
            body: vec![Statement::Return(Expr::Call(
                Box::new(Expr::Ident("helper".into())),
                Vec::new(),
            ))],
        };
        let NativeRelLowering::Native(caller_fragment) =
            lower_linked_rel_function_with_symbols(&caller, &caller_fn, &target, &namespace)
                .expect("lower caller")
        else {
            panic!("caller should lower natively");
        };
        let NativeRelLowering::Native(helper_fragment) =
            lower_linked_rel_function(&helper, &bool_function(true), &target)
                .expect("lower helper")
        else {
            panic!("helper should lower natively");
        };
        materialize_rel_records(
            &cache,
            &report.bindings,
            &BTreeMap::from([
                (caller.canonical_id.clone(), caller_fragment),
                (helper.canonical_id.clone(), helper_fragment),
            ]),
        )
        .expect("resolve symbolic call to allocated OID");

        let record = cache
            .read_record(report.bindings[&caller.canonical_id].oid)
            .expect("read caller OID record");
        assert_eq!(record.relocations.len(), 1);
        assert_eq!(record.relocations[0].kind, OidRelocationKind::CallTarget);
        assert_eq!(
            record.relocations[0].target_oid,
            report.bindings[&helper.canonical_id].oid
        );
        assert!(record
            .required_oids
            .contains(&record.relocations[0].target_oid));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn lowered_boolean_fragment_materializes_as_sparse_service_export_record() {
        let root = project_root("materialize");
        let mut cache = OidCache::open_or_rebuild(&root).expect("open OID cache");
        let symbol = symbol(LinkedRelKind::ServiceExport);
        let report =
            reconcile_rel_cache(&mut cache, std::slice::from_ref(&symbol), &BTreeSet::new())
                .expect("allocate linked REL OID");
        let oid = report.bindings[&symbol.canonical_id].oid;

        let lowering =
            lower_linked_rel_function(&symbol, &bool_function(true), &cache.index().target)
                .expect("lower Boolean leaf");
        let NativeRelLowering::Native(fragment) = lowering else {
            panic!("Boolean leaf must be native");
        };
        let materialized = materialize_rel_records(
            &cache,
            &report.bindings,
            &BTreeMap::from([(symbol.canonical_id.clone(), fragment)]),
        )
        .expect("materialize linked REL record");
        assert!(materialized.changed_oids.contains(&oid));

        let record = cache
            .read_record(oid)
            .expect("read materialized OID record");
        assert_eq!(record.kind, OidRecordKind::ServiceExport);
        assert!(record.flags & OID_FLAG_RETURNS_BOOL != 0);
        assert!(!record.machine_code.is_empty());

        let _ = std::fs::remove_dir_all(root);
    }
}
