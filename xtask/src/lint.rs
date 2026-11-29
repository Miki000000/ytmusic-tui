use std::collections::BTreeSet;
use std::path::Path;

use ra_ap_syntax::{Edition, SourceFile, SyntaxNode};

mod blocking;
mod comments;
mod macros;
mod magic;
mod naming;
mod paths;
mod policy;
mod project;
mod ui_contract;

pub use policy::SCOPED_PATHS;
pub use project::{Project, SourceFileRef};

/// Every rule fails the run: a rule is added only once `src/` is clean (size it first with
/// `cargo xtask measure`), so a finding is always a regression.
pub const RULES: [&str; 20] = [
    "comment-without-why",
    "redundant-doc",
    "redundant-comment",
    "commented-out-code",
    "todo-marker",
    "blocking-in-async",
    "blocking-fs-probe",
    "blocking-transitive",
    "forbidden-error-types",
    "credential-file-mode",
    "credential-dir-mode",
    "playback-cookies",
    "state-boundary",
    "data-interior-mutability",
    "ui-mut-data",
    "view-state-fields",
    "unresolved-glob",
    "short-ident",
    "bool-literal-arg",
    "magic-number",
];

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
    policy::check(&mut cx, path, &root, &uses, project);
    naming::check(&mut cx, &root, &uses, &file);
    magic::check(&mut cx, path, &root, &uses);
    cx.finish()
}

pub struct Cx<'a> {
    text: &'a str,
    line_starts: Vec<usize>,
    diags: Vec<Diag>,
    allows: BTreeSet<(usize, &'static str)>,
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

    pub fn allow(&mut self, line: usize, comment: &str) {
        let spec = comment
            .split_once("lint-allow(")
            .map_or("", |(_, rest)| rest);
        let rule = spec.split(')').next().unwrap_or_default();
        let reason = spec.split_once("):").map_or("", |(_, rest)| rest.trim());
        match RULES.iter().find(|name| **name == rule) {
            Some(name) if !reason.is_empty() => self.allows.extend([(line, *name)]),
            _ => self.diag(
                line,
                "lint-allow",
                "expected `// lint-allow(<known rule>): <reason>`".into(),
            ),
        }
    }

    /// Lines an allow at `line` covers: its own (trailing allow), the next one (an allow above a
    /// comment-level finding), and the first code line below, skipping blank and comment lines,
    /// so an allow stacked over other comments still reaches the statement.
    fn covered_lines(&self, line: usize) -> [usize; 3] {
        let next_code = (line + 1..=self.line_starts.len())
            .find(|&below| {
                let text = self.line_text(below).trim();
                !text.is_empty() && !text.starts_with("//")
            })
            .unwrap_or(line);
        [line, line + 1, next_code]
    }

    fn finish(mut self) -> Vec<Diag> {
        let allows: Vec<([usize; 3], &str)> = std::mem::take(&mut self.allows)
            .into_iter()
            .map(|(line, rule)| (self.covered_lines(line), rule))
            .collect();
        let covers = |(lines, rule): &([usize; 3], &str), diag: &Diag| {
            diag.rule == *rule && lines.contains(&diag.line)
        };
        for allow in &allows {
            if !self.diags.iter().any(|diag| covers(allow, diag)) {
                self.diag(
                    allow.0[0],
                    "lint-allow",
                    format!("`lint-allow({})` suppresses nothing; remove it", allow.1),
                );
            }
        }
        self.diags.retain(|diag| {
            diag.rule == "lint-allow" || !allows.iter().any(|allow| covers(allow, diag))
        });
        self.diags.sort();
        self.diags.dedup();
        self.diags
    }
}

#[cfg(test)]
mod fixtures;
