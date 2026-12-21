//! Phase 2 native lowering for linked REL callables. Unsupported semantics remain evaluator-backed.

use std::collections::BTreeMap;

use crate::ast::{Expr, FunctionDef, Statement};
use crate::oid_link::{LinkedRelKind, LinkedRelSymbolSpec};
use crate::oid_materialize::{NativeOidFragment, NativeSymbolicCall};
use crate::rel_optimizer::optimize_function;
use crate::service_oid::{
    lower_native_bool_argument_return, lower_native_bool_return, OidError, OidTarget,
    OID_FLAG_BASELINE_CPU, OID_FLAG_CALLABLE_LEAF, OID_FLAG_RETURNS_BOOL,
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
    lower_linked_rel_function_with_signatures(
        symbol,
        function,
        target,
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
}

/// The name map only resolves a local spelling. The linked symbol dependency
/// set must independently contain the canonical target before code is emitted.
pub fn lower_linked_rel_function_with_symbols(
    symbol: &LinkedRelSymbolSpec,
    function: &FunctionDef,
    target: &OidTarget,
    callable_symbols: &BTreeMap<String, String>,
) -> Result<NativeRelLowering, OidError> {
    lower_linked_rel_function_with_signatures(
        symbol,
        function,
        target,
        callable_symbols,
        &BTreeMap::new(),
    )
}

/// Like `lower_linked_rel_function_with_symbols`, but also receives the
/// compiler-authored parameter count for each callable name. Only a single
/// Boolean literal argument is currently marshalled.
pub fn lower_linked_rel_function_with_signatures(
    symbol: &LinkedRelSymbolSpec,
    function: &FunctionDef,
    target: &OidTarget,
    callable_symbols: &BTreeMap<String, String>,
    callable_arities: &BTreeMap<String, usize>,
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
            "linked REL dependencies are outside the resolved same-Service callable namespace",
        ));
    }
    if !symbol.capabilities.is_empty() {
        return Ok(fallback(
            "linked REL callable crosses a host capability; native capability stubs are not implemented",
        ));
    }

    let (mut optimized, _) = optimize_function(function);
    let returns_boolean_parameter = function.params.len() == 1
        && matches!(
            symbol.kind,
            LinkedRelKind::Function | LinkedRelKind::ServiceExport
        )
        && matches!(
            optimized.body.as_slice(),
            [Statement::Return(Expr::Ident(name))] if name == &function.params[0]
        );
    if !function.params.is_empty() {
        if !matches!(
            symbol.kind,
            LinkedRelKind::Function | LinkedRelKind::ServiceExport
        ) || function.params.len() != 1
        {
            return Ok(fallback(
                "native callable supports only one private Boolean helper parameter",
            ));
        }
        if !returns_boolean_parameter
            && statements_reference_identifier(&optimized.body, &function.params[0])
        {
            return Ok(fallback(
                "native helper parameter is used outside the supported Boolean identity return",
            ));
        }
        // An unused helper parameter is semantically inert; public exports are
        // never allowed through this path because their kind is ServiceExport.
        optimized.params.clear();
    }

    let (machine_code, symbolic_calls) = if returns_boolean_parameter {
        (lower_native_bool_argument_return(target)?, Vec::new())
    } else {
        match optimized.body.as_slice() {
            [Statement::Return(Expr::Bool(value))] => {
                (lower_native_bool_return(*value, target)?, Vec::new())
            }
            [Statement::Return(Expr::Call(callee, args))] => {
                let Expr::Ident(name) = callee.as_ref() else {
                    return Ok(fallback(
                        "native Service call target must be a statically named local callable",
                    ));
                };
                let Some(target_symbol) = callable_symbols.get(name) else {
                    return Ok(fallback(format!(
                        "native Service call target {name:?} is not in the resolved callable namespace"
                    )));
                };
                if !symbol.required_symbols.contains(target_symbol) {
                    return Ok(fallback(format!(
                        "native Service call target {name:?} is not in the linked dependency set"
                    )));
                }
                let expected_arity = callable_arities.get(name).copied().unwrap_or(0);
                if args.len() != expected_arity {
                    return Ok(fallback(format!(
                        "native Service call target {name:?} expects {expected_arity} arguments, observed {}",
                        args.len()
                    )));
                }
                let boolean_argument = match args.as_slice() {
                    [] => None,
                    [Expr::Bool(value)] if expected_arity == 1 => Some(*value),
                    _ => {
                        return Ok(fallback(
                            "native Service calls currently marshal one Boolean literal argument only",
                        ))
                    }
                };
                let (code, offset) = emit_linked_call(target, boolean_argument)?;
                (
                    code,
                    vec![NativeSymbolicCall {
                        offset,
                        target_symbol: target_symbol.clone(),
                        addend: 0,
                    }],
                )
            }
            _ => {
                return Ok(fallback(
                    "callable is outside the constant-Boolean or statically linked Boolean-call subset after optimization",
                ))
            }
        }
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

/// Lifecycle adapter for hooks whose optional context parameter is provably
/// unused. Used context values remain evaluator-backed.
pub fn lower_linked_rel_lifecycle_function_with_symbols(
    symbol: &LinkedRelSymbolSpec,
    function: &FunctionDef,
    target: &OidTarget,
    callable_symbols: &BTreeMap<String, String>,
) -> Result<NativeRelLowering, OidError> {
    lower_linked_rel_lifecycle_function_with_signatures(
        symbol,
        function,
        target,
        callable_symbols,
        &BTreeMap::new(),
    )
}

pub fn lower_linked_rel_lifecycle_function_with_signatures(
    symbol: &LinkedRelSymbolSpec,
    function: &FunctionDef,
    target: &OidTarget,
    callable_symbols: &BTreeMap<String, String>,
    callable_arities: &BTreeMap<String, usize>,
) -> Result<NativeRelLowering, OidError> {
    if function.params.is_empty() {
        return lower_linked_rel_function_with_signatures(
            symbol,
            function,
            target,
            callable_symbols,
            callable_arities,
        );
    }
    if function.params.len() != 1 {
        return Ok(fallback(
            "lifecycle hooks may declare at most one context parameter",
        ));
    }
    if statements_reference_identifier(&function.body, &function.params[0]) {
        return Ok(fallback(format!(
            "lifecycle context parameter {:?} is used; native context marshalling is not implemented",
            function.params[0]
        )));
    }
    let mut parameter_free = function.clone();
    parameter_free.params.clear();
    lower_linked_rel_function_with_signatures(
        symbol,
        &parameter_free,
        target,
        callable_symbols,
        callable_arities,
    )
}

fn emit_linked_call(
    target: &OidTarget,
    boolean_argument: Option<bool>,
) -> Result<(Vec<u8>, u32), OidError> {
    let mut code = Vec::new();
    match (target.arch.as_str(), target.abi.as_str()) {
        ("x86_64", "msvc" | "gnu" | "musl" | "native") => {
            if target.abi == "native" && target.os != "macos" {
                return Err(OidError::UnsupportedTarget(target.label()));
            }
            let windows_abi = target.os == "windows" || target.abi == "msvc";
            if let Some(value) = boolean_argument {
                code.push(if windows_abi { 0xB9 } else { 0xBF });
                code.extend_from_slice(&(if value { 1u32 } else { 0u32 }).to_le_bytes());
            }
            if windows_abi {
                code.extend_from_slice(&[0x48, 0x83, 0xEC, 0x28]);
            } else {
                code.extend_from_slice(&[0x48, 0x83, 0xEC, 0x08]);
            }
            code.push(0xE8);
            let offset = code.len() as u32;
            code.extend_from_slice(&[0, 0, 0, 0]);
            if windows_abi {
                code.extend_from_slice(&[0x48, 0x83, 0xC4, 0x28]);
            } else {
                code.extend_from_slice(&[0x48, 0x83, 0xC4, 0x08]);
            }
            code.push(0xC3);
            Ok((code, offset))
        }
        ("aarch64", "gnu" | "musl" | "native") if target.os != "windows" => {
            let mut instructions = vec![0xA9BF_7BFDu32]; // stp x29, x30, [sp, #-16]!
            if let Some(value) = boolean_argument {
                instructions.push(if value {
                    0xD280_0020 // mov x0, #1
                } else {
                    0xD280_0000 // mov x0, #0
                });
            }
            let offset = (instructions.len() * 4) as u32;
            instructions.push(0x9400_0000); // bl <pinned OID>
            instructions.push(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
            instructions.push(0xD65F_03C0); // ret
            for instruction in instructions {
                code.extend_from_slice(&instruction.to_le_bytes());
            }
            Ok((code, offset))
        }
        _ => Err(OidError::UnsupportedTarget(target.label())),
    }
}

fn statements_reference_identifier(statements: &[Statement], name: &str) -> bool {
    statements.iter().any(|statement| match statement {
        Statement::Const { value, .. } | Statement::Return(value) | Statement::Expr(value) => {
            expression_references_identifier(value, name)
        }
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
    fn public_service_export_can_return_one_boolean_argument() {
        let target = OidTarget::current();
        let export = symbol(LinkedRelKind::ServiceExport);
        let function = FunctionDef {
            name: "is_enabled".into(),
            params: vec!["enabled".into()],
            body: vec![Statement::Return(Expr::Ident("enabled".into()))],
        };
        let lowering = lower_linked_rel_function_with_signatures(
            &export,
            &function,
            &target,
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        let NativeRelLowering::Native(fragment) = lowering else {
            panic!("Boolean Service export argument should lower natively");
        };
        match target.arch.as_str() {
            "x86_64" if target.os == "windows" => {
                assert_eq!(fragment.machine_code, vec![0x89, 0xC8, 0xC3]);
            }
            "x86_64" => assert_eq!(fragment.machine_code, vec![0x89, 0xF8, 0xC3]),
            "aarch64" => {
                assert_eq!(fragment.machine_code, 0xD65F_03C0u32.to_le_bytes());
            }
            other => panic!("unexpected test architecture {other}"),
        }
    }

    #[test]
    fn private_boolean_helper_returns_its_boolean_argument() {
        let target = OidTarget::current();
        let helper = LinkedRelSymbolSpec {
            canonical_id: "service_demo_function_helper".into(),
            kind: LinkedRelKind::Function,
            source_sha256: "a".repeat(64),
            required_symbols: BTreeSet::new(),
            capabilities: BTreeSet::new(),
        };
        let function = FunctionDef {
            name: "helper".into(),
            params: vec!["enabled".into()],
            body: vec![Statement::Return(Expr::Ident("enabled".into()))],
        };
        let lowered = lower_linked_rel_function_with_signatures(
            &helper,
            &function,
            &target,
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        let NativeRelLowering::Native(fragment) = lowered else {
            panic!("private Boolean identity helper should lower natively");
        };
        match target.arch.as_str() {
            "x86_64" if target.os == "windows" => {
                assert_eq!(fragment.machine_code, vec![0x89, 0xC8, 0xC3]);
            }
            "x86_64" => assert_eq!(fragment.machine_code, vec![0x89, 0xF8, 0xC3]),
            "aarch64" => {
                assert_eq!(fragment.machine_code, 0xD65F_03C0u32.to_le_bytes());
            }
            other => panic!("unexpected native target {other}"),
        }
        assert!(fragment.symbolic_calls.is_empty());
    }

    #[test]
    fn linked_call_marshals_a_boolean_literal_to_private_helper() {
        let target = OidTarget::current();
        let helper_id = "service_demo_function_helper";
        let caller = LinkedRelSymbolSpec {
            canonical_id: "service_demo_run".into(),
            kind: LinkedRelKind::ServiceExport,
            source_sha256: "a".repeat(64),
            required_symbols: BTreeSet::from([helper_id.into()]),
            capabilities: BTreeSet::new(),
        };
        let function = FunctionDef {
            name: "run".into(),
            params: Vec::new(),
            body: vec![Statement::Return(Expr::Call(
                Box::new(Expr::Ident("helper".into())),
                vec![Expr::Bool(true)],
            ))],
        };
        let symbols = BTreeMap::from([("helper".into(), helper_id.into())]);
        let arities = BTreeMap::from([("helper".into(), 1usize)]);
        let lowered = lower_linked_rel_function_with_signatures(
            &caller, &function, &target, &symbols, &arities,
        )
        .unwrap();
        let NativeRelLowering::Native(fragment) = lowered else {
            panic!("verified Boolean helper call should lower natively");
        };
        assert_eq!(fragment.symbolic_calls[0].target_symbol, helper_id);
        match target.arch.as_str() {
            "x86_64" => {
                assert_eq!(fragment.symbolic_calls[0].offset, 10);
                assert_eq!(
                    fragment.machine_code[0],
                    if target.os == "windows" || target.abi == "msvc" {
                        0xB9
                    } else {
                        0xBF
                    }
                );
                assert_eq!(&fragment.machine_code[1..5], &[1, 0, 0, 0]);
            }
            "aarch64" => {
                assert_eq!(fragment.symbolic_calls[0].offset, 8);
                assert_eq!(
                    u32::from_le_bytes(fragment.machine_code[4..8].try_into().unwrap()),
                    0xD280_0020
                );
            }
            other => panic!("unexpected native target {other}"),
        }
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
            .contains("parameter"));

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
        if target.arch != "x86_64"
            || !matches!(target.abi.as_str(), "msvc" | "gnu" | "musl" | "native")
        {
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
