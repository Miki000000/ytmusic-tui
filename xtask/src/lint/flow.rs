//! Dataflow inside one function, just enough to follow a value back to where it was built:
//! `let cmd = Command::new(..); cmd.output()` blocks exactly like the one-line chain.

use ra_ap_syntax::ast::{self, AstNode as _, HasName as _};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

/// The initializer of the nearest `let name = …;` before `path`, when `path` is a lone name.
/// Only earlier `let`s count, so each hop moves backwards and the walk always ends.
pub fn let_init(path: &ast::PathExpr) -> Option<ast::Expr> {
    let name = path.path()?.as_single_name_ref()?.text().to_owned();
    init_before(&name, path.syntax())
}

/// Same for a name that is not written as a path in this tree (inside a macro's arguments), by
/// the position of `at`.
pub fn init_before(name: &str, at: &SyntaxNode) -> Option<ast::Expr> {
    let at_start = at.text_range().start();
    at.ancestors()
        .take_while(|node| node.kind() != SyntaxKind::FN)
        .filter_map(ast::StmtList::cast)
        .find_map(|list| {
            list.statements()
                .filter_map(|stmt| match stmt {
                    ast::Stmt::LetStmt(binding) => Some(binding),
                    ast::Stmt::ExprStmt(_) | ast::Stmt::Item(_) => None,
                })
                .filter(|binding| binding.syntax().text_range().end() <= at_start)
                .filter(|binding| {
                    matches!(binding.pat(), Some(ast::Pat::IdentPat(pat))
                        if pat.name().is_some_and(|bound| bound.text() == name))
                })
                .last()
        })
        .and_then(|binding| binding.initializer())
}

pub struct Chain {
    /// The call that starts the chain, e.g. `Command::new(..)`.
    pub root: Option<ast::CallExpr>,
    /// Whether an `.await` lay between the root and the end of the chain.
    pub awaited: bool,
}

/// Walks from the end of a method chain back to the call that starts it, through `?`, `.await`,
/// parentheses, other method calls and local bindings.
pub fn chain_of(start: &SyntaxNode) -> Chain {
    let mut node = start.clone();
    let mut awaited = false;
    loop {
        if let Some(root) = ast::CallExpr::cast(node.clone()) {
            return Chain {
                root: Some(root),
                awaited,
            };
        }
        let next = if let Some(path) = ast::PathExpr::cast(node.clone()) {
            let init = let_init(&path).map(|init| init.syntax().clone());
            if init.is_none() {
                return Chain {
                    root: None,
                    awaited,
                };
            }
            init
        } else {
            awaited |= node.kind() == SyntaxKind::AWAIT_EXPR;
            let wraps = matches!(
                node.kind(),
                SyntaxKind::METHOD_CALL_EXPR
                    | SyntaxKind::TRY_EXPR
                    | SyntaxKind::AWAIT_EXPR
                    | SyntaxKind::PAREN_EXPR
            );
            wraps.then(|| node.first_child()).flatten()
        };
        let Some(next) = next else {
            return Chain {
                root: None,
                awaited,
            };
        };
        node = next;
    }
}
