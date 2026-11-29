//! Rules about values that leak where they should not: secrets printed by a derived `Debug`, and
//! values spliced into SQL text.

use ra_ap_syntax::ast::{self, AstNode as _, HasName as _};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

use super::Cx;
use super::attrs;
use super::macros::{self, Body};

const SECRET_RULE: &str = "secret-in-debug";
const SQL_RULE: &str = "sql-format";

/// `snake_case` segments of a field name that say it holds a secret. `key` alone is not one, since
/// map keys and sort keys are everywhere.
const SECRET_SEGMENTS: [&str; 10] = [
    "password",
    "passwd",
    "token",
    "secret",
    "cookie",
    "cookies",
    "sapisid",
    "apikey",
    "credential",
    "credentials",
];
/// Two-segment names: `api_key`, `private_key`.
const SECRET_PAIRS: [[&str; 2]; 2] = [["api", "key"], ["private", "key"]];
/// A field of these types masks itself in `Debug`.
const MASKING_TYPES: [&str; 3] = ["SecretString", "SecretBox", "Secret"];

const FORMAT_MACROS: [&str; 4] = ["format", "format_args", "write", "writeln"];

pub fn check(cx: &mut Cx<'_>, root: &SyntaxNode) {
    secrets_in_debug(cx, root);
    sql_in_format(cx, root);
}

fn start(node: &SyntaxNode) -> usize {
    node.text_range().start().into()
}

fn secrets_in_debug(cx: &mut Cx<'_>, root: &SyntaxNode) {
    let derived = root
        .descendants()
        .filter(|node| matches!(node.kind(), SyntaxKind::STRUCT | SyntaxKind::ENUM))
        .filter(derives_debug);
    for item in derived {
        for field in item.descendants().filter_map(ast::RecordField::cast) {
            let Some(name) = field.name() else { continue };
            let masked = field.ty().is_some_and(|ty| {
                attrs::tokens(ty.syntax())
                    .iter()
                    .any(|tok| MASKING_TYPES.contains(&tok.as_str()))
            });
            if names_secret(name.text()) && !masked {
                cx.at(
                    start(name.syntax()),
                    SECRET_RULE,
                    format!(
                        "derived `Debug` prints `{name}` into logs and the error log; implement `Debug` by hand masking it, or hold it in `secrecy::SecretString`"
                    ),
                );
            }
        }
    }
}

fn derives_debug(item: &SyntaxNode) -> bool {
    attrs::attrs_of(item).any(|attr| {
        attrs::path_of(&attr)
            .last()
            .is_some_and(|last| last == "derive")
            && attrs::tokens_of(&attr).iter().any(|tok| tok == "Debug")
    })
}

fn names_secret(field: &str) -> bool {
    let parts: Vec<&str> = field.split('_').collect();
    parts.iter().any(|part| SECRET_SEGMENTS.contains(part))
        || parts
            .windows(2)
            .any(|pair| SECRET_PAIRS.iter().any(|want| pair == want))
}

fn sql_in_format(cx: &mut Cx<'_>, root: &SyntaxNode) {
    for mac in root.descendants().filter_map(ast::MacroCall::cast) {
        let name = mac
            .path()
            .and_then(|path| path.segment())
            .and_then(|segment| segment.name_ref());
        if !name.is_some_and(|name| FORMAT_MACROS.contains(&name.text())) {
            continue;
        }
        let Body::Parsed(expansion) = macros::expand(&mac, None) else {
            continue;
        };
        let Some(items) = expansion
            .root
            .descendants()
            .find_map(ast::ArrayExpr::cast)
            .map(|array| array.exprs().collect::<Vec<_>>())
        else {
            continue;
        };
        let Some((literal, args)) = split_at_format_string(&items) else {
            continue;
        };
        if is_sql(&literal) && interpolates_value(&literal, args) {
            cx.at(
                start(mac.syntax()),
                SQL_RULE,
                "this SQL string interpolates a value, which allows injection; bind values with `?` and `params![..]` or `params_from_iter`".into(),
            );
        }
    }
}

/// The decoded format string and the arguments after it (`write!` has its writer before).
fn split_at_format_string(items: &[ast::Expr]) -> Option<(String, &[ast::Expr])> {
    items.iter().enumerate().find_map(|(index, item)| {
        let ast::Expr::Literal(literal) = item else {
            return None;
        };
        let ast::LiteralKind::String(text) = literal.kind() else {
            return None;
        };
        Some((text.value().ok()?.into_owned(), items.get(index + 1..)?))
    })
}

fn words(text: &str) -> Vec<&str> {
    text.split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .filter(|word| !word.is_empty())
        .collect()
}

/// Upper-case keywords in the minimal order of a statement, so prose such as `Select a track`
/// or `Update available` is not SQL.
fn is_sql(text: &str) -> bool {
    let words = words(text);
    let later = |first: &str, second: &str| {
        words
            .iter()
            .position(|word| *word == first)
            .is_some_and(|at| words.iter().skip(at + 1).any(|word| *word == second))
    };
    let adjacent = |first: &str, second: &str| words.windows(2).any(|pair| pair == [first, second]);
    later("SELECT", "FROM")
        || later("UPDATE", "SET")
        || adjacent("INSERT", "INTO")
        || adjacent("DELETE", "FROM")
}

fn is_const_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
}

/// A bound `name = expr` argument is judged by its value.
fn argument_value(arg: &ast::Expr) -> (Option<String>, ast::Expr) {
    if let ast::Expr::BinExpr(assign) = arg
        && assign.op_kind() == Some(ast::BinaryOp::Assignment { op: None })
        && let (Some(ast::Expr::PathExpr(key)), Some(value)) = (assign.lhs(), assign.rhs())
    {
        return (Some(key.syntax().text().to_string()), value);
    }
    (None, arg.clone())
}

/// An upper-case `const`: the compiler only allows that case in a `const` or `static`, so it puts text, not data, in SQL.
fn is_sql_text(value: &ast::Expr) -> bool {
    matches!(value, ast::Expr::PathExpr(path)
        if path_name(path).is_some_and(|name| is_const_name(&name)))
}

fn path_name(path: &ast::PathExpr) -> Option<String> {
    path.path()?
        .segment()?
        .name_ref()
        .map(|name| name.text().to_owned())
}

/// Names captured inline (`{name}`, `{name:?}`) in a format string; `{}`/`{0}` capture none.
fn inline_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '{' {
            continue;
        }
        if chars.next_if_eq(&'{').is_some() {
            continue;
        }
        let inner: String = chars.by_ref().take_while(|&next| next != '}').collect();
        let name = inner.split(':').next().unwrap_or_default().trim();
        if !name.is_empty() && !name.chars().all(|digit| digit.is_ascii_digit()) {
            names.push(name.to_owned());
        }
    }
    names
}

fn interpolates_value(text: &str, args: &[ast::Expr]) -> bool {
    let values: Vec<(Option<String>, ast::Expr)> = args.iter().map(argument_value).collect();
    let bound = |name: &str| values.iter().any(|(key, _)| key.as_deref() == Some(name));
    values.iter().any(|(_, value)| !is_sql_text(value))
        || inline_names(text)
            .iter()
            .any(|name| !is_const_name(name) && !bound(name))
}
