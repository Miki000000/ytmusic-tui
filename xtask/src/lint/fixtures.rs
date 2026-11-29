//! Runs every `xtask/fixtures/*.rs` file. Format:
//! - `//@ rules: a, b` once: only these rules are compared, so other rules' findings in the
//!   snippets do not make the fixture brittle.
//! - `//@ file: src/x.rs` starts a source file; all files of a fixture form one project.
//! - `//~ rule[, rule]` at the end of a line expects exactly those findings on that line; the
//!   marker is cut before linting, so it never shows up as a comment.

use std::collections::BTreeSet;
use std::path::Path;

use super::{Project, SourceFileRef, lint_source};

type Expected = BTreeSet<(usize, String)>;

struct Section {
    path: String,
    text: String,
    expected: Expected,
}

struct Fixture {
    rules: Vec<String>,
    sections: Vec<Section>,
}

fn parse_fixture(source: &str) -> Fixture {
    let mut fixture = Fixture {
        rules: Vec::new(),
        sections: Vec::new(),
    };
    for raw in source.lines() {
        if let Some(rules) = raw.strip_prefix("//@ rules:") {
            fixture.rules = rules
                .split(',')
                .map(|rule| rule.trim().to_owned())
                .collect();
            continue;
        }
        if let Some(path) = raw.strip_prefix("//@ file:") {
            fixture.sections.push(Section {
                path: path.trim().to_owned(),
                text: String::new(),
                expected: Expected::new(),
            });
            continue;
        }
        let Some(section) = fixture.sections.last_mut() else {
            continue;
        };
        let line = section.text.lines().count() + 1;
        let (code, marker) = raw.rsplit_once("//~").unwrap_or((raw, ""));
        section.expected.extend(
            marker
                .split(',')
                .map(str::trim)
                .filter(|rule| !rule.is_empty())
                .map(|rule| (line, rule.to_owned())),
        );
        section.text.push_str(code.trim_end());
        section.text.push('\n');
    }
    fixture
}

/// Mismatches of one fixture, as readable lines.
fn run_fixture(name: &str, fixture: &Fixture) -> Vec<String> {
    let refs: Vec<SourceFileRef<'_>> = fixture
        .sections
        .iter()
        .map(|section| SourceFileRef {
            path: &section.path,
            text: &section.text,
        })
        .collect();
    let project = Project::build(&refs);
    let mut problems = Vec::new();
    for section in &fixture.sections {
        let actual: Expected = lint_source(Path::new(&section.path), &section.text, &project)
            .into_iter()
            .filter(|diag| fixture.rules.iter().any(|rule| rule == diag.rule))
            .map(|diag| (diag.line, diag.rule.to_owned()))
            .collect();
        for (line, rule) in actual.difference(&section.expected) {
            problems.push(format!("{name} {}:{line}: unexpected {rule}", section.path));
        }
        for (line, rule) in section.expected.difference(&actual) {
            problems.push(format!("{name} {}:{line}: missing {rule}", section.path));
        }
    }
    problems
}

fn fixtures() -> Vec<(String, Fixture)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .filter_map(|entry| Some(entry.ok()?.path()))
                .collect()
        })
        .unwrap_or_default();
    paths.sort();
    paths
        .iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some((name, parse_fixture(&std::fs::read_to_string(path).ok()?)))
        })
        .collect()
}

#[test]
fn every_fixture_matches_its_expectations() {
    let all = fixtures();
    assert!(!all.is_empty(), "no fixtures found in xtask/fixtures");
    let problems: Vec<String> = all
        .iter()
        .flat_map(|(name, fixture)| run_fixture(name, fixture))
        .collect();
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

fn every_rule() -> impl Iterator<Item = &'static str> {
    super::rule_names()
}

#[test]
fn every_rule_has_a_failing_case() {
    let expected: BTreeSet<String> = fixtures()
        .iter()
        .flat_map(|(_, fixture)| &fixture.sections)
        .flat_map(|section| section.expected.iter().map(|(_, rule)| rule.clone()))
        .collect();
    let uncovered: Vec<&str> = every_rule()
        .filter(|rule| !expected.contains(*rule))
        .collect();
    assert!(
        uncovered.is_empty(),
        "rules without a fixture: {uncovered:?}"
    );
}

/// A rule that only ever fires in fixtures could be a rule that fires on everything, so each
/// needs a non-blank file, compared against that rule, where it stays quiet.
#[test]
fn every_rule_has_a_clean_case() {
    let all = fixtures();
    let unproven: Vec<&str> = every_rule()
        .filter(|rule| {
            !all.iter()
                .filter(|(_, fixture)| fixture.rules.iter().any(|compared| compared == rule))
                .flat_map(|(_, fixture)| &fixture.sections)
                .any(|section| {
                    !section.text.trim().is_empty()
                        && !section
                            .expected
                            .iter()
                            .any(|(_, expected)| expected == rule)
                })
        })
        .collect();
    assert!(
        unproven.is_empty(),
        "rules without a clean fixture file: {unproven:?}"
    );
}
