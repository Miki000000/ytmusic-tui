use std::collections::BTreeSet;

use ra_ap_syntax::ast::{self, AstNode as _, HasArgList as _, HasName as _};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

use super::Cx;
use super::macros::{self, Body};
use super::paths::{Uses, segments};
use super::project::Project;

const RULE: &str = "ui-state-write";
const MUTABLE_FIELDS: [&str; 3] = ["list", "scroll", "cover"];
const PROJECTORS: [&str; 7] = [
    "as_mut",
    "as_deref_mut",
    "iter_mut",
    "get_mut",
    "first_mut",
    "last_mut",
    "values_mut",
];
/// Behind `&mut`, a by-value `self` call only compiles for `Copy`, so these never write.
const STD_READS: &[&str] = &[
    "as_deref",
    "as_ref",
    "as_slice",
    "as_str",
    "chars",
    "clone",
    "cloned",
    "contains",
    "copied",
    "first",
    "get",
    "is_empty",
    "is_none",
    "is_some",
    "is_some_and",
    "is_none_or",
    "iter",
    "last",
    "len",
    "map_or",
    "map_or_else",
    "to_owned",
    "to_string",
    "trim",
    "lines",
    "elapsed",
    "eq",
    "starts_with",
    "ends_with",
    "unwrap_or",
    "unwrap_or_default",
    "as_secs",
    "as_secs_f64",
    "as_millis",
    "keys",
    "values",
    "saturating_sub",
    "min",
    "max",
    "selected",
    "offset",
    "split",
    "char_indices",
    "is_ascii",
    "chunks",
    "windows",
    "position",
    "zip",
];

struct Ctx<'p> {
    reads: BTreeSet<&'p str>,
    local_fns: BTreeSet<String>,
    local_mods: BTreeSet<String>,
    uses: &'p Uses,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Source,
    /// Macro arguments (`format!("{}", state.x)`) take references implicitly.
    MacroArgs,
}

#[derive(Clone, Copy)]
struct Pass<'p> {
    map: &'p dyn Fn(usize) -> usize,
    origin: Origin,
    anchor: Option<&'p SyntaxNode>,
}

pub fn check(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses, project: &Project) {
    let ctx = Ctx {
        reads: STD_READS
            .iter()
            .copied()
            .chain(project.read_methods.iter().map(String::as_str))
            .collect(),
        local_fns: names(root.descendants().filter_map(ast::Fn::cast)),
        local_mods: names(root.descendants().filter_map(ast::Module::cast)),
        uses,
    };
    params(cx, root, uses);
    let pass = Pass {
        map: &|offset| offset,
        origin: Origin::Source,
        anchor: None,
    };
    visit(cx, root, pass, &ctx);
}

fn names<N: ast::HasName>(items: impl Iterator<Item = N>) -> BTreeSet<String> {
    items
        .filter_map(|item| item.name())
        .map(|name| name.text().to_owned())
        .collect()
}

fn is_named_state(pat: Option<ast::Pat>) -> bool {
    matches!(pat, Some(ast::Pat::IdentPat(ident))
        if ident.name().is_some_and(|name| name.text() == "state"))
}

/// Mutations are tracked through the name `state`, so a `&mut State` must not hide behind another.
fn params(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    for param in root.descendants().filter_map(ast::Param::cast) {
        let Some(ast::Type::RefType(reference)) = param.ty() else {
            continue;
        };
        let Some(ast::Type::PathType(target)) = reference.ty() else {
            continue;
        };
        let is_state = target
            .path()
            .and_then(|path| uses.resolve(&path))
            .is_some_and(|full| full == ["crate", "state", "State"]);
        if reference.mut_token().is_some() && is_state && !is_named_state(param.pat()) {
            cx.at(
                param.syntax().text_range().start().into(),
                RULE,
                "name a `&mut State` parameter `state` so its writes stay checkable".into(),
            );
        }
    }
}

fn visit(cx: &mut Cx<'_>, tree: &SyntaxNode, pass: Pass<'_>, ctx: &Ctx<'_>) {
    for node in tree.descendants() {
        if let Some(mac) = ast::MacroCall::cast(node.clone())
            && let Body::Parsed(expansion) = macros::expand(&mac, pass.anchor)
        {
            let inner = |offset| (pass.map)(expansion.map(offset));
            let nested = Pass {
                map: &inner,
                origin: Origin::MacroArgs,
                anchor: Some(&expansion.anchor),
            };
            visit(cx, &expansion.root, nested, ctx);
            continue;
        }
        if state_is_shared(&node) {
            continue;
        }
        if let Some((offset, msg)) = violation(&node, pass, ctx) {
            cx.at((pass.map)(offset), RULE, msg);
        }
    }
}

fn violation(node: &SyntaxNode, pass: Pass<'_>, ctx: &Ctx<'_>) -> Option<(usize, String)> {
    let at = node.text_range().start().into();
    if let Some(assign) = ast::BinExpr::cast(node.clone())
        && matches!(assign.op_kind(), Some(ast::BinaryOp::Assignment { .. }))
    {
        let chain = place(&assign.lhs()?, "state").filter(|chain| !allowed(chain))?;
        return Some((at, format!("ui assigns to `{}`", show(&chain))));
    }
    if let Some(borrow) = ast::RefExpr::cast(node.clone())
        && borrow.mut_token().is_some()
    {
        let chain = place(&borrow.expr()?, "state").filter(|chain| !allowed(chain))?;
        return Some((at, format!("ui borrows `{}` mutably", show(&chain))));
    }
    if let Some(method) = ast::MethodCallExpr::cast(node.clone()) {
        let chain = place(&method.receiver()?, "state").filter(|chain| !allowed(chain))?;
        let name_ref = method.name_ref()?;
        let name = name_ref.text().to_owned();
        let reads = ctx.reads.contains(name.as_str()) || projects_allowed(&method, &name);
        let name_at = name_ref.syntax().text_range().start().into();
        return (!reads).then(|| {
            (
                name_at,
                format!("`.{name}()` on `{}` may mutate it", show(&chain)),
            )
        });
    }
    let path_expr = ast::PathExpr::cast(node.clone())?;
    let is_state = path_expr.path()?.as_single_name_ref()?.text() == "state";
    (is_state && escapes(&path_expr, pass, ctx)).then(|| {
        (
            at,
            "`state` escapes; pass it only to ui functions or project a field".to_owned(),
        )
    })
}

/// The compiler already forbids writes through `&State`, so those bodies need no check.
fn state_is_shared(node: &SyntaxNode) -> bool {
    let Some(function) = node.ancestors().find_map(ast::Fn::cast) else {
        return false;
    };
    function
        .param_list()
        .into_iter()
        .flat_map(|list| list.params())
        .any(|param| {
            let shared = matches!(param.ty(), Some(ast::Type::RefType(reference)) if reference.mut_token().is_none());
            is_named_state(param.pat()) && shared
        })
}

fn show(chain: &[String]) -> String {
    std::iter::once("state")
        .chain(chain.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(".")
}

fn allowed(chain: &[String]) -> bool {
    chain
        .iter()
        .any(|field| MUTABLE_FIELDS.contains(&field.as_str()))
}

fn place(expr: &ast::Expr, root: &str) -> Option<Vec<String>> {
    if let ast::Expr::PathExpr(path_expr) = expr {
        return (path_expr.path()?.as_single_name_ref()?.text() == root).then(Vec::new);
    }
    if let ast::Expr::FieldExpr(field) = expr {
        let mut chain = place(&field.expr()?, root)?;
        chain.push(field.name_ref()?.text().to_owned());
        return Some(chain);
    }
    if let ast::Expr::IndexExpr(index) = expr {
        let mut chain = place(&index.base()?, root)?;
        chain.push("[]".to_owned());
        return Some(chain);
    }
    if let ast::Expr::ParenExpr(paren) = expr {
        return place(&paren.expr()?, root);
    }
    if let ast::Expr::PrefixExpr(prefix) = expr
        && prefix.op_kind() == Some(ast::UnaryOp::Deref)
    {
        return place(&prefix.expr()?, root);
    }
    None
}

fn projects_allowed(call: &ast::MethodCallExpr, name: &str) -> bool {
    let Some(outer) = call.syntax().parent().and_then(ast::MethodCallExpr::cast) else {
        return false;
    };
    let receiver_is_call = outer
        .receiver()
        .is_some_and(|receiver| receiver.syntax() == call.syntax());
    let maps = outer
        .name_ref()
        .is_some_and(|outer_name| outer_name.text() == "map");
    let Some(ast::Expr::ClosureExpr(closure)) =
        outer.arg_list().and_then(|args| args.args().next())
    else {
        return false;
    };
    let params: Vec<ast::Param> = closure
        .param_list()
        .into_iter()
        .flat_map(|list| list.params())
        .collect();
    let Some(Some(ast::Pat::IdentPat(param))) = params.first().map(ast::Param::pat) else {
        return false;
    };
    let Some(param) = param.name().map(|param_name| param_name.text().to_owned()) else {
        return false;
    };
    let Some(ast::Expr::RefExpr(body)) = closure.body() else {
        return false;
    };
    let narrowed = body.mut_token().is_some()
        && body
            .expr()
            .and_then(|target| place(&target, &param))
            .is_some_and(|chain| allowed(&chain));
    PROJECTORS.contains(&name) && receiver_is_call && maps && params.len() == 1 && narrowed
}

fn escapes(state: &ast::PathExpr, pass: Pass<'_>, ctx: &Ctx<'_>) -> bool {
    let mut node = state.syntax().clone();
    while let Some(parent) = node.parent() {
        let deref = ast::PrefixExpr::cast(parent.clone())
            .is_some_and(|prefix| prefix.op_kind() == Some(ast::UnaryOp::Deref));
        if parent.kind() == SyntaxKind::PAREN_EXPR || deref {
            node = parent;
            continue;
        }
        let kind = parent.kind();
        if matches!(
            kind,
            SyntaxKind::FIELD_EXPR | SyntaxKind::METHOD_CALL_EXPR | SyntaxKind::INDEX_EXPR
        ) {
            return parent.first_child() != Some(node);
        }
        if kind == SyntaxKind::ARG_LIST {
            return !ui_callee(&parent, pass, ctx);
        }
        let in_macro_args = pass.origin == Origin::MacroArgs && kind == SyntaxKind::ARRAY_EXPR;
        return !(kind == SyntaxKind::REF_EXPR || in_macro_args);
    }
    true
}

fn ui_callee(args: &SyntaxNode, pass: Pass<'_>, ctx: &Ctx<'_>) -> bool {
    let Some(ast::Expr::PathExpr(callee)) = args
        .parent()
        .and_then(ast::CallExpr::cast)
        .and_then(|call| call.expr())
    else {
        return false;
    };
    let Some(path) = callee.path() else {
        return false;
    };
    let segs = segments(&path).unwrap_or_default();
    match segs.as_slice() {
        [single] => ctx.local_fns.contains(single),
        [first, ..] if first == "self" || first == "super" || ctx.local_mods.contains(first) => {
            true
        }
        _ => ctx
            .uses
            .resolve_at(&path, pass.anchor)
            .is_some_and(|full| full.starts_with(&["crate".to_owned(), "ui".to_owned()])),
    }
}
