//! Rules about `Result`s that vanish: dropped on purpose, or matched and ignored.

use ra_ap_syntax::SyntaxNode;
use ra_ap_syntax::ast::{self, AstNode as _, HasArgList as _, HasName as _};

use super::Cx;
use super::attrs;
use super::flow;
use super::paths::{Uses, segments};
use super::project::{CrateFacts, FileFacts};

const DROP_RULE: &str = "drop-call-result";
const SWALLOW_RULE: &str = "swallowed-error";
const DEFAULT_RULE: &str = "result-to-default";
/// Methods that turn a `Result` into a plain value, dropping the error on the way.
const DEFAULTING: [&str; 4] = ["ok", "unwrap_or_default", "unwrap_or", "unwrap_or_else"];
/// Methods that reshape a `Result` and keep it one, so the call before them is still the source.
const PASSTHROUGH: [&str; 5] = ["map", "map_err", "and_then", "inspect", "inspect_err"];
/// Std-library prefixes whose functions all return `io::Result`.
const IO_MODULES: [&[&str]; 3] = [&["std", "fs"], &["std", "io"], &["tokio", "fs"]];
/// Builders whose chain ends in a `Result`: `spawn` and `build`.
const FALLIBLE_BUILDERS: [&[&str]; 3] = [
    &["std", "thread", "Builder", "new"],
    &["reqwest", "Client", "builder"],
    &["reqwest", "ClientBuilder", "new"],
];
/// Names that return a `Result` wherever they come from, so a same-named method of this crate
/// with the same arity cannot excuse them: the collision is exactly what this list is for.
const FALLIBLE: [&str; 14] = [
    "send",
    "try_send",
    "send_timeout",
    "recv",
    "try_recv",
    "recv_timeout",
    "write",
    "write_all",
    "write_fmt",
    "write_str",
    "flush",
    "sync_all",
    "sync_data",
    "set_len",
];
/// External calls whose value is not a `Result`, or is one nobody needs, so dropping it is fine.
const INFALLIBLE: [&str; 12] = [
    "remove",
    "insert",
    "take",
    "replace",
    "pop",
    "swap_remove",
    "spawn",
    "unwrap",
    "expect",
    "unwrap_or",
    "unwrap_or_else",
    "unwrap_or_default",
];

pub fn check(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses, file: &FileFacts<'_>) {
    swallowed_errors(cx, root);
    if let Some(facts) = file.facts {
        dropped_results(cx, root, uses, facts);
        results_to_default(cx, root, uses, facts);
    }
}

fn start(node: &SyntaxNode) -> usize {
    node.text_range().start().into()
}

/// `drop(x)` is judged by every criterion; `let _x = x` by the first two only, since a name
/// with an underscore is how RAII guards (`let _guard = span.enter()`) are written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    DropArg,
    UnderscoreLet,
}

fn dropped_results(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses, facts: &CrateFacts) {
    for call in root.descendants().filter_map(ast::CallExpr::cast) {
        let args: Vec<ast::Expr> = call
            .arg_list()
            .into_iter()
            .flat_map(|list| list.args())
            .collect();
        let [arg] = args.as_slice() else { continue };
        if !is_drop(&call, uses) {
            continue;
        }
        let value = peel(arg.clone());
        let judged = if let ast::Expr::PathExpr(path) = &value {
            only_read_here(path).then(|| flow::let_init(path)).flatten()
        } else {
            Some(value)
        };
        let name = judged.and_then(|expr| fallible_name(&expr, Position::DropArg, uses, facts));
        if let Some(name) = name {
            cx.at(
                start(call.syntax()),
                DROP_RULE,
                format!("`drop(..)` throws away the `Result` of `{name}`; propagate it with `?`, log it, or branch on `.is_err()`"),
            );
        }
    }
    for binding in root.descendants().filter_map(ast::LetStmt::cast) {
        let Some(ast::Pat::IdentPat(pat)) = binding.pat() else {
            continue;
        };
        let underscored = pat
            .name()
            .is_some_and(|name| name.text().len() > 1 && name.text().starts_with('_'));
        let name = binding
            .initializer()
            .and_then(|init| fallible_name(&init, Position::UnderscoreLet, uses, facts));
        if underscored && let Some(name) = name {
            cx.at(
                start(binding.syntax()),
                DROP_RULE,
                format!("`let _x = ..` throws away the `Result` of `{name}`; propagate it with `?`, log it, or branch on `.is_err()`"),
            );
        }
    }
}

fn is_drop(call: &ast::CallExpr, uses: &Uses) -> bool {
    call.expr()
        .and_then(|callee| uses.resolve_expr_at(&callee, None))
        .is_some_and(|full| {
            matches!(
                full.iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .as_slice(),
                ["drop"] | ["std", "mem", "drop"]
            )
        })
}

/// Without a `?`: strips the `.await`s and parentheses around a value.
fn peel(mut expr: ast::Expr) -> ast::Expr {
    loop {
        let inner = if let ast::Expr::AwaitExpr(awaited) = &expr {
            awaited.expr()
        } else if let ast::Expr::ParenExpr(paren) = &expr {
            paren.expr()
        } else {
            None
        };
        match inner {
            Some(inner) => expr = inner,
            None => return expr,
        }
    }
}

/// Whether `path` is the only read of its binding in the function, so what the binding holds
/// is dropped unseen.
fn only_read_here(path: &ast::PathExpr) -> bool {
    let Some(name) = path.path().and_then(|full| full.as_single_name_ref()) else {
        return false;
    };
    let Some(body) = path.syntax().ancestors().find_map(ast::Fn::cast) else {
        return false;
    };
    let reads = body
        .syntax()
        .descendants()
        .filter_map(ast::PathExpr::cast)
        .filter(|other| {
            other
                .path()
                .and_then(|full| full.as_single_name_ref())
                .is_some_and(|other_name| other_name.text() == name.text())
        })
        .count();
    reads == 1
}

fn arg_count(args: Option<ast::ArgList>) -> usize {
    args.map_or(0, |list| list.args().count())
}

/// The name of the call in `expr` if it is expected to return a `Result` that is being lost.
fn fallible_name(
    expr: &ast::Expr,
    position: Position,
    uses: &Uses,
    facts: &CrateFacts,
) -> Option<String> {
    let expr = peel(expr.clone());
    let (name, known) = if let ast::Expr::MethodCallExpr(call) = &expr {
        let name = call.name_ref()?.text().to_owned();
        if starts_in_thread_builder(&expr, uses) {
            return Some(name);
        }
        let arity = arg_count(call.arg_list());
        let known = facts.method_returns.get(&(name.clone(), arity)).copied();
        (name, known)
    } else if let ast::Expr::CallExpr(call) = &expr {
        let ast::Expr::PathExpr(callee) = call.expr()? else {
            return None;
        };
        let path = callee.path()?;
        let name = segments(&path)?.pop()?;
        let arity = arg_count(call.arg_list());
        let known = if facts.owns(&path, uses, None)? {
            Some(
                facts
                    .function_returns
                    .get(&(name.clone(), arity))
                    .copied()?,
            )
        } else {
            None
        };
        (name, known)
    } else {
        return None;
    };
    if FALLIBLE.contains(&name.as_str()) {
        return Some(name);
    }
    match known {
        Some(returns_result) => returns_result.then_some(name),
        None => {
            (position == Position::DropArg && !INFALLIBLE.contains(&name.as_str())).then_some(name)
        }
    }
}

/// `std::thread::Builder::new()…spawn(..)` returns an `io::Result` however it is spelled.
fn starts_in_thread_builder(expr: &ast::Expr, uses: &Uses) -> bool {
    chain_start(expr, uses).is_some_and(|full| full == ["std", "thread", "Builder", "new"])
}

/// The resolved path of the call a method chain starts with.
fn chain_start(expr: &ast::Expr, uses: &Uses) -> Option<Vec<String>> {
    flow::chain_of(expr.syntax())
        .root
        .and_then(|root| root.expr())
        .and_then(|callee| uses.resolve_expr_at(&callee, None))
}

fn results_to_default(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses, facts: &CrateFacts) {
    for call in root.descendants().filter_map(ast::MethodCallExpr::cast) {
        let Some(method) = call.name_ref() else {
            continue;
        };
        let propagated = call
            .syntax()
            .parent()
            .is_some_and(|parent| parent.kind() == ra_ap_syntax::SyntaxKind::TRY_EXPR);
        if !DEFAULTING.contains(&method.text()) || propagated || attrs::in_test(call.syntax()) {
            continue;
        }
        let Some(source) = call
            .receiver()
            .and_then(|receiver| fallible_source(&receiver, uses, facts))
        else {
            continue;
        };
        cx.at(
            start(method.syntax()),
            DEFAULT_RULE,
            format!("`{source}` fails into a default with no trace, so the cause is lost and the program carries on with wrong data; propagate with `?`, match the expected error (e.g. `NotFound`) and log or return the rest, or justify the fallback in a `lint-allow`"),
        );
    }
}

/// The name of the call that yields the `Result` a `.ok()`-like method is applied to.
fn fallible_source(receiver: &ast::Expr, uses: &Uses, facts: &CrateFacts) -> Option<String> {
    let mut expr = peel(receiver.clone());
    while let ast::Expr::MethodCallExpr(call) = &expr
        && PASSTHROUGH.contains(&call.name_ref()?.text())
    {
        expr = peel(call.receiver()?);
    }
    if let ast::Expr::MethodCallExpr(call) = &expr {
        let name = call.name_ref()?.text().to_owned();
        let arity = arg_count(call.arg_list());
        let builder = chain_start(&expr, uses)
            .is_some_and(|full| FALLIBLE_BUILDERS.contains(&full_refs(&full).as_slice()));
        let crate_result = facts.method_returns.get(&(name.clone(), arity)) == Some(&true);
        return (builder || FALLIBLE.contains(&name.as_str()) || crate_result).then_some(name);
    }
    let ast::Expr::CallExpr(call) = &expr else {
        return None;
    };
    let ast::Expr::PathExpr(callee) = call.expr()? else {
        return None;
    };
    let path = callee.path()?;
    let name = segments(&path)?.pop()?;
    let full = uses.resolve(&path)?;
    let refs = full_refs(&full);
    let io = IO_MODULES
        .iter()
        .any(|module| refs.len() > module.len() && refs.starts_with(module));
    let file = matches!(
        refs.as_slice(),
        [.., "File", "open" | "create" | "create_new"]
    );
    let crate_result = facts.owns(&path, uses, None)? && {
        let arity = arg_count(call.arg_list());
        facts.function_returns.get(&(name.clone(), arity)) == Some(&true)
    };
    (io || file || crate_result).then_some(name)
}

fn full_refs(full: &[String]) -> Vec<&str> {
    full.iter().map(String::as_str).collect()
}

#[derive(PartialEq, Eq)]
pub enum Trivial {
    Empty,
    Unit,
    Continue,
    Break,
    Return,
    Default,
}

const ARM_BODIES: [Trivial; 4] = [
    Trivial::Empty,
    Trivial::Unit,
    Trivial::Continue,
    Trivial::Default,
];
const LET_ELSE_BODIES: [Trivial; 4] = [
    Trivial::Continue,
    Trivial::Break,
    Trivial::Return,
    Trivial::Empty,
];
const IF_LET_BODIES: [Trivial; 3] = [Trivial::Empty, Trivial::Continue, Trivial::Return];

/// What a body does when it only discards: nothing, `continue`, `break`, a bare `return`, `()`
/// or `Default::default()`. A log macro makes a body a different shape, so it is never trivial.
pub fn trivial(expr: &ast::Expr) -> Option<Trivial> {
    if matches!(expr, ast::Expr::ContinueExpr(_)) {
        return Some(Trivial::Continue);
    }
    if let ast::Expr::BreakExpr(exit) = expr {
        return exit.expr().is_none().then_some(Trivial::Break);
    }
    if let ast::Expr::ReturnExpr(exit) = expr {
        return exit.expr().is_none().then_some(Trivial::Return);
    }
    if let ast::Expr::TupleExpr(tuple) = expr {
        return tuple.fields().next().is_none().then_some(Trivial::Unit);
    }
    if let ast::Expr::CallExpr(call) = expr {
        let defaulted = call.expr()?.syntax().text() == "Default::default";
        return defaulted.then_some(Trivial::Default);
    }
    let ast::Expr::BlockExpr(block) = expr else {
        return None;
    };
    let list = block.stmt_list()?;
    let mut stmts = list.statements();
    match (stmts.next(), stmts.next(), list.tail_expr()) {
        (None, _, None) => Some(Trivial::Empty),
        (None, _, Some(tail)) => trivial(&tail),
        (Some(ast::Stmt::ExprStmt(only)), None, None) => trivial(&only.expr()?),
        _ => None,
    }
}

/// `Err(_)`, `Err(_ignored)` or `Err(..)`: an error pattern that binds nothing. For `Ok` any
/// single field counts, since what matters there is the error that the `else` swallows.
fn ignores_error(pat: Option<&ast::Pat>, variant: &str) -> bool {
    let Some(ast::Pat::TupleStructPat(tuple)) = pat else {
        return false;
    };
    let named = tuple
        .path()
        .and_then(|path| path.as_single_name_ref())
        .is_some_and(|name| name.text() == variant);
    let discards = |field: &ast::Pat| {
        if let ast::Pat::IdentPat(ident) = field {
            return ident
                .name()
                .is_some_and(|name| name.text().starts_with('_'));
        }
        matches!(field, ast::Pat::WildcardPat(_) | ast::Pat::RestPat(_))
    };
    let mut fields = tuple.fields();
    match (fields.next(), fields.next()) {
        (Some(only), None) => named && (variant == "Ok" || discards(&only)),
        _ => false,
    }
}

fn swallowed_errors(cx: &mut Cx<'_>, root: &SyntaxNode) {
    const MSG: &str = "this discards the error, so the failure goes unnoticed and its diagnosis is lost; log it, propagate it with `?`, or say in a `lint-allow` why it cannot matter";
    for arm in root.descendants().filter_map(ast::MatchArm::cast) {
        let body = arm.expr().and_then(|body| trivial(&body));
        if ignores_error(arm.pat().as_ref(), "Err")
            && body.is_some_and(|kind| ARM_BODIES.contains(&kind))
        {
            cx.at(start(arm.syntax()), SWALLOW_RULE, MSG.into());
        }
    }
    for binding in root.descendants().filter_map(ast::LetStmt::cast) {
        let body = binding
            .let_else()
            .and_then(|branch| branch.block_expr())
            .and_then(|block| trivial(&ast::Expr::BlockExpr(block)));
        if ignores_error(binding.pat().as_ref(), "Ok")
            && body.is_some_and(|kind| LET_ELSE_BODIES.contains(&kind))
        {
            cx.at(start(binding.syntax()), SWALLOW_RULE, MSG.into());
        }
    }
    for branch in root.descendants().filter_map(ast::IfExpr::cast) {
        let Some(ast::Expr::LetExpr(test)) = branch.condition() else {
            continue;
        };
        let body = branch
            .then_branch()
            .and_then(|block| trivial(&ast::Expr::BlockExpr(block)));
        if ignores_error(test.pat().as_ref(), "Err")
            && body.is_some_and(|kind| IF_LET_BODIES.contains(&kind))
        {
            cx.at(start(branch.syntax()), SWALLOW_RULE, MSG.into());
        }
    }
}
