use std::collections::{BTreeMap, HashSet};

use ra_ap_syntax::{
    Edition, NodeOrToken, SourceFile, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, WalkEvent,
};

use super::Cx;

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
const WHY_WORDS: [&str; 5] = ["because", "since", "so", "otherwise", "unless"];
/// A comment that opens with one of these states its reason by convention (a safety argument,
/// a known limit, a measured cost, an invariant), so it needs no `because`.
const REASON_TAGS: [&str; 4] = ["SAFETY:", "shortcut:", "PERF:", "INVARIANT:"];

const WHY_MSG: &str = "comment says what the code does, not why, so it rots when the code changes; delete it, or keep only a reason, constraint or workaround the code cannot show";
const REDUNDANT_COMMENT_MSG: &str = "comment restates the code next to it and will drift from it; delete it, or rename or extract a function so the code explains itself";
const REDUNDANT_DOC_MSG: &str = "doc restates the item's name or signature, so it adds nothing the compiler does not show; delete it, or say what the signature cannot: a reason, constraint or unit";

type DocKey = (usize, bool);
type DocBlock = (SyntaxNode, Vec<(usize, String)>);

struct PlainComment {
    line: usize,
    /// The last line of a `/* */` comment; the same as `line` for `//`.
    end: usize,
    trailing: bool,
    /// Only own-line `//` comments join a group; a `/* */` comment is a group by itself.
    joins: bool,
    text: String,
}

pub fn check(cx: &mut Cx<'_>, root: &SyntaxNode, file_stem: &str) {
    let mut docs: BTreeMap<DocKey, DocBlock> = BTreeMap::new();
    let mut plain = Vec::new();
    for tok in root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .filter(is_comment)
    {
        let raw = tok.text();
        let offset: usize = tok.text_range().start().into();
        let line = cx.line_of(offset);
        if let Some(marker) = raw
            .split(|ch: char| !ch.is_alphanumeric())
            .find(|word| MARKERS.contains(word))
        {
            cx.diag(line, "todo-marker", format!("`{marker}` marks deferred work in a comment, which gets forgotten; finish it now or delete the comment"));
        }
        if is_doc(raw) {
            collect_doc(&mut docs, &tok, line);
        } else if raw.starts_with("//") {
            let trailing = cx
                .source_before(offset)
                .rsplit('\n')
                .next()
                .is_some_and(|before| !before.trim().is_empty());
            if super::is_allow(raw) {
                cx.allow(line, raw, trailing);
                continue;
            }
            let text = raw.trim_start_matches('/').trim().to_owned();
            plain.push(PlainComment {
                line,
                end: line,
                trailing,
                joins: true,
                text,
            });
        } else if raw.starts_with("/*") {
            let trailing = cx
                .source_before(offset)
                .rsplit('\n')
                .next()
                .is_some_and(|before| !before.trim().is_empty());
            plain.push(PlainComment {
                line,
                end: line + raw.matches('\n').count(),
                trailing,
                joins: false,
                text: block_text(raw),
            });
        }
    }
    for ((_, inner), (parent, lines)) in docs {
        check_doc(cx, inner, &parent, &lines, file_stem);
    }
    plain_groups(cx, plain);
}

/// The prose of a `/* */` comment: delimiters and the leading `*` of each line removed.
fn block_text(raw: &str) -> String {
    let inner = raw
        .strip_prefix("/*")
        .and_then(|rest| rest.strip_suffix("*/"))
        .unwrap_or(raw);
    inner
        .lines()
        .map(|line| line.trim().trim_start_matches('*').trim())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_comment(tok: &SyntaxToken) -> bool {
    matches!(
        tok.kind(),
        SyntaxKind::COMMENT | SyntaxKind::OUTER_DOC_COMMENT | SyntaxKind::INNER_DOC_COMMENT
    )
}

fn is_doc(raw: &str) -> bool {
    raw.starts_with("///") && !raw.starts_with("////")
        || raw.starts_with("//!")
        || raw.starts_with("/**") && !raw.starts_with("/***") && raw != "/**/"
        || raw.starts_with("/*!")
}

fn collect_doc(docs: &mut BTreeMap<DocKey, DocBlock>, tok: &SyntaxToken, line: usize) {
    let Some(parent) = tok.parent().and_then(|doc| doc.parent()) else {
        return;
    };
    let raw = tok.text();
    let inner = raw.starts_with("//!") || raw.starts_with("/*!");
    let content = raw
        .trim_start_matches(['/', '*', '!'])
        .trim_end_matches(['*', '/']);
    let key = (parent.text_range().start().into(), inner);
    docs.entry(key)
        .or_insert_with(|| (parent, Vec::new()))
        .1
        .push((line, content.into()));
}

fn check_doc(
    cx: &mut Cx<'_>,
    inner: bool,
    parent: &SyntaxNode,
    lines: &[(usize, String)],
    file_stem: &str,
) {
    let target = if inner && parent.kind() != SyntaxKind::SOURCE_FILE {
        parent.parent().unwrap_or_else(|| parent.clone())
    } else {
        parent.clone()
    };
    let known = if target.kind() == SyntaxKind::SOURCE_FILE {
        stems(file_stem).into_iter().collect()
    } else {
        header_idents(&target)
    };
    let prose = lines
        .iter()
        .map(|(_, text)| text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if all_covered(&prose, &known) {
        cx.diag(
            lines.first().map_or(1, |first| first.0),
            "redundant-doc",
            format!("{REDUNDANT_DOC_MSG} (`{}`)", prose.trim()),
        );
    }
}

pub fn words(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut current = String::new();
    for (index, &ch) in chars.iter().enumerate() {
        if !ch.is_alphanumeric() {
            out.push(std::mem::take(&mut current));
            continue;
        }
        let prev = index
            .checked_sub(1)
            .and_then(|before| chars.get(before))
            .copied();
        let next = chars.get(index + 1).copied();
        let camel_edge = ch.is_uppercase()
            && prev.is_some_and(|before| {
                before.is_lowercase()
                    || before.is_ascii_digit()
                    || (before.is_uppercase() && next.is_some_and(char::is_lowercase))
            });
        if camel_edge {
            out.push(std::mem::take(&mut current));
        }
        current.extend(ch.to_lowercase());
    }
    out.push(current);
    out.retain(|word| !word.is_empty());
    out
}

fn stem(word: &str) -> &str {
    let base = ["ing", "ed", "es", "s"]
        .iter()
        .find_map(|suffix| word.strip_suffix(suffix).filter(|rest| rest.len() >= 3))
        .unwrap_or(word);
    base.strip_suffix('e')
        .filter(|rest| rest.len() >= 3)
        .unwrap_or(base)
}

fn stems(text: &str) -> Vec<String> {
    words(text)
        .iter()
        .map(|word| stem(word).to_owned())
        .collect()
}

fn prose_words(text: &str) -> Vec<String> {
    words(text)
        .into_iter()
        .filter(|word| !STOPWORDS.contains(&word.as_str()) && !GENERIC.contains(&word.as_str()))
        .map(|word| stem(&word).to_owned())
        .collect()
}

fn all_covered(prose: &str, known: &HashSet<String>) -> bool {
    prose.chars().any(char::is_alphanumeric)
        && prose_words(prose).iter().all(|word| known.contains(word))
}

fn states_why(prose: &str) -> bool {
    words(prose)
        .iter()
        .any(|word| WHY_WORDS.contains(&word.as_str()))
        || prose.to_lowercase().contains("in case")
}

fn header_idents(node: &SyntaxNode) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut walk = node.preorder_with_tokens();
    while let Some(event) = walk.next() {
        let WalkEvent::Enter(element) = event else {
            continue;
        };
        match element {
            NodeOrToken::Node(child) if child != *node && skipped_in_header(child.kind()) => {
                walk.skip_subtree();
            }
            NodeOrToken::Token(tok) if tok.kind() == SyntaxKind::IDENT => {
                out.extend(stems(tok.text()));
            }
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

fn plain_groups(cx: &mut Cx<'_>, plain: Vec<PlainComment>) {
    let mut groups: Vec<Vec<PlainComment>> = Vec::new();
    for comment in plain {
        match groups.last_mut() {
            Some(group)
                if comment.joins
                    && !comment.trailing
                    && group.last().is_some_and(|prev| {
                        prev.joins && !prev.trailing && prev.end + 1 == comment.line
                    }) =>
            {
                group.push(comment);
            }
            _ => groups.push(vec![comment]),
        }
    }
    for group in groups {
        check_group(cx, &group);
    }
}

fn check_group(cx: &mut Cx<'_>, group: &[PlainComment]) {
    let (Some(head), Some(tail)) = (group.first(), group.last()) else {
        return;
    };
    let body = group
        .iter()
        .map(|comment| comment.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if looks_like_code(&body) {
        cx.diag(
            head.line,
            "commented-out-code",
            "commented-out code rots and git already keeps it; delete it".into(),
        );
        return;
    }
    let code = if head.trailing {
        let line = cx.line_text(head.line);
        line.split_once("//")
            .map_or(line, |(code, _)| code)
            .to_owned()
    } else {
        cx.line_text(tail.end + 1).to_owned()
    };
    let has_code = !code.trim().is_empty() && !code.trim_start().starts_with("//");
    let known: HashSet<String> = stems(
        &OPERATOR_WORDS
            .iter()
            .fold(code, |text, (op, spelled)| text.replace(op, spelled)),
    )
    .into_iter()
    .collect();
    if has_code && all_covered(&body, &known) {
        cx.diag(
            head.line,
            "redundant-comment",
            format!("{REDUNDANT_COMMENT_MSG} (`{body}`)"),
        );
    } else if !states_why(&body) && !REASON_TAGS.iter().any(|tag| body.starts_with(tag)) {
        cx.diag(head.line, "comment-without-why", WHY_MSG.into());
    }
}

/// `// done;` parses as a statement, so bare words alone do not count as code.
fn looks_like_code(body: &str) -> bool {
    let body = body.trim();
    let parses = |src: &str| {
        let file = SourceFile::parse(src, Edition::Edition2024);
        file.errors().is_empty().then(|| file.syntax_node())
    };
    let terminated = body.ends_with(';') || body.ends_with('}');
    if terminated && let Some(root) = parses(body) {
        return root.children().next().is_some();
    }
    // `.map(..)` alone does not parse, so a continued chain gets a receiver first.
    let lead = if body.starts_with('.') { "_x\n" } else { "" };
    let accepted = if terminated {
        is_code_only
    } else {
        is_expression_code
    };
    parses(&format!("fn _w() {{\n{lead}{body}\n}}"))
        .and_then(|root| {
            root.descendants()
                .find(|node| node.kind() == SyntaxKind::STMT_LIST)
        })
        .is_some_and(|stmts| stmts.descendants().any(|node| accepted(node.kind())))
}

/// Without a final `;` or `}` only nodes that cannot be prose count, since `read/write` is a
/// valid division but `foo(bar)` is not something anyone writes in a sentence.
const fn is_expression_code(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::CALL_EXPR
            | SyntaxKind::METHOD_CALL_EXPR
            | SyntaxKind::MACRO_CALL
            | SyntaxKind::TRY_EXPR
            | SyntaxKind::AWAIT_EXPR
            | SyntaxKind::CLOSURE_EXPR
            | SyntaxKind::INDEX_EXPR
    )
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
