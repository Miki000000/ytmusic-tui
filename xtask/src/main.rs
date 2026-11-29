// lint-allow(blanket-expect): binary crate exposes no public API
#![expect(missing_docs, reason = "binary crate has no public API")]

mod lint;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lint::{Diag, Project, SourceFileRef};

const ROOTS: [&str; 7] = [
    "src",
    "xtask/src",
    "xtask/tests",
    "tests",
    "benches",
    "examples",
    "build.rs",
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            rust_files(&path, out)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

/// `(workspace-relative path with `/` separators, contents)`, sorted by path.
fn sources(root: &Path) -> std::io::Result<Vec<(String, String)>> {
    let mut files = Vec::new();
    for entry in ROOTS {
        let path = root.join(entry);
        if path.is_dir() {
            rust_files(&path, &mut files)?;
        } else if path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    files
        .iter()
        .map(|file| {
            let rel = file.strip_prefix(root).unwrap_or(file);
            let rel = rel.to_string_lossy().replace('\\', "/");
            Ok((rel, std::fs::read_to_string(file)?))
        })
        .collect()
}

fn unmatched_scopes(files: &[(String, String)]) -> Vec<&'static str> {
    lint::SCOPED_PATHS
        .iter()
        .copied()
        .filter(|scope| !files.iter().any(|(rel, _)| lint::in_scope(rel, scope)))
        .collect()
}

fn diagnostics(files: &[(String, String)]) -> Vec<(String, Diag)> {
    let refs: Vec<SourceFileRef<'_>> = files
        .iter()
        .map(|(path, text)| SourceFileRef { path, text })
        .collect();
    let project = Project::build(&refs);
    files
        .iter()
        .flat_map(|(rel, text)| {
            lint::lint_source(Path::new(rel), text, &project)
                .into_iter()
                .map(|diag| (rel.clone(), diag))
        })
        .collect()
}

fn run_lint(files: &[(String, String)]) -> std::io::Result<ExitCode> {
    let mut out = std::io::stdout().lock();
    let mut errors = 0;
    for (rel, diag) in diagnostics(files) {
        errors += 1;
        writeln!(out, "{rel}:{}: [{}] {}", diag.line, diag.rule, diag.msg)?;
    }
    writeln!(
        out,
        "xtask lint: {errors} violation(s) in {} file(s)",
        files.len()
    )?;
    Ok(if errors == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Counts one rule's findings by file and by message, to size a rule before adding it, then
/// lists the `lint-allow`s for it, since a rule that is mostly allowed is not really enforced.
fn run_measure(files: &[(String, String)], rule: &str) -> std::io::Result<ExitCode> {
    let mut by_file: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_msg: BTreeMap<String, usize> = BTreeMap::new();
    for (rel, diag) in diagnostics(files) {
        if diag.rule == rule {
            *by_file.entry(rel).or_default() += 1;
            *by_msg.entry(diag.msg).or_default() += 1;
        }
    }
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "{rule}: {} finding(s)",
        by_file.values().sum::<usize>()
    )?;
    for (rel, count) in &by_file {
        writeln!(out, "  {count:>4}  {rel}")?;
    }
    let mut ranked: Vec<(&String, &usize)> = by_msg.iter().collect();
    ranked.sort_by(|left, right| right.1.cmp(left.1).then(left.0.cmp(right.0)));
    for (msg, count) in ranked {
        writeln!(out, "  {count:>4}  {msg}")?;
    }
    let allows: Vec<(&String, lint::Allow)> = files
        .iter()
        .flat_map(|(rel, text)| {
            lint::allows(text)
                .into_iter()
                .map(move |allow| (rel, allow))
        })
        .filter(|(_, allow)| allow.rule == rule)
        .collect();
    writeln!(out, "lint-allow({rule}): {} allow(s)", allows.len())?;
    for (rel, allow) in allows {
        writeln!(out, "  {rel}:{}: {}", allow.line, allow.reason)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> std::io::Result<ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let command = args.first().map(String::as_str);
    let rule = args.get(1).map(String::as_str);
    let valid_rule = rule.is_some_and(lint::is_rule);
    if !(command == Some("lint") || command == Some("measure") && valid_rule) {
        let complaint = match (command, rule) {
            (Some("measure"), Some(rule)) => format!("unknown rule `{rule}`\n"),
            _ => String::new(),
        };
        writeln!(
            std::io::stderr(),
            "{complaint}usage: cargo xtask lint | cargo xtask measure <rule>\nrules: {}",
            lint::rule_names().collect::<Vec<_>>().join(", ")
        )?;
        return Ok(ExitCode::from(2));
    }
    let files = sources(&root)?;
    let missing = unmatched_scopes(&files);
    if !missing.is_empty() {
        writeln!(
            std::io::stderr(),
            "xtask lint: scoped paths match no file, so their rules would silently stop: {}; update the path constants in `src/lint/project_rules.rs` to the new names",
            missing.join(", ")
        )?;
        return Ok(ExitCode::from(2));
    }
    match rule {
        Some(rule) if command == Some("measure") => run_measure(&files, rule),
        _ => run_lint(&files),
    }
}

#[cfg(test)]
mod tests {
    use super::{sources, unmatched_scopes};

    #[test]
    fn the_tools_own_integration_tests_are_linted() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let files = sources(&root).expect("workspace sources are readable");
        assert!(
            files.iter().any(|(rel, _)| rel == "xtask/tests/cli.rs"),
            "xtask/tests is not in ROOTS, so its tests escape every rule"
        );
    }

    #[test]
    fn renamed_scoped_file_is_reported() {
        let present = |paths: &[&str]| -> Vec<(String, String)> {
            paths
                .iter()
                .map(|path| ((*path).to_owned(), String::new()))
                .collect()
        };
        let all = present(&[
            "src/auth.rs",
            "src/player.rs",
            "src/app/prefetch.rs",
            "src/ui.rs",
            "src/ui/lists.rs",
            "src/state.rs",
            "src/model.rs",
            "src/app.rs",
            "src/main.rs",
        ]);
        assert!(unmatched_scopes(&all).is_empty(), "every scope matches");
        let renamed = present(&[
            "src/credentials.rs",
            "src/player.rs",
            "src/ui.rs",
            "src/state.rs",
            "src/model.rs",
            "src/app/mod_less.rs",
        ]);
        assert_eq!(
            unmatched_scopes(&renamed),
            [
                "src/auth.rs",
                "src/app/prefetch.rs",
                "src/ui/",
                "src/app.rs",
                "src/main.rs"
            ]
        );
    }
}
