use ra_ap_syntax::ast::{self, AstNode as _, HasName as _};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

use super::Cx;
use super::paths::{Uses, segments};
use super::project::{CrateFacts, FileFacts};

/// Conventional names for loop indices and coordinates, where one letter is the clearer name.
const SHORT_OK: [&str; 4] = ["i", "j", "x", "y"];
/// Std/tokio builder and socket methods that take a `bool`; a crate method of the same name
/// could be confused with them, so those calls are never flagged.
const EXTERNAL_BOOL_METHODS: [&str; 14] = [
    "read",
    "write",
    "append",
    "truncate",
    "create",
    "create_new",
    "recursive",
    "set_nonblocking",
    "set_nodelay",
    "set_read_only",
    "set_readonly",
    "kill_on_drop",
    "set_broadcast",
    "set_only_v6",
];

pub fn check(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses, file: &FileFacts<'_>) {
    short_idents(cx, root);
    if let Some(facts) = file.facts {
        bool_literal_args(cx, root, uses, facts);
    }
}

fn start(node: &SyntaxNode) -> usize {
    node.text_range().start().into()
}

fn short_idents(cx: &mut Cx<'_>, root: &SyntaxNode) {
    for pat in root.descendants().filter_map(ast::IdentPat::cast) {
        let Some(name) = pat.name() else { continue };
        let text = name.text();
        if text.chars().count() != 1 || SHORT_OK.contains(&text) || in_tiny_closure(&pat) {
            continue;
        }
        cx.at(
            start(name.syntax()),
            "short-ident",
            format!("`{text}` is a one-letter name, so readers must trace its definition to learn what it holds; rename it after what the value is"),
        );
    }
}

/// A parameter of a closure whose body is one expression, where the use sits next to the name.
fn in_tiny_closure(pat: &ast::IdentPat) -> bool {
    let Some(closure) = pat
        .syntax()
        .ancestors()
        .find(|node| node.kind() == SyntaxKind::PARAM_LIST)
        .and_then(|params| params.parent())
        .and_then(ast::ClosureExpr::cast)
    else {
        return false;
    };
    match closure.body() {
        Some(ast::Expr::BlockExpr(block)) => block
            .stmt_list()
            .is_some_and(|list| list.statements().next().is_none() && list.tail_expr().is_some()),
        Some(_) => true,
        None => false,
    }
}

fn bool_literal_args(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses, facts: &CrateFacts) {
    for args in root.descendants().filter_map(ast::ArgList::cast) {
        let list: Vec<ast::Expr> = args.args().collect();
        for (index, arg) in list.iter().enumerate() {
            let ast::Expr::Literal(literal) = arg else {
                continue;
            };
            let text = literal.syntax().text().to_string();
            if text != "true" && text != "false" {
                continue;
            }
            let Some(callee) = crate_callee(&args, uses, facts) else {
                continue;
            };
            let candidates = if callee.is_method {
                facts.bool_methods.get(&callee.name)
            } else {
                facts.bool_functions.get(&callee.name)
            };
            if candidates.is_some_and(|set| set.contains(&(list.len(), index))) {
                cx.at(
                    start(literal.syntax()),
                    "bool-literal-arg",
                    format!(
                        "`{}({text})` hides what `{text}` means; replace the bool parameter with an enum such as `Direction::Forward`",
                        callee.name
                    ),
                );
            }
        }
    }
}

struct Callee {
    name: String,
    is_method: bool,
}

/// The called crate function, or `None` when the callee may be an external API.
fn crate_callee(args: &ast::ArgList, uses: &Uses, facts: &CrateFacts) -> Option<Callee> {
    let parent = args.syntax().parent()?;
    if let Some(method) = ast::MethodCallExpr::cast(parent.clone()) {
        let name = method.name_ref()?.text().to_owned();
        let external = EXTERNAL_BOOL_METHODS.contains(&name.as_str());
        return (!external).then_some(Callee {
            name,
            is_method: true,
        });
    }
    let ast::Expr::PathExpr(callee) = ast::CallExpr::cast(parent)?.expr()? else {
        return None;
    };
    let path = callee.path()?;
    let written = segments(&path)?;
    let resolved = uses.resolve(&path)?;
    let first = resolved.first()?.as_str();
    let local = written.len() == 1
        || matches!(first, "crate" | "self" | "super" | "Self")
        || facts.modules.contains(first)
        || facts.types.contains(first);
    let name = written.last()?.clone();
    local.then_some(Callee {
        name,
        is_method: false,
    })
}
