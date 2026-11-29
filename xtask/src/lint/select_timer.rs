//! `select!` in a loop re-creates every arm's future on each pass, so a timer made in an arm
//! never fires while other arms stay busy, and a read cancelled midway drops what it had read.

use ra_ap_syntax::ast::{self, AstNode as _};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

use super::Cx;
use super::macros::{self, Body, Expansion};
use super::paths::Uses;

const RULE: &str = "select-timer-reset";
const TIMERS: [&str; 3] = ["sleep", "sleep_until", "timeout"];
const NOT_CANCEL_SAFE: [&str; 7] = [
    "read_exact",
    "read_to_end",
    "read_to_string",
    "read_line",
    "read_until",
    "write_all",
    "write_all_buf",
];

pub fn check(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    for mac in root.descendants().filter_map(ast::MacroCall::cast) {
        let name = mac
            .path()
            .and_then(|path| path.segment())
            .and_then(|segment| segment.name_ref());
        let is_select = name.is_some_and(|name| matches!(name.text(), "select" | "select_biased"));
        if !is_select || !in_loop(mac.syntax()) {
            continue;
        }
        let Body::Parsed(expansion) = macros::expand(&mac, None) else {
            continue;
        };
        for future in arm_futures(&expansion) {
            for node in future.syntax().descendants() {
                if let Some((offset, msg)) = recreated(&node, uses, &expansion) {
                    cx.at(expansion.map(offset), RULE, msg);
                }
            }
        }
    }
}

/// Whether the macro runs once per pass of a loop of its own function: a closure or an async
/// block starts a new body, so a `select!` in a task spawned per pass is not repeated.
fn in_loop(mac: &SyntaxNode) -> bool {
    for ancestor in mac.ancestors().skip(1) {
        let kind = ancestor.kind();
        if matches!(
            kind,
            SyntaxKind::LOOP_EXPR | SyntaxKind::WHILE_EXPR | SyntaxKind::FOR_EXPR
        ) {
            return true;
        }
        if matches!(kind, SyntaxKind::FN | SyntaxKind::CLOSURE_EXPR) {
            return false;
        }
        if ast::BlockExpr::cast(ancestor).is_some_and(|block| block.async_token().is_some()) {
            return false;
        }
    }
    false
}

/// The futures of the arms: the `(fut).await;` statements `macros::expand` puts directly in the
/// body, not the handlers, which are blocks.
fn arm_futures(expansion: &Expansion) -> Vec<ast::Expr> {
    let Some(body) = expansion.root.descendants().find_map(ast::StmtList::cast) else {
        return Vec::new();
    };
    body.statements()
        .filter_map(|stmt| {
            let ast::Stmt::ExprStmt(stmt) = stmt else {
                return None;
            };
            let ast::Expr::AwaitExpr(awaited) = stmt.expr()? else {
                return None;
            };
            awaited.expr()
        })
        .collect()
}

/// Offset in the expansion and message for a call that starts over on every pass.
fn recreated(node: &SyntaxNode, uses: &Uses, expansion: &Expansion) -> Option<(usize, String)> {
    if let Some(call) = ast::CallExpr::cast(node.clone())
        && let Some(ast::Expr::PathExpr(callee)) = call.expr()
        && let Some(path) = callee.path()
    {
        let full = uses.resolve_at(&path, Some(&expansion.anchor))?;
        let name = full.last()?;
        let tokio_timer =
            matches!(full.as_slice(), [first, second, _] if first == "tokio" && second == "time");
        if TIMERS.contains(&name.as_str()) && (tokio_timer || full.len() == 1) {
            return Some((
                callee.syntax().text_range().start().into(),
                format!(
                    "`{name}(..)` in a `select!` arm inside a loop restarts every pass, so it never fires while other arms stay busy; create it before the loop (`let timer = {name}(..); tokio::pin!(timer);`, select on `&mut timer`) or use `interval`"
                ),
            ));
        }
    }
    let call = ast::MethodCallExpr::cast(node.clone())?;
    let name = call.name_ref()?;
    NOT_CANCEL_SAFE.contains(&name.text()).then(|| {
        (
            name.syntax().text_range().start().into(),
            format!("`{name}` in a `select!` arm inside a loop loses the data it already transferred when another arm wins; move it to its own task or use a cancel-safe call (`read`, `next_line`, `recv`)"),
        )
    })
}
