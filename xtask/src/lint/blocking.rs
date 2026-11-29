use ra_ap_syntax::ast::{self, AstNode as _};
use ra_ap_syntax::{SyntaxKind, SyntaxNode, WalkEvent};

use super::Cx;
use super::macros::{self, Body};
use super::paths::Uses;

const RULE: &str = "blocking-in-async";
/// No async API shares these names, so the receiver type does not matter.
const ALWAYS_BLOCKING: [&str; 7] = [
    "block_on",
    "blocking_recv",
    "blocking_send",
    "blocking_lock",
    "blocking_read",
    "blocking_write",
    "recv_timeout",
];
/// No future has these methods, so a `.recv()` feeding one is std's blocking `recv`.
const RESULT_ONLY: [&str; 10] = [
    "unwrap",
    "expect",
    "ok",
    "err",
    "is_ok",
    "is_err",
    "unwrap_or",
    "unwrap_or_else",
    "unwrap_or_default",
    "map_err",
];
const STDIN_READS: [&str; 6] = [
    "read_line",
    "read_to_string",
    "read_to_end",
    "read_exact",
    "read",
    "lines",
];

pub fn check(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    scan(cx, root, uses, &|o| o);
}

fn scan(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses, map: &dyn Fn(usize) -> usize) {
    for node in root.descendants().filter(is_async) {
        walk(cx, &node, uses, map);
    }
}

fn is_async(node: &SyntaxNode) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::FN | SyntaxKind::BLOCK_EXPR | SyntaxKind::CLOSURE_EXPR
    ) && node
        .children_with_tokens()
        .any(|e| e.kind() == SyntaxKind::ASYNC_KW)
}

fn walk(cx: &mut Cx<'_>, body: &SyntaxNode, uses: &Uses, map: &dyn Fn(usize) -> usize) {
    let mut it = body.preorder();
    while let Some(ev) = it.next() {
        let WalkEvent::Enter(n) = ev else { continue };
        if n == *body {
            continue;
        }
        if is_async(&n) || n.kind() == SyntaxKind::FN || runs_elsewhere(&n) {
            it.skip_subtree();
            continue;
        }
        if let Some(mac) = ast::MacroCall::cast(n.clone()) {
            expand(cx, &mac, uses, map);
            continue;
        }
        if let Some(what) = blocking(&n, uses) {
            let at = map(n.text_range().start().into());
            cx.at(at, RULE, format!("blocking `{what}` inside async code"));
        }
    }
}

fn expand(cx: &mut Cx<'_>, mac: &ast::MacroCall, uses: &Uses, map: &dyn Fn(usize) -> usize) {
    match macros::expand(mac) {
        Body::Parsed(exp) => scan(cx, &exp.root, uses, &|o| map(exp.map(o))),
        Body::Opaque => {}
        Body::Unanalyzable(name) => cx.at(
            map(mac.syntax().text_range().start().into()),
            RULE,
            format!("cannot analyze this `{name}!` body; simplify its arms"),
        ),
    }
}

/// These closures run off the executor, so blocking inside them is the sanctioned pattern.
fn runs_elsewhere(n: &SyntaxNode) -> bool {
    if n.kind() != SyntaxKind::CLOSURE_EXPR {
        return false;
    }
    let Some(call) = n
        .parent()
        .filter(|p| p.kind() == SyntaxKind::ARG_LIST)
        .and_then(|a| a.parent())
    else {
        return false;
    };
    let name = ast::CallExpr::cast(call.clone())
        .and_then(|c| c.expr())
        .and_then(|e| {
            let ast::Expr::PathExpr(p) = e else {
                return None;
            };
            p.path()?.segment()?.name_ref()
        })
        .or_else(|| ast::MethodCallExpr::cast(call).and_then(|m| m.name_ref()));
    name.is_some_and(|n| matches!(n.text(), "spawn" | "spawn_blocking"))
}

fn blocking(n: &SyntaxNode, uses: &Uses) -> Option<String> {
    if let Some(call) = ast::CallExpr::cast(n.clone()) {
        let full = uses.resolve_expr(&call.expr()?)?;
        return blocking_path(&full).then(|| full.join("::"));
    }
    let call = ast::MethodCallExpr::cast(n.clone())?;
    let name = call.name_ref()?.text().to_owned();
    let root = chain_root(&call).and_then(|c| uses.resolve_expr(&c.expr()?));
    let blocking = ALWAYS_BLOCKING.contains(&name.as_str())
        || (name == "recv" && feeds_result(&call))
        || (matches!(
            name.as_str(),
            "output" | "status" | "wait" | "wait_with_output"
        ) && root
            .as_deref()
            .is_some_and(|r| r == ["std", "process", "Command", "new"]))
        || (STDIN_READS.contains(&name.as_str())
            && root.as_deref().is_some_and(|r| r == ["std", "io", "stdin"]));
    blocking.then(|| format!(".{name}()"))
}

fn blocking_path(full: &[String]) -> bool {
    let segs: Vec<&str> = full.iter().map(String::as_str).collect();
    match segs.as_slice() {
        [.., "block_on"] | ["std", "io", "read_to_string"] => true,
        ["std", "fs", f] => f.starts_with(|c: char| c.is_ascii_lowercase()),
        ["std", "fs", "File", f] => {
            matches!(*f, "open" | "create" | "create_new" | "open_buffered")
        }
        ["std", "thread", f] => matches!(*f, "sleep" | "sleep_ms" | "park" | "park_timeout"),
        ["std", "net", "TcpStream", f] => matches!(*f, "connect" | "connect_timeout"),
        _ => false,
    }
}

fn chain_root(call: &ast::MethodCallExpr) -> Option<ast::CallExpr> {
    let mut node = call.receiver()?.syntax().clone();
    loop {
        if let Some(c) = ast::CallExpr::cast(node.clone()) {
            return Some(c);
        }
        let wraps = matches!(
            node.kind(),
            SyntaxKind::METHOD_CALL_EXPR
                | SyntaxKind::TRY_EXPR
                | SyntaxKind::AWAIT_EXPR
                | SyntaxKind::PAREN_EXPR
        );
        node = wraps.then(|| node.first_child()).flatten()?;
    }
}

fn feeds_result(call: &ast::MethodCallExpr) -> bool {
    let mut node = call.syntax().clone();
    while let Some(p) = node.parent().filter(|p| p.kind() == SyntaxKind::PAREN_EXPR) {
        node = p;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    if parent.kind() == SyntaxKind::TRY_EXPR {
        return true;
    }
    if let Some(m) = ast::MethodCallExpr::cast(parent.clone()) {
        let is_receiver = m.receiver().is_some_and(|r| *r.syntax() == node);
        return is_receiver
            && m.name_ref()
                .is_some_and(|n| RESULT_ONLY.contains(&n.text()));
    }
    let pats: Vec<ast::Pat> = ast::LetExpr::cast(parent.clone())
        .and_then(|l| l.pat())
        .or_else(|| ast::LetStmt::cast(parent.clone()).and_then(|l| l.pat()))
        .into_iter()
        .chain(
            ast::MatchExpr::cast(parent)
                .and_then(|m| m.match_arm_list())
                .into_iter()
                .flat_map(|l| l.arms())
                .filter_map(|a| a.pat()),
        )
        .collect();
    pats.iter().any(|p| {
        let ast::Pat::TupleStructPat(t) = p else {
            return false;
        };
        t.path()
            .and_then(|p| p.as_single_name_ref())
            .is_some_and(|n| matches!(n.text(), "Ok" | "Err"))
    })
}

#[cfg(test)]
mod tests {
    use crate::lint::tests::{clean, rules};

    #[test]
    fn flags_blocking_calls() {
        for src in [
            "async fn f() { std::thread::sleep(d); }",
            "use std::fs;\nasync fn f() { fs::read(p); }",
            "use std::fs::File;\nasync fn f() { File::open(p); }",
            "use std::process::Command;\nasync fn f() { Command::new(\"x\").output(); }",
            "async fn f() { let x = rx.recv()?; }",
            "async fn f() { if let Ok(m) = rx.recv() {} }",
            "async fn f() { rx.recv_timeout(d); }",
            "fn g() { let _ = async { rt.block_on(x) }; }",
            "async fn f() { futures::executor::block_on(x); }",
            "async fn f() { std::io::stdin().read_line(&mut s); }",
            "async fn f() { let v: Vec<_> = ps.iter().map(|p| std::fs::read(p)).collect(); }",
        ] {
            assert_eq!(rules(src), ["blocking-in-async"], "{src}");
        }
    }

    #[test]
    fn spares_async_and_offloaded_work() {
        for src in [
            "fn f() { std::thread::sleep(d); }",
            "use tokio::fs;\nasync fn f() { fs::read(p).await; }",
            "async fn f() { rx.recv().await; }",
            "async fn f() { tokio::time::timeout(d, rx.recv()).await; }",
            "async fn f() { let fut = rx.recv(); fut.await; }",
            "async fn f() { spawn_blocking(|| std::fs::read(p)); }",
            "async fn f() { std::thread::Builder::new().spawn(move || std::fs::read(p)); }",
            "async fn f() { tokio::time::sleep(d).await; }",
            "use std::process::Command;\nasync fn f() { Command::new(\"x\").spawn(); }",
            "use tokio::process::Command;\nasync fn f() { Command::new(\"x\").output().await; }",
            "async fn f() { fn helper() { std::fs::read(p); } }",
            "async fn f() { let s = std::io::stdin(); }",
        ] {
            clean(src);
        }
    }

    #[test]
    fn looks_inside_macros() {
        for src in [
            "async fn f() { select! { _ = async { std::thread::sleep(d) } => {} } }",
            "async fn f() { tokio::select! { v = rx.recv() => { std::fs::read(p); } } }",
            "async fn f() { tokio::select! { _ = a() => b(), else => std::thread::sleep(d) } }",
            "async fn f() { tokio::select! { _ = a(), if std::fs::exists(p) => {} } }",
            "use std::fs;\nasync fn f() { join!(async { fs::read(p) }); }",
            "async fn f() { assert!(std::fs::read(p).is_ok()); }",
        ] {
            assert_eq!(rules(src), ["blocking-in-async"], "{src}");
        }
        for src in [
            "async fn f() { select! { Some(v) = rx.recv() => {} _ = tokio::time::sleep(d) => {} } }",
            "async fn f() { tokio::select! { biased; _ = a() => { spawn_blocking(|| std::fs::read(p)); } } }",
            "fn f() { assert!(std::fs::read(p).is_ok()); }",
            "async fn f() { json!({ \"a\": 1 }); }",
        ] {
            clean(src);
        }
    }

    #[test]
    fn unparseable_select_is_reported_not_skipped() {
        assert_eq!(
            rules("async fn f() { tokio::select! { _ = a() => HashMap::<K, V>::new() } }"),
            ["blocking-in-async"]
        );
    }
}
