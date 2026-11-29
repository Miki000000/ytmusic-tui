//! Rules that hold for any Rust project: error types and glob imports.

use ra_ap_syntax::SyntaxNode;
use ra_ap_syntax::ast::{self, AstNode as _, HasArgList as _, HasGenericArgs as _, HasName as _};

use super::Cx;
use super::attrs;
use super::paths::Uses;

pub fn check(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    error_types(cx, root, uses);
    unresolved_globs(cx, uses);
}

fn start(node: &SyntaxNode) -> usize {
    node.text_range().start().into()
}

pub fn joined(full: &[String]) -> Vec<&str> {
    full.iter().map(String::as_str).collect()
}

fn unresolved_globs(cx: &mut Cx<'_>, uses: &Uses) {
    for (offset, module) in uses.opaque_globs() {
        cx.at(
            offset.into(),
            "unresolved-glob",
            format!("cannot resolve glob import `{module}::*`, and it hides blocking std calls from this linter; import the names you use"),
        );
    }
}

fn error_types(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    for ty in root.descendants().filter_map(ast::PathType::cast) {
        let Some(path) = ty.path() else { continue };
        let full = uses.resolve(&path).unwrap_or_default();
        let is_box = matches!(
            joined(&full).as_slice(),
            ["Box"] | ["std" | "alloc", "boxed", "Box"]
        );
        if is_box && boxes_std_error(&path, uses) {
            cx.at(
                start(ty.syntax()),
                "forbidden-error-types",
                "`Box<dyn Error>` loses the error's type and context; use `color_eyre::Report`"
                    .into(),
            );
        }
        let is_result = matches!(
            joined(&full).as_slice(),
            ["Result"] | ["std" | "core", "result", "Result"]
        );
        let error = type_args(&path).into_iter().nth(1);
        if is_result
            && let Some(error) = error
            && is_text_error(&error, uses)
        {
            cx.at(
                start(error.syntax()),
                "forbidden-error-types",
                format!(
                    "`Result<_, {}>` carries only a message, so callers cannot match on it or see its source; use `color_eyre::Report` or a typed error",
                    error.syntax().text()
                ),
            );
        }
    }
    for call in root.descendants().filter_map(ast::MethodCallExpr::cast) {
        let Some(name) = call.name_ref().filter(|name| name.text() == "map_err") else {
            continue;
        };
        let closure = call.arg_list().and_then(|args| args.args().next());
        if let Some(ast::Expr::ClosureExpr(closure)) = closure
            && stringifies_param(&closure)
        {
            cx.at(
                start(name.syntax()),
                "forbidden-error-types",
                "`map_err` flattens the error into a string, dropping its source chain; keep the error and add context with `.wrap_err(..)` or `.wrap_err_with(|| ..)`".into(),
            );
        }
    }
}

fn type_args(path: &ast::Path) -> Vec<ast::Type> {
    path.segment()
        .and_then(|segment| segment.generic_arg_list())
        .into_iter()
        .flat_map(|list| list.generic_args())
        .filter_map(|arg| match arg {
            ast::GenericArg::TypeArg(type_arg) => type_arg.ty(),
            ast::GenericArg::AssocTypeArg(_)
            | ast::GenericArg::ConstArg(_)
            | ast::GenericArg::LifetimeArg(_) => None,
        })
        .collect()
}

fn is_str(ty: &ast::Type) -> bool {
    matches!(ty, ast::Type::PathType(path) if path.syntax().text() == "str")
}

/// `String`, `&str`, `Box<str>`, `Arc<str>`, `Cow<str>`: errors that are only a message.
fn is_text_error(ty: &ast::Type, uses: &Uses) -> bool {
    if let ast::Type::RefType(reference) = ty {
        return reference.ty().is_some_and(|inner| is_str(&inner));
    }
    let Some(path) = ast::PathType::cast(ty.syntax().clone()).and_then(|path_ty| path_ty.path())
    else {
        return false;
    };
    let full = uses.resolve(&path).unwrap_or_default();
    match joined(&full).as_slice() {
        ["String"] | ["std" | "alloc", "string", "String"] => true,
        ["Box" | "Arc" | "Cow"]
        | [
            "std" | "alloc",
            "boxed" | "sync" | "borrow",
            "Box" | "Arc" | "Cow",
        ] => type_args(&path).iter().any(is_str),
        _ => false,
    }
}

fn has_run(tokens: &[String], run: &[&str]) -> bool {
    tokens
        .windows(run.len())
        .any(|window| window.iter().zip(run).all(|(token, want)| token == want))
}

/// `|e| e.to_string()`, or any macro in the body that formats `e` into its literal:
/// `format!("{e}")`, `eyre!("{}", e)`, `anyhow!("x {cause}", cause = e)`.
fn stringifies_param(closure: &ast::ClosureExpr) -> bool {
    let param = closure
        .param_list()
        .and_then(|params| params.params().next())
        .and_then(|param| param.pat());
    let (Some(ast::Pat::IdentPat(param)), Some(body)) = (param, closure.body()) else {
        return false;
    };
    let Some(name) = param.name().map(|name| name.text().to_owned()) else {
        return false;
    };
    has_run(
        &attrs::tokens(body.syntax()),
        &[&name, ".", "to_string", "(", ")"],
    ) || body
        .syntax()
        .descendants()
        .filter_map(ast::MacroCall::cast)
        .any(|mac| formats_param(&mac, &name))
}

/// A format literal that names `name` inline, or a `{..}` literal with `name` as a bare argument.
fn formats_param(mac: &ast::MacroCall, name: &str) -> bool {
    let Some(tree) = mac.token_tree() else {
        return false;
    };
    let tokens = attrs::tokens(tree.syntax());
    let literals = || tokens.iter().filter(|tok| tok.contains('"'));
    let (inline, with_spec) = (format!("{{{name}}}"), format!("{{{name}:"));
    let captured = literals().any(|lit| lit.contains(&inline) || lit.contains(&with_spec));
    let bare_arg = tokens.iter().enumerate().any(|(index, tok)| {
        let before = index.checked_sub(1).and_then(|prev| tokens.get(prev));
        let after = tokens.get(index + 1);
        tok == name
            && before.is_some_and(|prev| prev == "," || prev == "=")
            && after.is_some_and(|next| matches!(next.as_str(), "," | ")" | "]" | "}"))
    });
    captured || (bare_arg && literals().any(|lit| lit.contains('{')))
}

fn boxes_std_error(path: &ast::Path, uses: &Uses) -> bool {
    let bounds = path
        .segment()
        .and_then(|segment| segment.generic_arg_list())
        .and_then(|list| list.generic_args().next())
        .and_then(|arg| match arg {
            ast::GenericArg::TypeArg(type_arg) => type_arg.ty(),
            ast::GenericArg::AssocTypeArg(_)
            | ast::GenericArg::ConstArg(_)
            | ast::GenericArg::LifetimeArg(_) => None,
        })
        .and_then(|ty| {
            let ast::Type::DynTraitType(dyn_trait) = ty else {
                return None;
            };
            dyn_trait.type_bound_list()
        });
    bounds
        .into_iter()
        .flat_map(|list| list.bounds())
        .any(|bound| {
            let Some(ast::Type::PathType(bound_ty)) = bound.ty() else {
                return false;
            };
            bound_ty
                .path()
                .and_then(|bound_path| uses.resolve(&bound_path))
                .is_some_and(|full| {
                    matches!(joined(&full).as_slice(), ["std" | "core", "error", "Error"])
                })
        })
}
