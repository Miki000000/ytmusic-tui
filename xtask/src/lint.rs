use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use ra_ap_syntax::{
    Edition, NodeOrToken, SourceFile, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, WalkEvent,
};

mod blocking;
mod macros;
mod paths;
mod policy;
mod ui_state;

pub use policy::Project;

pub const RULES: [&str; 11] = [
    "comment-without-why",
    "redundant-doc",
    "redundant-comment",
    "commented-out-code",
    "todo-marker",
    "blocking-in-async",
    "forbidden-error-types",
    "credential-file-mode",
    "playback-cookies",
    "state-boundary",
    "ui-state-write",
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

/// Pinned rather than `Edition::CURRENT` so a `ra_ap_syntax` bump cannot change results.
pub fn parse(text: &str) -> SyntaxNode {
    SourceFile::parse(text, Edition::Edition2024).syntax_node()
}

pub fn lint_source(path: &Path, text: &str, project: &Project) -> Vec<Diag> {
    let mut cx = Cx::new(text);
    let root = parse(text);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    comments(&mut cx, &root, stem);
    let uses = paths::Uses::new(&root);
    blocking::check(&mut cx, &root, &uses);
    policy::check(&mut cx, path, &root, &uses, project);
    cx.finish()
}

type DocKey = (usize, bool);
type DocBlock = (SyntaxNode, Vec<(usize, String)>);

pub struct Cx<'a> {
    text: &'a str,
    line_starts: Vec<usize>,
    diags: Vec<Diag>,
    allows: BTreeSet<(usize, &'static str)>,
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
            allows: BTreeSet::new(),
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

    pub fn at(&mut self, offset: usize, rule: &'static str, msg: String) {
        let line = self.line_of(offset);
        self.diag(line, rule, msg);
    }

    fn allow(&mut self, line: usize, comment: &str) {
        let spec = comment.split_once("lint-allow(").map_or("", |(_, s)| s);
        let rule = spec.split(')').next().unwrap_or_default();
        let reason = spec.split_once("):").map_or("", |(_, r)| r.trim());
        match RULES.iter().find(|r| **r == rule) {
            Some(r) if !reason.is_empty() => self.allows.extend([(line, *r)]),
            _ => self.diag(
                line,
                "lint-allow",
                "expected `// lint-allow(<known rule>): <reason>`".into(),
            ),
        }
    }

    fn finish(mut self) -> Vec<Diag> {
        let allows = std::mem::take(&mut self.allows);
        let covers = |&(line, rule): &(usize, &str), d: &Diag| {
            d.rule == rule && (d.line == line || d.line == line + 1)
        };
        for allow in &allows {
            if !self.diags.iter().any(|d| covers(allow, d)) {
                self.diag(
                    allow.0,
                    "lint-allow",
                    format!("`lint-allow({})` suppresses nothing; remove it", allow.1),
                );
            }
        }
        self.diags
            .retain(|d| d.rule == "lint-allow" || !allows.iter().any(|a| covers(a, d)));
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

fn restating_clause(prose: &str, known: &HashSet<String>) -> bool {
    prose
        .split(['.', ',', ';', ':', '(', ')', '`'])
        .any(|clause| prose_words(clause).len() >= 2 && all_covered(clause, known))
}

const WHY_RULE: &str = "comment-without-why";
const WHY_MSG: &str = "comments state why, never what or how: give the reason (because, since, so, otherwise, unless) or delete it";
const WHY_WORDS: [&str; 5] = ["because", "since", "so", "otherwise", "unless"];

fn states_why(prose: &str) -> bool {
    words(prose).iter().any(|w| WHY_WORDS.contains(&w.as_str()))
        || prose.to_lowercase().contains("in case")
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
        .filter(is_comment)
    {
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
        if all_covered(&prose, &known) || restating_clause(&prose, &known) {
            cx.diag(
                lines.first().map_or(1, |l| l.0),
                "redundant-doc",
                format!("doc restates the item name: `{}`", prose.trim()),
            );
        } else if !states_why(&prose) {
            cx.diag(lines.first().map_or(1, |l| l.0), WHY_RULE, WHY_MSG.into());
        }
    }
    plain_groups(cx, plain);
}

fn header_idents(node: &SyntaxNode) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut it = node.preorder_with_tokens();
    while let Some(ev) = it.next() {
        let WalkEvent::Enter(el) = ev else { continue };
        match el {
            NodeOrToken::Node(n) if n != *node && skipped_in_header(n.kind()) => {
                it.skip_subtree();
            }
            NodeOrToken::Token(t) if t.kind() == SyntaxKind::IDENT => out.extend(stems(t.text())),
            NodeOrToken::Node(_) | NodeOrToken::Token(_) => {}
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
        let (Some(head), Some(tail)) = (g.first(), g.last()) else {
            continue;
        };
        let (first, trailing, last) = (head.0, head.1, tail.0);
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
        let has_code = !code.trim().is_empty() && !code.trim_start().starts_with("//");
        let known: HashSet<String> = stems(
            &OPERATOR_WORDS
                .iter()
                .fold(code, |c, (op, w)| c.replace(op, w)),
        )
        .into_iter()
        .collect();
        if has_code && all_covered(&body, &known) {
            cx.diag(
                first,
                "redundant-comment",
                format!("comment restates the code: `{body}`"),
            );
        } else if !states_why(&body) {
            cx.diag(first, WHY_RULE, WHY_MSG.into());
        }
    }
}

/// `// done;` parses as a statement, so bare words alone do not count as code.
fn looks_like_code(body: &str) -> bool {
    let body = body.trim();
    if !(body.ends_with(';') || body.ends_with('}')) {
        return false;
    }
    let parses = |src: &str| {
        let file = SourceFile::parse(src, Edition::Edition2024);
        file.errors().is_empty().then(|| file.syntax_node())
    };
    if let Some(root) = parses(body) {
        return root.children().next().is_some();
    }
    parses(&format!("fn _w() {{\n{body}\n}}"))
        .and_then(|root| {
            root.descendants()
                .find(|n| n.kind() == SyntaxKind::STMT_LIST)
        })
        .is_some_and(|stmts| stmts.descendants().any(|n| is_code_only(n.kind())))
}

const fn is_code_only(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::CALL_EXPR
            | SyntaxKind::METHOD_CALL_EXPR
            | SyntaxKind::MACRO_CALL
            | SyntaxKind::LET_STMT
            | SyntaxKind::BIN_EXPR
            | SyntaxKind::FIELD_EXPR
            | SyntaxKind::INDEX_EXPR
            | SyntaxKind::REF_EXPR
            | SyntaxKind::TRY_EXPR
            | SyntaxKind::AWAIT_EXPR
            | SyntaxKind::RETURN_EXPR
            | SyntaxKind::IF_EXPR
            | SyntaxKind::MATCH_EXPR
            | SyntaxKind::FOR_EXPR
            | SyntaxKind::WHILE_EXPR
            | SyntaxKind::LOOP_EXPR
            | SyntaxKind::CLOSURE_EXPR
            | SyntaxKind::FN
            | SyntaxKind::STRUCT
            | SyntaxKind::ENUM
            | SyntaxKind::IMPL
            | SyntaxKind::USE
    )
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn rules_at(path: &str, src: &str) -> Vec<&'static str> {
        lint_source(Path::new(path), src, &Project::default())
            .iter()
            .map(|d| d.rule)
            .collect()
    }

    pub fn rules(src: &str) -> Vec<&'static str> {
        rules_at("queue.rs", src)
    }

    pub fn clean(src: &str) {
        assert_eq!(rules(src), Vec::<&str>::new(), "{src}");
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
            "struct S {\n    /// Char index, since input may hold multibyte chars.\n    cursor: usize,\n}",
            "struct S {\n    /// Percent, because mpv takes 0..=100.\n    volume: u8,\n}",
            "/// Blocks until the device is ready, so call it off the UI thread.\nfn open() {}",
        ] {
            clean(src);
        }
    }

    #[test]
    fn redundant_doc_flags_a_restating_clause() {
        assert_eq!(
            rules("/// The play queue, oldest first.\nstruct PlayQueue {}"),
            ["redundant-doc"]
        );
        assert_eq!(
            rules("/// Draws the frame; skipped while minimized.\nfn draw_frame() {}"),
            ["redundant-doc"]
        );
        clean("/// Capped at 500, since mpv slows down past that.\nstruct PlayQueue {}");
    }

    #[test]
    fn module_doc_uses_file_stem() {
        assert_eq!(rules("//! Queue.\nfn f() {}"), ["redundant-doc"]);
        clean("//! Shared with the audio thread, so writers never block.\nfn f() {}");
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
        clean("fn f() {\n    // mpv reports seconds, so scale to ms\n    let t = secs * 1000;\n}");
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
        clean("fn f() {\n    // Retry, since the API flakes under load.\n    g();\n}");
        assert_eq!(
            rules("fn f() {\n    // done;\n    g();\n}"),
            ["comment-without-why"]
        );
    }

    #[test]
    fn todo_marker() {
        assert_eq!(rules("// TODO: later, since x\nfn f() {}"), ["todo-marker"]);
        assert_eq!(
            rules("/// FIXME later because x\nfn f() {}"),
            ["todo-marker"]
        );
        clean("// todo list view first, since users land there\nfn f() {}");
    }

    #[test]
    fn comments_must_state_why() {
        for src in [
            "fn f() {\n    // parse the header\n    g();\n}",
            "/// Char index into input, not a byte offset.\nstruct Cursor;",
            "//! Ring buffer shared with the audio thread.\nfn f() {}",
            "fn f() {\n    // anything else is ignored\n    g();\n}",
        ] {
            assert_eq!(rules(src), ["comment-without-why"], "{src}");
        }
        clean(
            "fn f() {\n    // yt-dlp exits 1 on the homepage URL, so its status is ignored\n    g();\n}",
        );
        clean("/// Char index, since `input` may hold multibyte chars.\nstruct Cursor;");
    }

    #[test]
    fn escapes_need_a_reason() {
        clean("// lint-allow(todo-marker): tracked upstream\n// TODO: x, because y\nfn f() {}");
        assert_eq!(
            rules("// lint-allow(todo-marker)\n// TODO: x, because y\nfn f() {}"),
            ["lint-allow", "todo-marker"]
        );
        assert_eq!(rules("// lint-allow(nope): why\nfn f() {}"), ["lint-allow"]);
    }

    #[test]
    fn unused_escape_is_flagged() {
        assert_eq!(
            rules("// lint-allow(todo-marker): stale\nfn f() {}"),
            ["lint-allow"]
        );
    }
}
