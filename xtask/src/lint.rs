use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use ra_ap_syntax::{
    Edition, NodeOrToken, SourceFile, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, WalkEvent,
};

pub const RULES: [&str; 7] = [
    "redundant-doc",
    "redundant-comment",
    "commented-out-code",
    "todo-marker",
    "blocking-in-async",
    "forbidden-error-types",
    "no-mod-rs",
];

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Diag {
    pub line: usize,
    pub rule: &'static str,
    pub msg: String,
}

const STOPWORDS: &[&str] = &[
    "the", "a", "an", "of", "for", "to", "this", "that", "returns", "return", "get", "gets", "set",
    "sets", "is", "are", "new", "create", "creates", "and", "or", "in", "on", "with", "by", "from",
    "as", "it", "its", "be", "one",
];
// Words that describe the kind of item rather than carry information.
const GENERIC: &[&str] = &[
    "mode", "kind", "type", "state", "info", "data", "value", "struct", "enum", "field", "variant",
    "function", "method", "trait", "module", "item", "default", "instance", "helper",
];
const MARKERS: [&str; 4] = ["TODO", "FIXME", "XXX", "HACK"];
const OPERATOR_WORDS: [(&str, &str); 7] = [
    ("+=", " increment add "),
    ("-=", " decrement subtract "),
    ("==", " equal equals compare "),
    ("!=", " not equal "),
    ("&&", " and "),
    ("||", " or "),
    ("!", " not "),
];

pub fn lint_source(path: &Path, text: &str) -> Vec<Diag> {
    let mut cx = Cx::new(text);
    if path.file_name().is_some_and(|n| n == "mod.rs") {
        cx.diag(
            1,
            "no-mod-rs",
            "use `foo.rs` + `foo/bar.rs`, never `mod.rs`".into(),
        );
    }
    let root = SourceFile::parse(text, Edition::CURRENT).syntax_node();
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    comments(&mut cx, &root, stem);
    code(&mut cx, &root);
    cx.finish()
}

type DocKey = (usize, bool);
type DocBlock = (SyntaxNode, Vec<(usize, String)>);

struct Cx<'a> {
    text: &'a str,
    line_starts: Vec<usize>,
    diags: Vec<Diag>,
    allows: HashSet<(usize, &'static str)>,
}

impl<'a> Cx<'a> {
    fn new(text: &'a str) -> Self {
        let line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        Self {
            text,
            line_starts,
            diags: Vec::new(),
            allows: HashSet::new(),
        }
    }

    fn line_of(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|&s| s <= offset)
    }

    fn line_text(&self, line: usize) -> &'a str {
        let start = self
            .line_starts
            .get(line - 1)
            .copied()
            .unwrap_or(self.text.len());
        let end = self
            .line_starts
            .get(line)
            .copied()
            .unwrap_or(self.text.len());
        self.text.get(start..end).unwrap_or_default()
    }

    fn diag(&mut self, line: usize, rule: &'static str, msg: String) {
        self.diags.push(Diag { line, rule, msg });
    }

    fn at(&mut self, offset: usize, rule: &'static str, msg: String) {
        let line = self.line_of(offset);
        self.diag(line, rule, msg);
    }

    /// Records a `lint-allow` escape: it suppresses its rule on its own line and the next.
    fn allow(&mut self, line: usize, comment: &str) {
        let spec = comment.split_once("lint-allow(").map_or("", |(_, s)| s);
        let rule = spec.split(')').next().unwrap_or_default();
        let reason = spec.split_once("):").map_or("", |(_, r)| r.trim());
        match RULES.iter().find(|r| **r == rule) {
            Some(r) if !reason.is_empty() => {
                self.allows.insert((line, *r));
                self.allows.insert((line + 1, *r));
            }
            _ => self.diag(
                line,
                "lint-allow",
                "expected `// lint-allow(<known rule>): <reason>`".into(),
            ),
        }
    }

    fn finish(mut self) -> Vec<Diag> {
        let allows = std::mem::take(&mut self.allows);
        self.diags.retain(|d| !allows.contains(&(d.line, d.rule)));
        self.diags.sort();
        self.diags.dedup();
        self.diags
    }
}

fn words(s: &str) -> Vec<String> {
    let cs: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    for (i, &c) in cs.iter().enumerate() {
        if !c.is_alphanumeric() {
            out.push(std::mem::take(&mut cur));
            continue;
        }
        let prev = i.checked_sub(1).and_then(|j| cs.get(j)).copied();
        let next = cs.get(i + 1).copied();
        let camel_edge = c.is_uppercase()
            && prev.is_some_and(|p| {
                p.is_lowercase()
                    || p.is_ascii_digit()
                    || (p.is_uppercase() && next.is_some_and(char::is_lowercase))
            });
        if camel_edge {
            out.push(std::mem::take(&mut cur));
        }
        cur.extend(c.to_lowercase());
    }
    out.push(cur);
    out.retain(|w| !w.is_empty());
    out
}

fn stem(w: &str) -> &str {
    let base = ["ing", "ed", "es", "s"]
        .iter()
        .find_map(|suf| w.strip_suffix(suf).filter(|r| r.len() >= 3))
        .unwrap_or(w);
    base.strip_suffix('e')
        .filter(|r| r.len() >= 3)
        .unwrap_or(base)
}

fn stems(s: &str) -> Vec<String> {
    words(s).iter().map(|w| stem(w).to_owned()).collect()
}

/// Content words of prose: stopwords and generic item-kind nouns removed.
fn prose_words(s: &str) -> Vec<String> {
    words(s)
        .into_iter()
        .filter(|w| !STOPWORDS.contains(&w.as_str()) && !GENERIC.contains(&w.as_str()))
        .map(|w| stem(&w).to_owned())
        .collect()
}

fn all_covered(prose: &str, known: &HashSet<String>) -> bool {
    prose.chars().any(char::is_alphanumeric) && prose_words(prose).iter().all(|w| known.contains(w))
}

fn is_comment(t: &SyntaxToken) -> bool {
    matches!(
        t.kind(),
        SyntaxKind::COMMENT | SyntaxKind::OUTER_DOC_COMMENT | SyntaxKind::INNER_DOC_COMMENT
    )
}

fn comments(cx: &mut Cx<'_>, root: &SyntaxNode, stem_name: &str) {
    let mut docs: BTreeMap<DocKey, DocBlock> = BTreeMap::new();
    let mut plain: Vec<(usize, bool, String)> = Vec::new();
    for tok in root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
    {
        if !is_comment(&tok) {
            continue;
        }
        let raw = tok.text();
        let off: usize = tok.text_range().start().into();
        let line = cx.line_of(off);
        if let Some(m) = raw
            .split(|c: char| !c.is_alphanumeric())
            .find(|w| MARKERS.contains(w))
        {
            cx.diag(line, "todo-marker", format!("`{m}` marker in comment"));
        }
        let is_doc = raw.starts_with("///") && !raw.starts_with("////")
            || raw.starts_with("//!")
            || raw.starts_with("/**") && !raw.starts_with("/***") && raw != "/**/"
            || raw.starts_with("/*!");
        if is_doc {
            let Some(parent) = tok.parent().and_then(|d| d.parent()) else {
                continue;
            };
            let inner = raw.starts_with("//!") || raw.starts_with("/*!");
            let content = raw
                .trim_start_matches(['/', '*', '!'])
                .trim_end_matches(['*', '/']);
            let key = (parent.text_range().start().into(), inner);
            docs.entry(key)
                .or_insert_with(|| (parent, Vec::new()))
                .1
                .push((line, content.into()));
        } else if raw.starts_with("//") && raw.contains("lint-allow(") {
            cx.allow(line, raw);
        } else if raw.starts_with("//") {
            let before = cx.text.get(..off).unwrap_or_default();
            let trailing = before
                .rsplit('\n')
                .next()
                .is_some_and(|l| !l.trim().is_empty());
            plain.push((
                line,
                trailing,
                raw.trim_start_matches('/').trim().to_owned(),
            ));
        }
    }
    for ((_, inner), (parent, lines)) in docs {
        let target = if inner && parent.kind() != SyntaxKind::SOURCE_FILE {
            parent.parent().unwrap_or(parent)
        } else {
            parent
        };
        let known = if target.kind() == SyntaxKind::SOURCE_FILE {
            stems(stem_name).into_iter().collect()
        } else {
            header_idents(&target)
        };
        let prose = lines
            .iter()
            .map(|(_, c)| c.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if all_covered(&prose, &known) {
            cx.diag(
                lines.first().map_or(1, |l| l.0),
                "redundant-doc",
                format!("doc restates the item name: `{}`", prose.trim()),
            );
        }
    }
    plain_groups(cx, plain);
}

fn header_idents(node: &SyntaxNode) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut it = node.preorder_with_tokens();
    while let Some(ev) = it.next() {
        match ev {
            WalkEvent::Enter(NodeOrToken::Node(n)) if n != *node && skipped_in_header(n.kind()) => {
                it.skip_subtree();
            }
            WalkEvent::Enter(NodeOrToken::Token(t)) if t.kind() == SyntaxKind::IDENT => {
                out.extend(stems(t.text()));
            }
            _ => {}
        }
    }
    out
}

const fn skipped_in_header(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::BLOCK_EXPR
            | SyntaxKind::ASSOC_ITEM_LIST
            | SyntaxKind::ITEM_LIST
            | SyntaxKind::ATTR
    )
}

fn plain_groups(cx: &mut Cx<'_>, plain: Vec<(usize, bool, String)>) {
    let mut groups: Vec<Vec<(usize, bool, String)>> = Vec::new();
    for c in plain {
        match groups.last_mut() {
            Some(g) if !c.1 && g.last().is_some_and(|p| !p.1 && p.0 + 1 == c.0) => g.push(c),
            _ => groups.push(vec![c]),
        }
    }
    for g in groups {
        let (first, trailing) = (g[0].0, g[0].1);
        let last = g[g.len() - 1].0;
        let body = g
            .iter()
            .map(|c| c.2.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if looks_like_code(&body) {
            cx.diag(
                first,
                "commented-out-code",
                "comment parses as Rust code; delete it".into(),
            );
            continue;
        }
        let code = if trailing {
            let line = cx.line_text(first);
            line.split_once("//").map_or(line, |(c, _)| c).to_owned()
        } else {
            cx.line_text(last + 1).to_owned()
        };
        if code.trim().is_empty() || code.trim_start().starts_with("//") {
            continue;
        }
        let known: HashSet<String> = stems(
            &OPERATOR_WORDS
                .iter()
                .fold(code, |c, (op, w)| c.replace(op, w)),
        )
        .into_iter()
        .collect();
        if all_covered(&body, &known) {
            cx.diag(
                first,
                "redundant-comment",
                format!("comment restates the code: `{body}`"),
            );
        }
    }
}

fn looks_like_code(body: &str) -> bool {
    let body = body.trim();
    if !(body.ends_with(';') || body.ends_with('}')) {
        return false;
    }
    let ok = |src: &str| SourceFile::parse(src, Edition::CURRENT).errors().is_empty();
    ok(body) || ok(&format!("fn _w() {{\n{body}\n}}"))
}

fn code(cx: &mut Cx<'_>, root: &SyntaxNode) {
    let std_names = std_imports(root);
    for node in root.descendants() {
        let offset = node.text_range().start().into();
        match node.kind() {
            SyntaxKind::FN | SyntaxKind::BLOCK_EXPR | SyntaxKind::CLOSURE_EXPR
                if is_async(&node) =>
            {
                blocking_calls(cx, &node, &std_names);
            }
            SyntaxKind::PATH_SEGMENT if first_token_is(&node, "Box") && boxes_dyn_error(&node) => {
                cx.at(
                    offset,
                    "forbidden-error-types",
                    "`Box<dyn Error>`: use color_eyre::Report".into(),
                );
            }
            _ => {}
        }
    }
    for tok in root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
    {
        if tok.kind() == SyntaxKind::IDENT && tok.text() == "anyhow" {
            cx.at(
                tok.text_range().start().into(),
                "forbidden-error-types",
                "`anyhow`: use color_eyre".into(),
            );
        }
    }
}

fn first_token_is(node: &SyntaxNode, name: &str) -> bool {
    node.first_token().is_some_and(|t| t.text() == name)
}

fn is_async(node: &SyntaxNode) -> bool {
    node.children_with_tokens()
        .any(|e| e.kind() == SyntaxKind::ASYNC_KW)
}

fn boxes_dyn_error(segment: &SyntaxNode) -> bool {
    segment
        .descendants()
        .find(|n| n.kind() == SyntaxKind::DYN_TRAIT_TYPE)
        .and_then(|dy| dy.descendants().find(|n| n.kind() == SyntaxKind::PATH))
        .and_then(|p| p.last_token())
        .is_some_and(|t| t.text() == "Error")
}

/// Names brought into scope by `use std::...` (tokio paths excluded), e.g. `fs`, `Command`.
fn std_imports(root: &SyntaxNode) -> HashSet<String> {
    root.descendants()
        .filter(|n| n.kind() == SyntaxKind::USE)
        .filter(|n| {
            n.descendants_with_tokens()
                .filter_map(SyntaxElement::into_token)
                .any(|t| t.text() == "std")
        })
        .flat_map(|n| {
            n.descendants_with_tokens()
                .filter_map(SyntaxElement::into_token)
                .collect::<Vec<_>>()
        })
        .filter(|t| t.kind() == SyntaxKind::IDENT)
        .map(|t| t.text().to_owned())
        .collect()
}

fn blocking_calls(cx: &mut Cx<'_>, root: &SyntaxNode, std_names: &HashSet<String>) {
    let mut it = root.preorder();
    while let Some(ev) = it.next() {
        let WalkEvent::Enter(n) = ev else { continue };
        // Sync closures and nested fns are the sanctioned home for blocking work (spawn_blocking).
        if n != *root
            && matches!(n.kind(), SyntaxKind::FN | SyntaxKind::CLOSURE_EXPR)
            && !is_async(&n)
        {
            it.skip_subtree();
            continue;
        }
        let what = match n.kind() {
            SyntaxKind::CALL_EXPR => n
                .first_child()
                .filter(|c| c.kind() == SyntaxKind::PATH_EXPR)
                .and_then(|c| {
                    blocking_path(
                        &c.text().to_string().replace(char::is_whitespace, ""),
                        std_names,
                    )
                }),
            SyntaxKind::METHOD_CALL_EXPR => blocking_method(&n),
            _ => None,
        };
        if let Some(what) = what {
            cx.at(
                n.text_range().start().into(),
                "blocking-in-async",
                format!("blocking `{what}` inside async code"),
            );
        }
    }
}

fn blocking_path(path: &str, std_names: &HashSet<String>) -> Option<String> {
    let segs: Vec<&str> = path.split("::").collect();
    let segs = match segs.as_slice() {
        ["std", rest @ ..] => rest,
        [first, ..] if std_names.contains(*first) => segs.as_slice(),
        _ => return None,
    };
    let blocking = matches!(
        segs,
        ["fs" | "Command", ..]
            | ["thread", "sleep"]
            | ["sleep" | "stdin"]
            | ["io", "stdin"]
            | ["process", "Command", ..]
    ) || segs.last() == Some(&"block_on");
    blocking.then(|| path.to_owned())
}

fn blocking_method(call: &SyntaxNode) -> Option<String> {
    let name = call
        .children()
        .find(|c| c.kind() == SyntaxKind::NAME_REF)?
        .text()
        .to_string();
    let awaited = call
        .parent()
        .is_some_and(|p| p.kind() == SyntaxKind::AWAIT_EXPR);
    let blocking = name == "block_on"
        || (!awaited && matches!(name.as_str(), "recv" | "recv_timeout" | "blocking_recv"));
    blocking.then(|| format!(".{name}()"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(src: &str) {
        assert_eq!(rules(src), Vec::<&str>::new(), "{src}");
    }

    fn rules(src: &str) -> Vec<&'static str> {
        lint_source(Path::new("queue.rs"), src)
            .iter()
            .map(|d| d.rule)
            .collect()
    }

    #[test]
    fn redundant_doc_flags_restatements() {
        for src in [
            "/// The play queue.\nstruct Queue { play: u8 }",
            "/// Draw one frame\nfn draw_frame() {}",
            "/// Repeat mode.\nenum Repeat { Off }",
            "/// Creates a new queue.\nfn new_queue() {}",
        ] {
            assert_eq!(rules(src), ["redundant-doc"], "{src}");
        }
    }

    #[test]
    fn redundant_doc_spares_informative_docs() {
        for src in [
            "struct S {\n    /// Char index into input, not a byte offset.\n    cursor: usize,\n}",
            "struct S {\n    /// 0..=100.\n    volume: u8,\n}",
            "/// Volume in percent.\nfn volume() {}",
            "/// Blocks until the device is ready.\nfn open() {}",
        ] {
            clean(src);
        }
    }

    #[test]
    fn module_doc_uses_file_stem() {
        assert_eq!(rules("//! Queue.\nfn f() {}"), ["redundant-doc"]);
        clean("//! Ring buffer shared with the audio thread.\nfn f() {}");
    }

    #[test]
    fn redundant_comment() {
        assert_eq!(
            rules("fn f() {\n    let mut i = 0;\n    // increment i\n    i += 1;\n}"),
            ["redundant-comment"]
        );
        assert_eq!(
            rules("fn f() { let mut i = 0; i += 1; // increment i\n}"),
            ["redundant-comment"]
        );
        clean("fn f() {\n    // mpv reports seconds, we want ms\n    let t = secs * 1000;\n}");
    }

    #[test]
    fn commented_out_code() {
        assert_eq!(
            rules("fn f() {\n    // let x = foo(1);\n    // bar(x);\n}"),
            ["commented-out-code"]
        );
        assert_eq!(
            rules("// fn old() {\n//     1;\n// }\nfn f() {}"),
            ["commented-out-code"]
        );
        clean("fn f() {\n    // Retry; the API flakes under load.\n    g();\n}");
    }

    #[test]
    fn todo_marker() {
        assert_eq!(rules("// TODO: later\nfn f() {}"), ["todo-marker"]);
        assert_eq!(rules("/// FIXME later\nfn f() {}"), ["todo-marker"]);
        clean("// the todo list view\nfn f() {}");
    }

    #[test]
    fn blocking_in_async() {
        let blocked = [
            "async fn f() { std::thread::sleep(d); }",
            "use std::fs;\nasync fn f() { fs::read(p); }",
            "use std::process::Command;\nasync fn f() { Command::new(\"x\"); }",
            "async fn f() { rx.recv(); }",
            "fn g() { let _ = async { rt.block_on(x) }; }",
            "async fn f() { std::io::stdin(); }",
        ];
        for src in blocked {
            assert_eq!(rules(src), ["blocking-in-async"], "{src}");
        }
        let fine = [
            "fn f() { std::thread::sleep(d); }",
            "use tokio::fs;\nasync fn f() { fs::read(p).await; }",
            "async fn f() { rx.recv().await; }",
            "async fn f() { spawn_blocking(|| std::fs::read(p)); }",
            "async fn f() { tokio::time::sleep(d).await; }",
        ];
        for src in fine {
            clean(src);
        }
    }

    #[test]
    fn forbidden_error_types() {
        for src in [
            "use anyhow::Result;",
            "fn f() -> Result<(), Box<dyn Error>> { Ok(()) }",
            "fn f() -> Result<(), Box<dyn std::error::Error + Send + Sync>> { Ok(()) }",
        ] {
            assert_eq!(rules(src), ["forbidden-error-types"], "{src}");
        }
        clean("fn f() -> color_eyre::Result<()> { Ok(()) }\nfn g(f: Box<dyn Fn()>) {}");
    }

    #[test]
    fn mod_rs_is_flagged() {
        assert_eq!(lint_source(Path::new("src/ui/mod.rs"), "").len(), 1);
    }

    #[test]
    fn escapes_need_a_reason() {
        clean("// lint-allow(todo-marker): tracked upstream\n// TODO: x\nfn f() {}");
        assert_eq!(
            rules("// lint-allow(todo-marker)\n// TODO: x\nfn f() {}"),
            ["lint-allow", "todo-marker"]
        );
        assert_eq!(rules("// lint-allow(nope): why\nfn f() {}"), ["lint-allow"]);
    }
}
