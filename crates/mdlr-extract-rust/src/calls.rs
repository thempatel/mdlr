use ra_ap_hir::{ModuleDef, PathResolution, Semantics, SemanticsScope};
use ra_ap_ide_db::RootDatabase;
use ra_ap_syntax::ast;
use ra_ap_syntax::{AstNode, SyntaxNode};

use crate::path_util::call_target_path;

/// Extract all call targets from a function/method body.
///
/// Uses `Semantics` to resolve calls to their fully-qualified paths.
/// This is the primary advantage over tree-sitter: trait method calls are resolved
/// to their concrete implementations.
///
/// Returns `(calls, partial)` where `partial` is true if semantic analysis
/// was not available and call resolution could not be performed.
pub fn extract_calls(
    sema: &Semantics<'_, RootDatabase>,
    db: &RootDatabase,
    body: &ast::BlockExpr,
) -> (Vec<String>, bool) {
    let mut calls = Vec::new();
    collect_calls(sema, db, body.syntax(), 0, &mut calls);
    (calls, false)
}

/// Nested macro expansions deeper than this are not searched for calls.
const MAX_MACRO_DEPTH: usize = 8;

/// Add the resolved target of every call under `root` to `calls`. A function
/// used as a value (passed, stored in a table) counts as a call, since it is
/// called wherever the value ends up. Macro calls are expanded and searched
/// too: the arguments of `format!`, `println!`, `vec!` and the like are token
/// trees, so their calls only exist as syntax in the expansion.
fn collect_calls(
    sema: &Semantics<'_, RootDatabase>,
    db: &RootDatabase,
    root: &SyntaxNode,
    macro_depth: usize,
    calls: &mut Vec<String>,
) {
    for node in root.descendants() {
        let def = if let Some(method_call) =
            ast::MethodCallExpr::cast(node.clone())
        {
            sema.resolve_method_call(&method_call).map(ModuleDef::from)
        } else if let Some(path_expr) = ast::PathExpr::cast(node.clone()) {
            resolve_path_expr(sema, &path_expr)
        } else if let Some(macro_call) = ast::MacroCall::cast(node.clone()) {
            if macro_depth < MAX_MACRO_DEPTH {
                match sema.expand_macro_call(&macro_call) {
                    Some(expansion) => collect_calls(
                        sema,
                        db,
                        &expansion.value,
                        macro_depth + 1,
                        calls,
                    ),
                    // Inside an expansion the scope belongs to a macro file,
                    // and resolving a separately parsed path there reads the
                    // expansion's span map with offsets from the wrong tree,
                    // which can panic. Only fall back in real source files.
                    None if macro_depth == 0 => {
                        if let Some(scope) = sema.scope(macro_call.syntax()) {
                            collect_unexpanded_macro_calls(
                                db,
                                &scope,
                                &macro_call,
                                0,
                                calls,
                            );
                        }
                    }
                    None => {}
                }
            }
            None
        } else {
            None
        };
        if let Some(def) = def {
            push_call(db, def, calls);
        }
    }
}

fn push_call(db: &RootDatabase, def: ModuleDef, calls: &mut Vec<String>) {
    let path = call_target_path(db, def);
    if !calls.contains(&path) {
        calls.push(path);
    }
}

/// Resolve a path expression to a call target. As the callee of a call it
/// may be any definition (a function, or a tuple struct or variant
/// constructor); anywhere else only a function counts.
fn resolve_path_expr(
    sema: &Semantics<'_, RootDatabase>,
    path_expr: &ast::PathExpr,
) -> Option<ModuleDef> {
    let PathResolution::Def(def) = sema.resolve_path(&path_expr.path()?)?
    else {
        return None;
    };
    let is_callee = path_expr
        .syntax()
        .parent()
        .and_then(ast::CallExpr::cast)
        .and_then(|call| call.expr())
        .is_some_and(|callee| callee.syntax() == path_expr.syntax());
    (is_callee || matches!(def, ModuleDef::Function(_))).then_some(def)
}

/// Find calls in a macro call that can't be expanded, such as `println!` or
/// `format!` when the standard library isn't loaded. The arguments are parsed
/// as expressions and their paths resolved as if written at the macro call.
/// This finds free functions only: method calls and `Type::f()` need type
/// information that resolving a path by name doesn't give.
fn collect_unexpanded_macro_calls(
    db: &RootDatabase,
    scope: &SemanticsScope<'_>,
    macro_call: &ast::MacroCall,
    depth: usize,
    calls: &mut Vec<String>,
) {
    let Some(args) = parse_macro_args(db, scope, macro_call) else {
        return;
    };
    for node in args.descendants() {
        if let Some(path_expr) = ast::PathExpr::cast(node.clone()) {
            let resolved = path_expr
                .path()
                .and_then(|path| scope.speculative_resolve(&path));
            if let Some(PathResolution::Def(def @ ModuleDef::Function(_))) =
                resolved
            {
                push_call(db, def, calls);
            }
        } else if let Some(inner) = ast::MacroCall::cast(node) {
            if depth + 1 < MAX_MACRO_DEPTH {
                collect_unexpanded_macro_calls(
                    db,
                    scope,
                    &inner,
                    depth + 1,
                    calls,
                );
            }
        }
    }
}

/// Parse a macro call's arguments as one expression: `m!(a, b)` as the tuple
/// `(a, b)`, and `m![x; n]` as an array, so `vec![f(); n]` parses too. Parse
/// errors are kept in the tree rather than failing, so the well-formed
/// arguments are still found.
fn parse_macro_args(
    db: &RootDatabase,
    scope: &SemanticsScope<'_>,
    macro_call: &ast::MacroCall,
) -> Option<SyntaxNode> {
    let text = macro_call.token_tree()?.syntax().text().to_string();
    let inner = text.get(1..text.len().checked_sub(1)?)?;
    let wrapped = if text.starts_with('[') {
        format!("[{inner}]")
    } else {
        format!("({inner})")
    };
    let edition = scope.krate().edition(db);
    Some(ast::Expr::parse(&wrapped, edition).syntax_node())
}
