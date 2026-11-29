//! Rules about tests that cannot fail: early returns, tautologies, fallbacks that hide the
//! failure, assertions nobody waits for, and test code leaking into production.

use ra_ap_syntax::ast::{self, AstNode as _, HasArgList as _, HasName as _};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

use super::Cx;
use super::attrs;
use super::flow;
use super::macros::{self, Body};
use super::paths::Uses;
use super::results::trivial;

const SPAWNS: [&str; 3] = ["spawn", "spawn_blocking", "spawn_local"];
const UNWRAPS: [&str; 4] = ["unwrap", "expect", "unwrap_err", "expect_err"];
const HAND_PANICS: [&str; 2] = ["panic", "unreachable"];
/// How many `let a = b;` hops are followed from an asserted name to the call behind it.
const LET_HOPS: usize = 4;
const DEFAULT_LIKE: [&str; 9] = [
    "0",
    "0.0",
    "\"\"",
    "false",
    "None",
    "vec![]",
    "Vec::new()",
    "String::new()",
    "Default::default()",
];
const CANNOT_FAIL_MSG: &str = "this can leave the test early or skip its assertions and still pass, so broken code goes unnoticed; use `let .. else { panic!(\"..\") }` or `.expect(\"..\")` (both allowed in tests) and assert in every branch";
const TMP_MSG: &str = "a fixed path under the temp dir is shared by every test and run, and `process::id()` is the same for all tests of one binary, so parallel tests race; use `tempfile`, or a directory named for this test plus `process::id()`, removed in a `Drop` guard";

pub fn check(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    for function in root.descendants().filter_map(ast::Fn::cast) {
        if let (true, Some(body)) = (is_test_fn(&function), function.body()) {
            cannot_fail(cx, &body);
            masked_failures(cx, &body);
        }
    }
    for mac in root.descendants().filter_map(ast::MacroCall::cast) {
        tautology(cx, &mac);
    }
    for call in root.descendants().filter_map(ast::CallExpr::cast) {
        detached_assertion(cx, &call);
    }
    cfg_in_production(cx, root);
    fixed_temp_paths(cx, root, uses);
}

fn start(node: &SyntaxNode) -> usize {
    node.text_range().start().into()
}

pub fn is_test_fn(function: &ast::Fn) -> bool {
    attrs::attrs_of(function.syntax()).any(|attr| {
        attrs::path_of(&attr)
            .last()
            .is_some_and(|last| last == "test")
    })
}

fn macro_name(mac: &ast::MacroCall) -> Option<String> {
    let segment = mac.path()?.segment()?;
    Some(segment.name_ref()?.text().to_owned())
}

fn callee_name(call: &ast::CallExpr) -> Option<String> {
    let ast::Expr::PathExpr(callee) = call.expr()? else {
        return None;
    };
    Some(callee.path()?.segment()?.name_ref()?.text().to_owned())
}

fn method_name(call: &ast::MethodCallExpr) -> Option<String> {
    Some(call.name_ref()?.text().to_owned())
}

fn is_assert_name(name: &str) -> bool {
    name.starts_with("assert") || name.starts_with("debug_assert")
}

/// An `assert*!` macro, or a call or method named `assert*` (a helper that asserts).
fn is_assertion(node: &SyntaxNode) -> bool {
    let name = ast::MacroCall::cast(node.clone())
        .and_then(|mac| macro_name(&mac))
        .or_else(|| ast::CallExpr::cast(node.clone()).and_then(|call| callee_name(&call)))
        .or_else(|| ast::MethodCallExpr::cast(node.clone()).and_then(|call| method_name(&call)));
    name.is_some_and(|name| is_assert_name(&name))
}

/// A closure or `async` block: code that may never run when the enclosing function does.
fn is_deferred(node: &SyntaxNode) -> bool {
    ast::ClosureExpr::can_cast(node.kind())
        || ast::BlockExpr::cast(node.clone()).is_some_and(|block| block.async_token().is_some())
}

fn within_deferred(node: &SyntaxNode) -> bool {
    node.ancestors()
        .take_while(|ancestor| ancestor.kind() != SyntaxKind::FN)
        .any(|ancestor| is_deferred(&ancestor))
}

fn is_spawn(call: &ast::CallExpr) -> bool {
    callee_name(call).is_some_and(|name| SPAWNS.contains(&name.as_str()))
}

/// Inside a closure or async block handed to `spawn`: a failure there ends the task, not the test.
fn is_spawned(node: &SyntaxNode) -> bool {
    node.ancestors()
        .take_while(|ancestor| ancestor.kind() != SyntaxKind::FN)
        .filter(is_deferred)
        .filter_map(|task| {
            task.parent()
                .filter(|parent| parent.kind() == SyntaxKind::ARG_LIST)
        })
        .filter_map(|args| ast::CallExpr::cast(args.parent()?))
        .any(|call| is_spawn(&call))
}

fn is_ok_literal(expr: &ast::Expr) -> bool {
    matches!(expr, ast::Expr::CallExpr(call) if callee_name(call).as_deref() == Some("Ok"))
}

fn failure_point(node: &SyntaxNode) -> bool {
    if is_assertion(node) {
        return true;
    }
    if let Some(mac) = ast::MacroCall::cast(node.clone()) {
        return macro_name(&mac).is_some_and(|name| HAND_PANICS.contains(&name.as_str()));
    }
    if let Some(call) = ast::MethodCallExpr::cast(node.clone()) {
        return method_name(&call).is_some_and(|name| UNWRAPS.contains(&name.as_str()));
    }
    node.kind() == SyntaxKind::TRY_EXPR && !within_deferred(node)
}

/// A `-> Result` test that ends in anything but a literal `Ok(..)` hands the failure to the harness.
fn result_leaves_without_ok(body: &ast::BlockExpr) -> bool {
    let tail = body
        .stmt_list()
        .and_then(|list| list.tail_expr())
        .is_some_and(|tail| !is_ok_literal(&tail));
    tail || body
        .syntax()
        .descendants()
        .filter_map(ast::ReturnExpr::cast)
        .filter(|exit| !within_deferred(exit.syntax()))
        .any(|exit| exit.expr().is_none_or(|value| !is_ok_literal(&value)))
}

/// Whether the test body has something that can fail it. Macro arguments are not looked into
/// (shortcut: `println!("{}", x.unwrap())` alone does not count, upgrade with `macros::expand`).
pub fn can_fail(body: &ast::BlockExpr, returns_result: bool) -> bool {
    let point = body
        .syntax()
        .descendants()
        .any(|node| failure_point(&node) && !is_spawned(&node));
    point || returns_result && result_leaves_without_ok(body)
}

fn is_loop(node: &SyntaxNode) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::LOOP_EXPR | SyntaxKind::WHILE_EXPR | SyntaxKind::FOR_EXPR
    )
}

/// Runs whenever the function runs: not inside a loop, a closure or an `async` block.
fn straight(node: &SyntaxNode, root: &SyntaxNode) -> bool {
    !node
        .ancestors()
        .take_while(|ancestor| ancestor != root)
        .any(|ancestor| is_deferred(&ancestor) || is_loop(&ancestor))
}

fn asserts_directly(branch: &SyntaxNode) -> bool {
    branch.descendants().any(|node| {
        is_assertion(&node)
            && !node
                .ancestors()
                .take_while(|ancestor| ancestor != branch)
                .any(|ancestor| is_deferred(&ancestor))
    })
}

fn early_return(node: &SyntaxNode, asserts: &[usize]) -> Vec<usize> {
    let Some(exit) = ast::ReturnExpr::cast(node.clone()) else {
        return Vec::new();
    };
    let quiet = exit.expr().is_none_or(|value| is_ok_literal(&value));
    let before_assert = asserts.iter().any(|at| *at > start(node));
    if quiet && before_assert {
        vec![start(node)]
    } else {
        Vec::new()
    }
}

fn half_if(node: &SyntaxNode) -> Vec<usize> {
    let Some(branch) = ast::IfExpr::cast(node.clone()) else {
        return Vec::new();
    };
    let skips = branch.else_branch().is_none()
        && branch
            .then_branch()
            .is_some_and(|then| asserts_directly(then.syntax()));
    if skips { vec![start(node)] } else { Vec::new() }
}

fn trivial_arms(node: &SyntaxNode) -> Vec<usize> {
    let Some(arms) = ast::MatchExpr::cast(node.clone()).and_then(|each| each.match_arm_list())
    else {
        return Vec::new();
    };
    let asserting = |arm: &ast::MatchArm| {
        arm.expr()
            .is_some_and(|body| asserts_directly(body.syntax()))
    };
    if !arms.arms().any(|arm| asserting(&arm)) {
        return Vec::new();
    }
    arms.arms()
        .filter(|arm| arm.expr().is_some_and(|body| trivial(&body).is_some()))
        .map(|arm| start(arm.syntax()))
        .collect()
}

fn cannot_fail(cx: &mut Cx<'_>, body: &ast::BlockExpr) {
    let root = body.syntax();
    let asserts: Vec<usize> = root
        .descendants()
        .filter(is_assertion)
        .map(|node| start(&node))
        .collect();
    let skipped = root
        .descendants()
        .filter(|node| straight(node, root))
        .flat_map(|node| {
            [
                early_return(&node, &asserts),
                half_if(&node),
                trivial_arms(&node),
            ]
            .concat()
        });
    for offset in skipped {
        cx.at(offset, "test-cannot-fail", CANNOT_FAIL_MSG.into());
    }
}

fn squash(node: &SyntaxNode) -> String {
    node.text()
        .to_string()
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect()
}

/// The two operands of `assert_eq!`/`assert_ne!`/`assert!(a == b)`, rebuilt from the macro body.
fn comparison(mac: &ast::MacroCall) -> Option<(ast::Expr, ast::Expr)> {
    let name = macro_name(mac)?;
    let Body::Parsed(expansion) = macros::expand(mac, None) else {
        return None;
    };
    let mut args = expansion
        .root
        .descendants()
        .find_map(ast::ArrayExpr::cast)?
        .exprs();
    let first = args.next()?;
    match name.trim_start_matches("debug_") {
        "assert_eq" | "assert_ne" => Some((first, args.next()?)),
        "assert" => {
            let ast::Expr::BinExpr(cmp) = first else {
                return None;
            };
            let equality = matches!(
                cmp.op_kind(),
                Some(ast::BinaryOp::CmpOp(ast::CmpOp::Eq { .. }))
            );
            equality.then_some((cmp.lhs()?, cmp.rhs()?))
        }
        _ => None,
    }
}

/// Literals joined by arithmetic: a value fixed at compile time.
fn constant(expr: &ast::Expr) -> bool {
    if matches!(expr, ast::Expr::Literal(_)) {
        return true;
    }
    if let ast::Expr::ParenExpr(paren) = expr {
        return paren.expr().is_some_and(|inner| constant(&inner));
    }
    if let ast::Expr::PrefixExpr(prefix) = expr {
        return prefix.op_kind() == Some(ast::UnaryOp::Neg)
            && prefix.expr().is_some_and(|inner| constant(&inner));
    }
    if let ast::Expr::BinExpr(sum) = expr {
        return matches!(sum.op_kind(), Some(ast::BinaryOp::ArithOp(_)))
            && sum.lhs().is_some_and(|side| constant(&side))
            && sum.rhs().is_some_and(|side| constant(&side));
    }
    false
}

/// A name or a field access, with no call that could return something different each time.
fn place(expr: &ast::Expr) -> bool {
    if matches!(expr, ast::Expr::PathExpr(_)) {
        return true;
    }
    if let ast::Expr::FieldExpr(field) = expr {
        return field.expr().is_some_and(|base| place(&base));
    }
    if let ast::Expr::ParenExpr(paren) = expr {
        return paren.expr().is_some_and(|inner| place(&inner));
    }
    false
}

fn tautology(cx: &mut Cx<'_>, mac: &ast::MacroCall) {
    let Some((left, right)) = comparison(mac) else {
        return;
    };
    let same_place =
        place(&left) && place(&right) && squash(left.syntax()) == squash(right.syntax());
    if same_place || constant(&left) && constant(&right) {
        cx.at(
            start(mac.syntax()),
            "tautological-assert",
            "both sides are the same place or fixed constants, so this assertion cannot fail (clippy `eq_op` skips tests); compare against an independent expected value".into(),
        );
    }
}

fn peel(mut expr: ast::Expr) -> ast::Expr {
    loop {
        let inner = if let ast::Expr::RefExpr(borrow) = &expr {
            borrow.expr()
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

/// `expr` with names replaced by their `let` initializers, as seen from `at`.
fn through_lets(expr: ast::Expr, at: &SyntaxNode) -> ast::Expr {
    let mut expr = peel(expr);
    let mut at = at.clone();
    for _ in 0..LET_HOPS {
        let ast::Expr::PathExpr(path) = &expr else {
            break;
        };
        let Some(name) = path.path().and_then(|full| full.as_single_name_ref()) else {
            break;
        };
        let Some(init) = flow::init_before(name.text(), &at) else {
            break;
        };
        at = init.syntax().clone();
        expr = peel(init);
    }
    expr
}

enum Fallback {
    Default,
    Value(String),
}

fn fallback(expr: &ast::Expr) -> Option<Fallback> {
    let ast::Expr::MethodCallExpr(call) = expr else {
        return None;
    };
    let first = call.arg_list()?.args().next();
    match method_name(call)?.as_str() {
        "unwrap_or_default" => Some(Fallback::Default),
        "unwrap_or" | "map_or" => Some(Fallback::Value(squash(first?.syntax()))),
        "unwrap_or_else" => {
            let ast::Expr::ClosureExpr(closure) = first? else {
                return None;
            };
            Some(Fallback::Value(squash(closure.body()?.syntax())))
        }
        _ => None,
    }
}

fn hides(fallback: &Fallback, other: &ast::Expr, raw: &ast::Expr) -> bool {
    match fallback {
        Fallback::Default => DEFAULT_LIKE.contains(&squash(other.syntax()).as_str()),
        Fallback::Value(value) => {
            squash(other.syntax()) == *value || squash(raw.syntax()) == *value
        }
    }
}

fn masked_failures(cx: &mut Cx<'_>, body: &ast::BlockExpr) {
    for mac in body.syntax().descendants().filter_map(ast::MacroCall::cast) {
        let Some((left, right)) = comparison(&mac) else {
            continue;
        };
        let (left_raw, right_raw) = (peel(left.clone()), peel(right.clone()));
        let (left, right) = (
            through_lets(left, mac.syntax()),
            through_lets(right, mac.syntax()),
        );
        let masked = match (fallback(&left), fallback(&right)) {
            (Some(_), Some(_)) => true,
            (Some(used), None) => hides(&used, &right, &right_raw),
            (None, Some(used)) => hides(&used, &left, &left_raw),
            (None, None) => false,
        };
        if masked {
            cx.at(
                start(mac.syntax()),
                "masked-test-failure",
                "a fallback value makes this comparison pass when the call fails, so the test cannot fail; use `.expect(\"..\")` (allowed in tests) and compare the real value".into(),
            );
        }
    }
}

/// Whether the handle of a spawned task is waited on, kept, or handed on.
fn joined(call: &ast::CallExpr) -> bool {
    let mut node = call.syntax().clone();
    while let Some(parent) = node.parent() {
        let kind = parent.kind();
        if kind == SyntaxKind::EXPR_STMT {
            return false;
        }
        if kind == SyntaxKind::LET_STMT {
            return handle_is_used(&parent);
        }
        if kind == SyntaxKind::METHOD_CALL_EXPR {
            let method = ast::MethodCallExpr::cast(parent.clone());
            let receiver = method
                .as_ref()
                .and_then(ast::MethodCallExpr::receiver)
                .is_some_and(|recv| *recv.syntax() == node);
            let joins = method
                .and_then(|each| method_name(&each))
                .is_some_and(|name| name == "join");
            if !receiver || joins {
                return true;
            }
        } else if kind != SyntaxKind::PAREN_EXPR && kind != SyntaxKind::TRY_EXPR {
            return true;
        }
        node = parent;
    }
    true
}

/// `let _ = spawn(..)` drops the handle at once; a named one counts as kept when anything reads
/// it (shortcut: `h.abort()` alone counts as a join, upgrade by looking at the method).
fn handle_is_used(binding: &SyntaxNode) -> bool {
    let Some(pat) = ast::LetStmt::cast(binding.clone()).and_then(|stmt| stmt.pat()) else {
        return true;
    };
    let ast::Pat::IdentPat(ident) = pat else {
        return !matches!(pat, ast::Pat::WildcardPat(_));
    };
    let Some(name) = ident.name() else {
        return true;
    };
    let scope = binding
        .ancestors()
        .find(|ancestor| ancestor.kind() == SyntaxKind::FN)
        .unwrap_or_else(|| binding.clone());
    scope
        .descendants()
        .filter_map(ast::PathExpr::cast)
        .filter_map(|path| path.path()?.as_single_name_ref())
        .any(|used| used.text() == name.text())
}

fn detached_assertion(cx: &mut Cx<'_>, call: &ast::CallExpr) {
    if !is_spawn(call) {
        return;
    }
    let task = call
        .arg_list()
        .into_iter()
        .flat_map(|list| list.args())
        .find(|arg| is_deferred(arg.syntax()));
    let asserts =
        task.is_some_and(|task| task.syntax().descendants().any(|node| is_assertion(&node)));
    if asserts && !joined(call) {
        cx.at(
            start(call.syntax()),
            "assert-in-detached-task",
            "an assertion in a spawned task whose handle is never joined or awaited fails only that task, so the test still passes; keep the handle, `.join()`/`.await` it, then assert in the test".into(),
        );
    }
}

fn cfg_in_production(cx: &mut Cx<'_>, root: &SyntaxNode) {
    for mac in root.descendants().filter_map(ast::MacroCall::cast) {
        let only_test = macro_name(&mac).is_some_and(|name| name == "cfg")
            && mac
                .token_tree()
                .is_some_and(|tree| attrs::tokens(tree.syntax()) == ["(", "test", ")"]);
        if only_test && !attrs::in_test(mac.syntax()) {
            cx.at(
                start(mac.syntax()),
                "cfg-test-in-production",
                CFG_MSG.into(),
            );
        }
    }
    for attr in root.descendants().filter_map(ast::Attr::cast) {
        let tokens: Vec<String> = attrs::tokens_of(&attr)
            .into_iter()
            .filter(|tok| tok != "!")
            .collect();
        let negated = tokens == ["#", "[", "cfg", "(", "not", "(", "test", ")", ")", "]"];
        if negated && !attrs::in_test(attr.syntax()) {
            cx.at(
                start(attr.syntax()),
                "cfg-test-in-production",
                CFG_MSG.into(),
            );
        }
    }
}

const CFG_MSG: &str = "production code that branches on `cfg(test)` is not the code that ships, so tests prove nothing about it; inject the difference (a parameter or a trait) instead";

fn names_tmp(arg: &ast::Expr, at: &SyntaxNode) -> bool {
    through_lets(arg.clone(), at)
        .syntax()
        .descendants()
        .filter_map(ast::Literal::cast)
        .any(|literal| {
            matches!(literal.kind(), ast::LiteralKind::String(text)
                if text.value().is_ok_and(|path| path == "/tmp" || path.starts_with("/tmp/")))
        })
}

fn touches_filesystem(call: &ast::CallExpr, uses: &Uses) -> bool {
    let Some(ast::Expr::PathExpr(callee)) = call.expr() else {
        return false;
    };
    let Some(full) = callee.path().and_then(|path| uses.resolve(&path)) else {
        return false;
    };
    let owner = full.len().checked_sub(2).and_then(|at| full.get(at));
    full.starts_with(&["std".to_owned(), "fs".to_owned()])
        || owner.is_some_and(|owner| owner == "File" || owner == "OpenOptions")
}

fn is_temp_dir(expr: &ast::Expr, uses: &Uses) -> bool {
    let ast::Expr::CallExpr(call) = expr else {
        return false;
    };
    let Some(ast::Expr::PathExpr(callee)) = call.expr() else {
        return false;
    };
    callee
        .path()
        .and_then(|path| uses.resolve(&path))
        .is_some_and(|full| {
            full.last().is_some_and(|last| last == "temp_dir")
                && full.iter().any(|seg| seg == "env")
        })
}

/// `temp_dir().join(arg)` where `arg` names neither the test nor the module.
fn shares_temp_dir(method: &ast::MethodCallExpr, uses: &Uses) -> bool {
    let (Some(receiver), Some(arg)) = (
        method.receiver(),
        method.arg_list().and_then(|list| list.args().next()),
    ) else {
        return false;
    };
    let Some(owner) = method
        .syntax()
        .ancestors()
        .find_map(ast::Fn::cast)
        .and_then(|function| function.name())
    else {
        return false;
    };
    let named = squash(through_lets(arg, method.syntax()).syntax());
    is_temp_dir(&through_lets(receiver, method.syntax()), uses)
        && !named.contains(owner.text())
        && !named.contains("module_path")
}

fn fixed_temp_paths(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    for call in root
        .descendants()
        .filter_map(ast::CallExpr::cast)
        .filter(|call| attrs::in_test(call.syntax()))
    {
        let literal = call
            .arg_list()
            .is_some_and(|list| list.args().any(|arg| names_tmp(&arg, call.syntax())));
        if literal && touches_filesystem(&call, uses) {
            cx.at(start(call.syntax()), "fixed-temp-path", TMP_MSG.into());
        }
    }
    for method in root
        .descendants()
        .filter_map(ast::MethodCallExpr::cast)
        .filter(|method| attrs::in_test(method.syntax()))
    {
        let name = method_name(&method);
        let literal = name.as_deref() == Some("open")
            && method
                .arg_list()
                .is_some_and(|list| list.args().any(|arg| names_tmp(&arg, method.syntax())));
        if literal || name.as_deref() == Some("join") && shares_temp_dir(&method, uses) {
            let at = method
                .name_ref()
                .map_or_else(|| start(method.syntax()), |tok| start(tok.syntax()));
            cx.at(at, "fixed-temp-path", TMP_MSG.into());
        }
    }
}
