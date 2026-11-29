use std::path::Path;

use ra_ap_syntax::ast::{self, AstNode as _, HasAttrs as _};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

use super::Cx;
use super::macros::{self, Body};
use super::paths::Uses;

const RULE: &str = "magic-number";
/// Contexts where a literal already has a name or is the definition of one.
const NAMED_CONTEXTS: [SyntaxKind; 6] = [
    SyntaxKind::CONST,
    SyntaxKind::STATIC,
    SyntaxKind::VARIANT,
    SyntaxKind::ATTR,
    SyntaxKind::CONST_ARG,
    SyntaxKind::ARRAY_TYPE,
];

#[derive(Clone, Copy)]
struct Scan<'s> {
    uses: &'s Uses,
    /// The macro call in the linted file, for macro bodies: their own ancestors stop at the
    /// synthetic expansion, so const/test context is looked up from here.
    anchor: Option<&'s SyntaxNode>,
    map: &'s dyn Fn(usize) -> usize,
}

pub fn check(cx: &mut Cx<'_>, path: &Path, root: &SyntaxNode, uses: &Uses) {
    if path.starts_with("xtask") {
        return;
    }
    let scan = Scan {
        uses,
        anchor: None,
        map: &|offset| offset,
    };
    scan_tree(cx, root, scan);
}

fn scan_tree(cx: &mut Cx<'_>, root: &SyntaxNode, scan: Scan<'_>) {
    for literal in root.descendants().filter_map(ast::Literal::cast) {
        let Some(value) = numeric_value(&literal) else {
            continue;
        };
        if [0.0, 1.0, 2.0, -1.0].contains(&value) || exempt(literal.syntax(), scan) {
            continue;
        }
        let context = enclosing_call(literal.syntax())
            .and_then(|(name, _)| name)
            .unwrap_or_else(|| "expr".to_owned());
        cx.at(
            (scan.map)(literal.syntax().text_range().start().into()),
            RULE,
            format!("magic number `{}` in `{context}`", literal.syntax().text()),
        );
    }
    for mac in root.descendants().filter_map(ast::MacroCall::cast) {
        if let Body::Parsed(expansion) = macros::expand(&mac, scan.anchor) {
            let inner = |offset| (scan.map)(expansion.map(offset));
            let nested = Scan {
                anchor: Some(&expansion.anchor),
                map: &inner,
                ..scan
            };
            scan_tree(cx, &expansion.root, nested);
        }
    }
}

fn numeric_value(literal: &ast::Literal) -> Option<f64> {
    let kind = literal.kind();
    let magnitude = if let ast::LiteralKind::IntNumber(number) = &kind {
        u32::try_from(number.value().ok()?).map_or(f64::MAX, f64::from)
    } else if let ast::LiteralKind::FloatNumber(_) = &kind {
        let digits = literal.syntax().text().to_string().replace('_', "");
        let digits = digits.trim_end_matches("f32").trim_end_matches("f64");
        digits.parse().ok()?
    } else {
        return None;
    };
    let negated = literal
        .syntax()
        .parent()
        .and_then(ast::PrefixExpr::cast)
        .is_some_and(|prefix| prefix.op_kind() == Some(ast::UnaryOp::Neg));
    Some(if negated { -magnitude } else { magnitude })
}

fn exempt(node: &SyntaxNode, scan: Scan<'_>) -> bool {
    let context = node
        .ancestors()
        .chain(scan.anchor.into_iter().flat_map(SyntaxNode::ancestors));
    let mut named = false;
    let mut in_test = false;
    for ancestor in context {
        named |= NAMED_CONTEXTS.contains(&ancestor.kind());
        in_test |= is_test_item(&ancestor);
    }
    let repeat_len = node.parent().is_some_and(|parent| {
        parent.kind() == SyntaxKind::ARRAY_EXPR
            && parent
                .children_with_tokens()
                .take_while(|element| element.text_range() != node.text_range())
                .any(|element| element.kind() == SyntaxKind::SEMICOLON)
    });
    named || repeat_len || in_test || named_by_callee(node, scan)
}

fn is_test_item(node: &SyntaxNode) -> bool {
    let attrs: Vec<String> = ast::Fn::cast(node.clone())
        .map(|item| item.attrs().map(|attr| attr.syntax().to_string()).collect())
        .or_else(|| {
            ast::Module::cast(node.clone())
                .map(|item| item.attrs().map(|attr| attr.syntax().to_string()).collect())
        })
        .unwrap_or_default();
    attrs
        .iter()
        .any(|attr| attr == "#[test]" || attr == "#[cfg(test)]")
}

/// `.mode(0o600)` is checked by the credential rules, and a `Constraint::*` layout reads as a
/// table where it is declared, so a name would add nothing.
fn named_by_callee(node: &SyntaxNode, scan: Scan<'_>) -> bool {
    let Some((name, path)) = enclosing_call(node) else {
        return false;
    };
    let layout = path
        .and_then(|path| scan.uses.resolve_at(&path, scan.anchor))
        .is_some_and(|full| full.iter().any(|segment| segment == "Constraint"));
    layout || name.as_deref() == Some("mode")
}

/// Name of the call the literal is a direct argument of (e.g. `Length` in `Length(3)`), and
/// the callee path for function calls.
fn enclosing_call(node: &SyntaxNode) -> Option<(Option<String>, Option<ast::Path>)> {
    let call = node
        .parent()
        .filter(|parent| parent.kind() == SyntaxKind::ARG_LIST)?
        .parent()?;
    if let Some(method) = ast::MethodCallExpr::cast(call.clone()) {
        return Some((method.name_ref().map(|name| name.text().to_owned()), None));
    }
    let ast::Expr::PathExpr(callee) = ast::CallExpr::cast(call)?.expr()? else {
        return None;
    };
    let path = callee.path()?;
    let name = path
        .segment()
        .and_then(|segment| segment.name_ref())
        .map(|name| name.text().to_owned());
    Some((name, Some(path)))
}
