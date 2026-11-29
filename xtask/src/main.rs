#![expect(missing_docs, reason = "binary crate has no public API")]

mod lint;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            rust_files(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

fn run_lint() -> std::io::Result<ExitCode> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for entry in [
        "src",
        "xtask/src",
        "tests",
        "benches",
        "examples",
        "build.rs",
    ] {
        let path = root.join(entry);
        if path.is_dir() {
            rust_files(&path, &mut files)?;
        } else if path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    let read = |p: &str| std::fs::read_to_string(root.join(p));
    let project = lint::Project::new(&read("src/state.rs")?, &[&read("src/model.rs")?]);
    let mut out = std::io::stdout().lock();
    let mut violations = 0;
    for file in &files {
        let text = std::fs::read_to_string(file)?;
        let rel = file.strip_prefix(&root).unwrap_or(file);
        for d in lint::lint_source(rel, &text, &project) {
            writeln!(out, "{}:{}: [{}] {}", rel.display(), d.line, d.rule, d.msg)?;
            violations += 1;
        }
    }
    writeln!(
        out,
        "xtask lint: {violations} violation(s) in {} file(s)",
        files.len()
    )?;
    Ok(if violations == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn main() -> std::io::Result<ExitCode> {
    if std::env::args().nth(1).as_deref() == Some("lint") {
        return run_lint();
    }
    writeln!(
        std::io::stderr(),
        "usage: cargo xtask lint\nrules: {}",
        lint::RULES.join(", ")
    )?;
    Ok(ExitCode::from(2))
}
