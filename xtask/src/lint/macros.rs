//! Macro bodies are opaque token trees to the parser. Bodies with a known shape are rebuilt as
//! ordinary Rust and reparsed, so rules see real AST nodes; offsets map back to the source.

use ra_ap_syntax::ast::{self, AstNode as _};
use ra_ap_syntax::{NodeOrToken, SyntaxElement, SyntaxKind, SyntaxNode, TextRange};

pub struct Expansion {
    pub root: SyntaxNode,
    spans: Vec<(usize, usize, usize)>,
    origin: usize,
}

impl Expansion {
    pub fn map(&self, offset: usize) -> usize {
        self.spans
            .iter()
            .find(|(syn, _, len)| (*syn..syn + len).contains(&offset))
            .map_or(self.origin, |(syn, src, _)| src + (offset - syn))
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
pub fn expand(mac: &ast::MacroCall) -> Body {
    let name = mac
        .path()
        .and_then(|p| p.segment())
        .and_then(|s| s.name_ref())
        .map(|n| n.text().to_owned())
        .unwrap_or_default();
    let Some(tt) = mac.token_tree() else {
        return Body::Opaque;
    };
    let els = Elements::new(tt.syntax());
    let origin = mac.syntax().text_range().start().into();
    let mut b = Builder::new(tt.syntax(), origin);
    let (ok, dsl) = match name.as_str() {
        "select" | "select_biased" => (select(&els, &mut b), Some("select")),
        "join" | "try_join" => (join(&els, &mut b), Some("join")),
        _ => {
            b.lit("[");
            if let Some(r) = els.range(0, els.len()) {
                b.copy(r);
            }
            b.lit("];");
            (true, None)
        }
    };
    match (b.finish(ok), dsl) {
        (Some(exp), _) => Body::Parsed(exp),
        (None, Some(dsl)) => Body::Unanalyzable(dsl),
        (None, None) => Body::Opaque,
    }
}

/// Top-level elements of a token tree, delimiters and trivia removed. The lexer splits multi-char
/// punctuation (`=>` is `=` `>`), so adjacency decides what was one operator.
struct Elements(Vec<SyntaxElement>);

impl Elements {
    fn new(tt: &SyntaxNode) -> Self {
        let els: Vec<SyntaxElement> = tt
            .children_with_tokens()
            .filter(|e| !matches!(e.kind(), SyntaxKind::WHITESPACE | SyntaxKind::COMMENT))
            .collect();
        let delim = |e: Option<&SyntaxElement>| {
            e.is_some_and(|e| {
                matches!(
                    e.kind(),
                    SyntaxKind::L_PAREN
                        | SyntaxKind::R_PAREN
                        | SyntaxKind::L_CURLY
                        | SyntaxKind::R_CURLY
                        | SyntaxKind::L_BRACK
                        | SyntaxKind::R_BRACK
                )
            })
        };
        let start = usize::from(delim(els.first()));
        let end = els.len() - usize::from(els.len() > start && delim(els.last()));
        Self(els.get(start..end).map(<[_]>::to_vec).unwrap_or_default())
    }

    const fn len(&self) -> usize {
        self.0.len()
    }

    fn text(&self, i: usize) -> Option<String> {
        match self.0.get(i)? {
            NodeOrToken::Token(t) => Some(t.text().to_owned()),
            NodeOrToken::Node(_) => None,
        }
    }

    fn is(&self, i: usize, s: &str) -> bool {
        self.text(i).as_deref() == Some(s)
    }

    fn joint(&self, i: usize) -> bool {
        match (self.0.get(i), self.0.get(i + 1)) {
            (Some(a), Some(b)) => a.text_range().end() == b.text_range().start(),
            _ => false,
        }
    }

    fn fat_arrow(&self, i: usize) -> bool {
        self.is(i, "=") && self.is(i + 1, ">") && self.joint(i)
    }

    fn lone_eq(&self, i: usize) -> bool {
        let glued_after = self.joint(i) && (self.is(i + 1, "=") || self.is(i + 1, ">"));
        let glued_before = i.checked_sub(1).is_some_and(|p| {
            self.joint(p)
                && ["=", "!", "<", ">", "+", "-", "*", "/", "%", "^", "&", "|"]
                    .iter()
                    .any(|op| self.is(p, op))
        });
        self.is(i, "=") && !glued_after && !glued_before
    }

    fn brace_group(&self, i: usize) -> bool {
        self.0.get(i).is_some_and(|e| {
            e.as_node()
                .and_then(SyntaxNode::first_token)
                .is_some_and(|t| t.kind() == SyntaxKind::L_CURLY)
        })
    }

    fn range(&self, from: usize, to: usize) -> Option<TextRange> {
        let first = self.0.get(from)?;
        let last = self.0.get(to.checked_sub(1)?)?;
        (from < to).then(|| TextRange::new(first.text_range().start(), last.text_range().end()))
    }

    fn find(&self, from: usize, to: usize, pred: impl Fn(usize) -> bool) -> Option<usize> {
        (from..to.min(self.len())).find(|&i| pred(i))
    }
}

fn skip_biased(els: &Elements) -> usize {
    if els.is(0, "biased") && els.is(1, ";") {
        2
    } else {
        0
    }
}

fn select(els: &Elements, out: &mut Builder) -> bool {
    let count = els.len();
    let mut pos = skip_biased(els);
    while pos < count {
        let Some(sep) = els.find(pos, count, |at| els.fat_arrow(at) || els.lone_eq(at)) else {
            return false;
        };
        let arrow = if els.fat_arrow(sep) {
            sep
        } else {
            let Some(arrow) = els.find(sep + 1, count, |at| els.fat_arrow(at)) else {
                return false;
            };
            let guard = els.find(sep + 1, arrow, |at| els.is(at, ",") && els.is(at + 1, "if"));
            let Some(fut) = els.range(sep + 1, guard.unwrap_or(arrow)) else {
                return false;
            };
            out.lit("(");
            out.copy(fut);
            out.lit(").await;\n");
            if let Some(guard) = guard {
                let Some(cond) = els.range(guard + 2, arrow) else {
                    return false;
                };
                out.lit("if ");
                out.copy(cond);
                out.lit(" {}\n");
            }
            arrow
        };
        let body = arrow + 2;
        // tokio and futures try `$handle:block` before `$handle:expr`, so a block ends the arm.
        let end = if els.brace_group(body) {
            body + 1
        } else {
            els.find(body, count, |at| els.is(at, ",")).unwrap_or(count)
        };
        let Some(handler) = els.range(body, end) else {
            return false;
        };
        out.lit("{ ");
        out.copy(handler);
        out.lit(" };\n");
        pos = end + usize::from(els.is(end, ","));
    }
    true
}

fn join(els: &Elements, out: &mut Builder) -> bool {
    let count = els.len();
    let mut pos = skip_biased(els);
    while pos < count {
        let end = els.find(pos, count, |at| els.is(at, ",")).unwrap_or(count);
        if let Some(item) = els.range(pos, end) {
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
    spans: Vec<(usize, usize, usize)>,
}

impl Builder {
    fn new(tt: &SyntaxNode, origin: usize) -> Self {
        Self {
            source: tt.text().to_string(),
            source_base: tt.text_range().start().into(),
            origin,
            text: "async fn _expansion() {\n".to_owned(),
            spans: Vec::new(),
        }
    }

    fn lit(&mut self, s: &str) {
        self.text.push_str(s);
    }

    fn copy(&mut self, r: TextRange) {
        let (start, end) = (usize::from(r.start()), usize::from(r.end()));
        let rel = start - self.source_base..end - self.source_base;
        if let Some(s) = self.source.get(rel) {
            self.spans.push((self.text.len(), start, s.len()));
            self.text.push_str(s);
        }
    }

    fn finish(mut self, ok: bool) -> Option<Expansion> {
        self.text.push_str("\n}\n");
        let file = ra_ap_syntax::SourceFile::parse(&self.text, ra_ap_syntax::Edition::Edition2024);
        (ok && file.errors().is_empty()).then(|| Expansion {
            root: file.syntax_node(),
            spans: self.spans,
            origin: self.origin,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expanded(src: &str) -> Option<String> {
        let root = crate::lint::parse(src);
        let mac = root.descendants().find_map(ast::MacroCall::cast)?;
        match expand(&mac) {
            Body::Parsed(e) => Some(e.root.text().to_string()),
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
        let at = root
            .descendants()
            .find_map(ast::MacroCall::cast)
            .and_then(|mac| match expand(&mac) {
                Body::Parsed(exp) => {
                    let call = exp
                        .root
                        .descendants()
                        .filter_map(ast::CallExpr::cast)
                        .last()?;
                    Some(exp.map(call.syntax().text_range().start().into()))
                }
                Body::Opaque | Body::Unanalyzable(_) => None,
            });
        assert_eq!(at, src.find("b()"), "b() maps back to its source offset");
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
