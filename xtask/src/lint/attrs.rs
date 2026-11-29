//! Attribute facts shared by rules that treat test code, framework hooks or lint attributes
//! specially.

use ra_ap_syntax::ast::{self, AstNode as _};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

use super::paths::segments;

pub fn attrs_of(node: &SyntaxNode) -> impl Iterator<Item = ast::Attr> {
    node.children().filter_map(ast::Attr::cast)
}

pub fn path_of(attr: &ast::Attr) -> Vec<String> {
    attr.path()
        .and_then(|path| segments(&path))
        .unwrap_or_default()
}

/// Every token of the attribute, without trivia (`cfg` predicates are not token trees to the
/// parser, so there is no argument list to ask for).
pub fn tokens_of(attr: &ast::Attr) -> Vec<String> {
    attr.syntax()
        .descendants_with_tokens()
        .filter_map(ra_ap_syntax::SyntaxElement::into_token)
        .filter(|tok| !matches!(tok.kind(), SyntaxKind::WHITESPACE | SyntaxKind::COMMENT))
        .map(|tok| tok.text().to_owned())
        .collect()
}

/// `#[test]`, `#[tokio::test]` (anything ending in `::test`), or a `cfg` that mentions `test`
/// outside a `not(..)`.
pub fn is_test_attr(attr: &ast::Attr) -> bool {
    let path = path_of(attr);
    if path.last().is_some_and(|last| last == "test") {
        return true;
    }
    let tokens = tokens_of(attr);
    let head = tokens
        .iter()
        .find(|tok| !matches!(tok.as_str(), "#" | "!" | "["));
    if head.is_none_or(|head| head != "cfg") {
        return false;
    }
    let negated = tokens
        .windows(3)
        .any(|window| window == ["not", "(", "test"]);
    tokens.iter().any(|tok| tok == "test") && !negated
}

/// Whether the node is, or sits inside, an item marked as test code.
pub fn in_test(node: &SyntaxNode) -> bool {
    node.ancestors()
        .any(|ancestor| attrs_of(&ancestor).any(|attr| is_test_attr(&attr)))
}
