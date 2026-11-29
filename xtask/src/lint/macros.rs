//! Macro bodies are opaque token trees to the parser. Bodies with a known shape are rebuilt as
//! ordinary Rust and reparsed, so rules see real AST nodes; offsets map back to the source.

use ra_ap_syntax::ast::{self, AstNode as _};
use ra_ap_syntax::{NodeOrToken, SyntaxElement, SyntaxKind, SyntaxNode, TextRange};

pub struct Expansion {
    pub root: SyntaxNode,
    /// The outermost macro call in the linted file, so name resolution sees its scope.
    pub anchor: SyntaxNode,
    spans: Vec<CopiedSpan>,
    origin: usize,
}

struct CopiedSpan {
    synthetic: usize,
    source: usize,
    len: usize,
}

impl Expansion {
    pub fn map(&self, offset: usize) -> usize {
        self.spans
            .iter()
            .find(|span| (span.synthetic..span.synthetic + span.len).contains(&offset))
            .map_or(self.origin, |span| span.source + (offset - span.synthetic))
    }
}

pub enum Body {
    Parsed(Expansion),
    Opaque,
    Unanalyzable(&'static str),
}

/// `tokio::select!`/`futures::select!` arms become `(fut).await; if cond {} { handler };`, so the
/// branch futures read as awaited; `join!` items become `(item).await;`; any other macro is
/// tried as an array of expressions, which covers the `format!`/`assert!`/`vec!` families.
pub fn expand(mac: &ast::MacroCall, anchor: Option<&SyntaxNode>) -> Body {
    let name = mac
        .path()
        .and_then(|path| path.segment())
        .and_then(|segment| segment.name_ref())
        .map(|name| name.text().to_owned())
        .unwrap_or_default();
    let Some(tree) = mac.token_tree() else {
        return Body::Opaque;
    };
    let elements = Elements::new(tree.syntax());
    let mut out = Builder::new(tree.syntax(), mac.syntax().text_range().start().into());
    let (fits, dsl) = match name.as_str() {
        "select" | "select_biased" => (select(&elements, &mut out), Some("select")),
        "join" | "try_join" => (join(&elements, &mut out), Some("join")),
        _ => {
            out.lit("[");
            if let Some(range) = elements.range(0, elements.len()) {
                out.copy(range);
            }
            out.lit("];");
            (true, None)
        }
    };
    let anchor = anchor.cloned().unwrap_or_else(|| mac.syntax().clone());
    match (out.finish(fits, anchor), dsl) {
        (Some(expansion), _) => Body::Parsed(expansion),
        (None, Some(dsl)) => Body::Unanalyzable(dsl),
        (None, None) => Body::Opaque,
    }
}

/// Top-level elements of a token tree, delimiters and trivia removed. The lexer splits multi-char
/// punctuation (`=>` is `=` `>`), so adjacency decides what was one operator.
struct Elements(Vec<SyntaxElement>);

impl Elements {
    fn new(tree: &SyntaxNode) -> Self {
        let all: Vec<SyntaxElement> = tree
            .children_with_tokens()
            .filter(|element| {
                !matches!(element.kind(), SyntaxKind::WHITESPACE | SyntaxKind::COMMENT)
            })
            .collect();
        let delimiter = |element: Option<&SyntaxElement>| {
            element.is_some_and(|element| {
                matches!(
                    element.kind(),
                    SyntaxKind::L_PAREN
                        | SyntaxKind::R_PAREN
                        | SyntaxKind::L_CURLY
                        | SyntaxKind::R_CURLY
                        | SyntaxKind::L_BRACK
                        | SyntaxKind::R_BRACK
                )
            })
        };
        let start = usize::from(delimiter(all.first()));
        let end = all.len() - usize::from(all.len() > start && delimiter(all.last()));
        Self(all.get(start..end).map(<[_]>::to_vec).unwrap_or_default())
    }

    const fn len(&self) -> usize {
        self.0.len()
    }

    fn text(&self, index: usize) -> Option<String> {
        match self.0.get(index)? {
            NodeOrToken::Token(tok) => Some(tok.text().to_owned()),
            NodeOrToken::Node(_) => None,
        }
    }

    fn is(&self, index: usize, expected: &str) -> bool {
        self.text(index).as_deref() == Some(expected)
    }

    fn joint(&self, index: usize) -> bool {
        match (self.0.get(index), self.0.get(index + 1)) {
            (Some(left), Some(right)) => left.text_range().end() == right.text_range().start(),
            _ => false,
        }
    }

    fn fat_arrow(&self, index: usize) -> bool {
        self.is(index, "=") && self.is(index + 1, ">") && self.joint(index)
    }

    fn lone_eq(&self, index: usize) -> bool {
        let glued_after = self.joint(index) && (self.is(index + 1, "=") || self.is(index + 1, ">"));
        let glued_before = index.checked_sub(1).is_some_and(|prev| {
            self.joint(prev)
                && ["=", "!", "<", ">", "+", "-", "*", "/", "%", "^", "&", "|"]
                    .iter()
                    .any(|op| self.is(prev, op))
        });
        self.is(index, "=") && !glued_after && !glued_before
    }

    fn brace_group(&self, index: usize) -> bool {
        self.0.get(index).is_some_and(|element| {
            element
                .as_node()
                .and_then(SyntaxNode::first_token)
                .is_some_and(|tok| tok.kind() == SyntaxKind::L_CURLY)
        })
    }

    fn range(&self, from: usize, to: usize) -> Option<TextRange> {
        let first = self.0.get(from)?;
        let last = self.0.get(to.checked_sub(1)?)?;
        (from < to).then(|| TextRange::new(first.text_range().start(), last.text_range().end()))
    }

    fn find(&self, from: usize, to: usize, pred: impl Fn(usize) -> bool) -> Option<usize> {
        (from..to.min(self.len())).find(|&index| pred(index))
    }
}

fn skip_biased(elements: &Elements) -> usize {
    if elements.is(0, "biased") && elements.is(1, ";") {
        2
    } else {
        0
    }
}

fn select(elements: &Elements, out: &mut Builder) -> bool {
    let count = elements.len();
    let mut pos = skip_biased(elements);
    while pos < count {
        let Some(arrow) = select_head(elements, pos, out) else {
            return false;
        };
        let body = arrow + 2;
        // tokio and futures try `$handle:block` before `$handle:expr`, so a block ends the arm.
        let end = if elements.brace_group(body) {
            body + 1
        } else {
            elements
                .find(body, count, |at| elements.is(at, ","))
                .unwrap_or(count)
        };
        let Some(handler) = elements.range(body, end) else {
            return false;
        };
        out.lit("{ ");
        out.copy(handler);
        out.lit(" };\n");
        pos = end + usize::from(elements.is(end, ","));
    }
    true
}

/// Emits the arm's future and guard; returns the index of its `=>`.
fn select_head(elements: &Elements, pos: usize, out: &mut Builder) -> Option<usize> {
    let count = elements.len();
    let sep = elements.find(pos, count, |at| {
        elements.fat_arrow(at) || elements.lone_eq(at)
    })?;
    if elements.fat_arrow(sep) {
        return Some(sep);
    }
    let arrow = elements.find(sep + 1, count, |at| elements.fat_arrow(at))?;
    let guard = elements.find(sep + 1, arrow, |at| {
        elements.is(at, ",") && elements.is(at + 1, "if")
    });
    let fut = elements.range(sep + 1, guard.unwrap_or(arrow))?;
    out.lit("(");
    out.copy(fut);
    out.lit(").await;\n");
    if let Some(guard) = guard {
        let cond = elements.range(guard + 2, arrow)?;
        out.lit("if ");
        out.copy(cond);
        out.lit(" {}\n");
    }
    Some(arrow)
}

fn join(elements: &Elements, out: &mut Builder) -> bool {
    let count = elements.len();
    let mut pos = skip_biased(elements);
    while pos < count {
        let end = elements
            .find(pos, count, |at| elements.is(at, ","))
            .unwrap_or(count);
        if let Some(item) = elements.range(pos, end) {
            out.lit("(");
            out.copy(item);
            out.lit(").await;\n");
        }
        pos = end + 1;
    }
    true
}

struct Builder {
    source: String,
    source_base: usize,
    origin: usize,
    text: String,
    spans: Vec<CopiedSpan>,
}

impl Builder {
    fn new(tree: &SyntaxNode, origin: usize) -> Self {
        Self {
            source: tree.text().to_string(),
            source_base: tree.text_range().start().into(),
            origin,
            text: "async fn _expansion() {\n".to_owned(),
            spans: Vec::new(),
        }
    }

    fn lit(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn copy(&mut self, range: TextRange) {
        let (start, end) = (usize::from(range.start()), usize::from(range.end()));
        if let Some(copied) = self
            .source
            .get(start - self.source_base..end - self.source_base)
        {
            self.spans.push(CopiedSpan {
                synthetic: self.text.len(),
                source: start,
                len: copied.len(),
            });
            self.text.push_str(copied);
        }
    }

    fn finish(mut self, fits: bool, anchor: SyntaxNode) -> Option<Expansion> {
        self.text.push_str("\n}\n");
        let file = ra_ap_syntax::SourceFile::parse(&self.text, ra_ap_syntax::Edition::Edition2024);
        (fits && file.errors().is_empty()).then(|| Expansion {
            root: file.syntax_node(),
            anchor,
            spans: self.spans,
            origin: self.origin,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Body, ast, expand};
    use ra_ap_syntax::ast::AstNode as _;

    fn expanded(src: &str) -> Option<String> {
        let root = crate::lint::parse(src);
        let mac = root.descendants().find_map(ast::MacroCall::cast)?;
        match expand(&mac, None) {
            Body::Parsed(expansion) => Some(expansion.root.text().to_string()),
            Body::Opaque | Body::Unanalyzable(_) => None,
        }
    }

    #[test]
    fn select_arms_become_awaited_futures() {
        let src = "async fn f() { tokio::select! { biased; Some(v) = rx.recv(), if ok => { go(v) } _ = a == b => x, else => break } }";
        let text = expanded(src).unwrap_or_default();
        assert!(text.contains("(rx.recv()).await;"), "{text}");
        assert!(text.contains("if ok {}"), "{text}");
        assert!(text.contains("(a == b).await;"), "{text}");
        assert!(text.contains("{ break };"), "{text}");
    }

    #[test]
    fn offsets_map_back_to_the_source() {
        let src = "async fn f() { join!(a(), b()); }";
        let root = crate::lint::parse(src);
        let mapped =
            root.descendants()
                .find_map(ast::MacroCall::cast)
                .and_then(|mac| match expand(&mac, None) {
                    Body::Parsed(expansion) => {
                        let call = expansion
                            .root
                            .descendants()
                            .filter_map(ast::CallExpr::cast)
                            .last()?;
                        Some(expansion.map(call.syntax().text_range().start().into()))
                    }
                    Body::Opaque | Body::Unanalyzable(_) => None,
                });
        assert_eq!(
            mapped,
            src.find("b()"),
            "b() maps back to its source offset"
        );
    }

    #[test]
    fn unknown_dsl_is_opaque() {
        assert!(
            expanded("fn f() { json!({ \"a\": 1 }); }").is_none(),
            "json! is not an expression list"
        );
        assert!(
            expanded("fn f() { println!(\"{}\", x); }").is_some(),
            "format args are expressions"
        );
    }
}
