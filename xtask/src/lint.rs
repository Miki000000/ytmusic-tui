use std::collections::BTreeSet;
use std::path::Path;

use ra_ap_syntax::{Edition, SourceFile, SyntaxNode};

mod attrs;
mod blocking;
mod comments;
mod flow;
mod hygiene;
mod macros;
mod magic;
mod naming;
mod paths;
mod policy;
mod project;
mod project_rules;
mod results;
mod security;
mod select_timer;
mod test_rules;
mod types;
mod ui_contract;

pub use project::{Project, SourceFileRef};
pub use project_rules::{SCOPED_PATHS, in_scope};

/// Every rule fails the run: a rule is added only once `src/` is clean (size it first with
/// `cargo xtask measure`), so a finding is always a regression. These hold for any Rust project.
const GENERIC_RULES: [&str; 33] = [
    "comment-without-why",
    "redundant-doc",
    "redundant-comment",
    "commented-out-code",
    "todo-marker",
    "blocking-in-async",
    "blocking-fs-probe",
    "blocking-transitive",
    "unanalyzable-macro",
    "forbidden-error-types",
    "unresolved-glob",
    "short-ident",
    "bool-literal-arg",
    "magic-number",
    "drop-call-result",
    "swallowed-error",
    "result-to-default",
    "test-without-assertion",
    "deferral-phrase",
    "narrative-comment",
    "blanket-expect",
    "version-suffix-ident",
    "const-named-after-value",
    "unused-underscore-param",
    "test-cannot-fail",
    "tautological-assert",
    "assert-in-detached-task",
    "masked-test-failure",
    "cfg-test-in-production",
    "fixed-temp-path",
    "secret-in-debug",
    "select-timer-reset",
    "sql-format",
];

/// Rules about this project's own layout (`project_rules.rs`, `ui_contract.rs`); dropping them is
/// deleting those modules and this list.
const PROJECT_RULES: [&str; 7] = [
    "credential-file-mode",
    "credential-dir-mode",
    "playback-cookies",
    "state-boundary",
    "data-interior-mutability",
    "ui-mut-data",
    "view-state-fields",
];

pub fn rules() -> impl Iterator<Item = &'static str> {
    GENERIC_RULES.iter().chain(&PROJECT_RULES).copied()
}

/// A reason shorter than this is a label, not a justification.
const MIN_REASON_WORDS: usize = 3;

/// Rules that report on a comment, so their allow sits above the comment rather than above code.
const COMMENT_RULES: [&str; 7] = [
    "todo-marker",
    "comment-without-why",
    "redundant-doc",
    "redundant-comment",
    "commented-out-code",
    "narrative-comment",
    "deferral-phrase",
];

/// Not in the rule lists because it reports on allows themselves, so no allow may name it.
const LINT_ALLOW: &str = "lint-allow";

pub fn rule_names() -> impl Iterator<Item = &'static str> {
    rules().chain([LINT_ALLOW])
}

pub fn is_rule(name: &str) -> bool {
    rule_names().any(|rule| rule == name)
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Diag {
    pub line: usize,
    pub rule: &'static str,
    pub msg: String,
}

/// Pinned rather than `Edition::CURRENT` so a `ra_ap_syntax` bump cannot change results.
pub fn parse(text: &str) -> SyntaxNode {
    SourceFile::parse(text, Edition::Edition2024).syntax_node()
}

/// A well-formed `lint-allow`, as `cargo xtask measure` lists them.
pub struct Allow {
    pub line: usize,
    pub rule: String,
    pub reason: String,
}

pub fn allows(text: &str) -> Vec<Allow> {
    let cx = Cx::new(text);
    parse(text)
        .descendants_with_tokens()
        .filter_map(ra_ap_syntax::SyntaxElement::into_token)
        .filter(|tok| tok.kind() == ra_ap_syntax::SyntaxKind::COMMENT)
        .filter_map(|tok| {
            let (rule, reason) = split_allow(tok.text())?;
            is_rule(rule).then(|| Allow {
                line: cx.line_of(tok.text_range().start().into()),
                rule: rule.to_owned(),
                reason: reason.to_owned(),
            })
        })
        .collect()
}

pub fn is_allow(comment: &str) -> bool {
    split_allow(comment).is_some()
}

/// `(rule, reason)` of a `// lint-allow(rule): reason` comment, however malformed the parts.
fn split_allow(comment: &str) -> Option<(&str, &str)> {
    let spec = comment
        .strip_prefix("//")?
        .trim_start()
        .strip_prefix("lint-allow(")?;
    let rule = spec.split(')').next().unwrap_or_default();
    let reason = spec.split_once("):").map_or("", |(_, rest)| rest.trim());
    Some((rule, reason))
}

pub fn lint_source(path: &Path, text: &str, project: &Project) -> Vec<Diag> {
    let mut cx = Cx::new(text);
    let root = parse(text);
    let stem = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    comments::check(&mut cx, &root, stem);
    let uses = paths::Uses::new(&root);
    let file = project.file(path);
    blocking::check(&mut cx, &root, &uses, &file);
    policy::check(&mut cx, &root, &uses);
    project_rules::check(&mut cx, path, &root, &uses, project);
    naming::check(&mut cx, &root, &uses, &file);
    magic::check(&mut cx, path, &root, &uses);
    results::check(&mut cx, &root, &uses, &file);
    security::check(&mut cx, &root);
    select_timer::check(&mut cx, &root, &uses);
    hygiene::check(&mut cx, &root, &file);
    test_rules::check(&mut cx, &root, &uses);
    cx.finish()
}

pub struct Cx<'a> {
    text: &'a str,
    line_starts: Vec<usize>,
    diags: Vec<Diag>,
    allows: BTreeSet<(usize, &'static str, bool)>,
}

impl<'a> Cx<'a> {
    fn new(text: &'a str) -> Self {
        let line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(offset, _)| offset + 1))
            .collect();
        Self {
            text,
            line_starts,
            diags: Vec::new(),
            allows: BTreeSet::new(),
        }
    }

    pub fn line_of(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|&start| start <= offset)
    }

    pub fn line_text(&self, line: usize) -> &'a str {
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

    pub fn source_before(&self, offset: usize) -> &'a str {
        self.text.get(..offset).unwrap_or_default()
    }

    pub fn diag(&mut self, line: usize, rule: &'static str, msg: String) {
        self.diags.push(Diag { line, rule, msg });
    }

    pub fn at(&mut self, offset: usize, rule: &'static str, msg: String) {
        let line = self.line_of(offset);
        self.diag(line, rule, msg);
    }

    /// `trailing` is true when code precedes the comment on its line.
    pub fn allow(&mut self, line: usize, comment: &str, trailing: bool) {
        let (rule, reason) = split_allow(comment).unwrap_or_default();
        let named = rules().find(|name| *name == rule);
        match named {
            Some(name) if reason_is_real(rule, reason) => {
                self.allows.extend([(line, name, trailing)]);
            }
            _ => self.diag(
                line,
                LINT_ALLOW,
                format!(
                    "expected `// lint-allow(<known rule>): <reason of at least {MIN_REASON_WORDS} words that is not the rule name>`; an allow with no real reason hides a finding unexplained"
                ),
            ),
        }
    }

    /// The one line an allow covers: its own when trailing; otherwise the next non-blank line
    /// for rules that report on comments, else the next line of code, skipping blank and
    /// comment lines so an allow stacked over other comments still reaches the statement.
    fn covered_line(&self, line: usize, rule: &str, trailing: bool) -> usize {
        let wants_comment = COMMENT_RULES.contains(&rule);
        let below = |text: &str| {
            !text.is_empty()
                && (wants_comment || !text.starts_with("//") && !text.starts_with("/*"))
        };
        if trailing {
            return line;
        }
        (line + 1..=self.line_starts.len())
            .find(|&next| below(self.line_text(next).trim()))
            .unwrap_or(line)
    }

    fn finish(mut self) -> Vec<Diag> {
        let allows: Vec<(usize, usize, &str)> = std::mem::take(&mut self.allows)
            .into_iter()
            .map(|(line, rule, trailing)| (line, self.covered_line(line, rule, trailing), rule))
            .collect();
        let covers = |(_, target, rule): &(usize, usize, &str), diag: &Diag| {
            diag.rule == *rule && diag.line == *target
        };
        for allow in &allows {
            if !self.diags.iter().any(|diag| covers(allow, diag)) {
                self.diag(
                    allow.0,
                    LINT_ALLOW,
                    format!("`lint-allow({})` suppresses nothing, so it would silently hide a future finding; remove it", allow.2),
                );
            }
        }
        self.diags.retain(|diag| {
            diag.rule == LINT_ALLOW || !allows.iter().any(|allow| covers(allow, diag))
        });
        self.diags.sort();
        self.diags.dedup();
        self.diags
    }
}

fn reason_is_real(rule: &str, reason: &str) -> bool {
    let spelled = |text: &str| text.to_ascii_lowercase().replace('-', " ");
    reason.split_whitespace().count() >= MIN_REASON_WORDS && spelled(reason) != spelled(rule)
}

#[cfg(test)]
mod fixtures;
