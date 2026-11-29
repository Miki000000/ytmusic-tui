# Extracting `xtask lint` into a standalone crate

Goal: a project-agnostic, Clippy-like linter that statically and deterministically blocks AI slop and bug-prone choices that rustc/clippy do not catch. Rule behaviour is documented in [`README.md`](./README.md); this file says what can be moved as is and what still ties the code to this repo.

## Generic core (move as is)

| File | Role |
|---|---|
| `src/lint.rs` | `Diag`, `Cx` (findings + `lint-allow` handling), `GENERIC_RULES`, `COMMENT_RULES`, `lint_source` (wires every check) |
| `src/lint/paths.rs` | name resolution through `use` items (scoped), `Uses` |
| `src/lint/macros.rs` | reparses macro bodies (`format!`, `select!` arms) so rules see inside them |
| `src/lint/attrs.rs` | attribute helpers, test detection (`*::test`, `cfg(..test..)`) |
| `src/lint/flow.rs` | intra-function dataflow: `let` initializers, call-chain roots |
| `src/lint/blocking.rs` | `blocking-in-async`, `blocking-fs-probe`, `blocking-transitive`, `unanalyzable-macro` |
| `src/lint/comments.rs` | `comment-without-why`, `redundant-doc`, `redundant-comment`, `commented-out-code`, `todo-marker` |
| `src/lint/hygiene.rs` | `test-without-assertion`, `deferral-phrase`, `narrative-comment`, `blanket-expect`, `version-suffix-ident`, `const-named-after-value`, `unused-underscore-param` |
| `src/lint/test_rules.rs` | `test-cannot-fail`, `tautological-assert`, `assert-in-detached-task`, `masked-test-failure`, `cfg-test-in-production`, `fixed-temp-path`; the failure-point helpers `test-without-assertion` uses |
| `src/lint/results.rs` | `drop-call-result`, `swallowed-error`, `result-to-default` |
| `src/lint/policy.rs` | `forbidden-error-types`, `unresolved-glob` |
| `src/lint/security.rs` | `secret-in-debug`, `sql-format` |
| `src/lint/select_timer.rs` | `select-timer-reset` |
| `src/lint/naming.rs` | `short-ident`, `bool-literal-arg` |
| `src/lint/types.rs` | local type map of receivers (parameters, `self.field`, `let`) that feeds `blocking-transitive` |
| `src/lint/magic.rs` | `magic-number` |
| `src/lint/fixtures.rs` | fixture harness (`//@ rules:`, `//@ file:`, `//~ rule`), requires one failing and one clean case per rule |
| `fixtures/*.rs` | everything except the project ones listed below |
| `tests/cli.rs` | exit codes of `lint` / `measure` |

## Project-specific (drop or turn into config)

- `src/lint/project_rules.rs`: `credential-file-mode`, `credential-dir-mode`, `playback-cookies`, `state-boundary`, `data-interior-mutability`, and the scoped paths (`SCOPED_PATHS`, `DATA_ROOT`, `src/auth.rs`, …).
- `src/lint/ui_contract.rs`: `ui-mut-data`, `view-state-fields` (`VIEW_ROOT`, `VIEW_FIELD_TYPES`).
- `PROJECT_RULES` in `src/lint.rs`.
- Fixtures: `credentials.rs`, `playback.rs`, `state.rs`, `data.rs`, `ui_contract.rs`, `view_state_missing.rs`.
- Generic candidates if config is added: `credential-*` → `sensitive-file-mode`; `state-boundary`/`playback-cookies` → `layer-boundary`; `data-interior-mutability` with a configurable root.

## Couplings still to cut

| Where | What |
|---|---|
| `src/main.rs:13` `ROOTS` | hardcoded `src`, `xtask/src`, …; replace with `cargo metadata` targets |
| `src/main.rs` tests (~187-195) | literal `src/...` paths of this repo |
| `src/lint/project.rs` `crate_of` | `xtask/` vs everything else; needs per-package/target crates |
| `src/lint/project.rs` `module_of` | strips `src/`/`xtask/src/` only; no `mod.rs`, `#[path]`, `bin/`, workspace |
| `src/lint/project.rs` `Project` | `state_structs`, `data_types` and the import of `project_rules::{DATA_FILES, DATA_ROOT, STATE_FILE}` exist only for project rules |
| `src/lint.rs` | re-exports `project_rules::{SCOPED_PATHS, in_scope}`; `lint_source` calls `project_rules::check` |
| `src/lint/policy.rs` messages | suggest `color_eyre::Report`; make the suggested error type configurable |
| `src/lint/magic.rs` `named_by_callee` | exempts `Constraint::*` (ratatui) and `.mode(..)` (credential rules) |
| `src/lint/security.rs` `SECRET_SEGMENTS` | the `sapisid` segment of `secret-in-debug` is the name of a Google cookie |
| output | prints `xtask lint:`; `Diag` has no column |

## Contracts to keep

- Every finding message says what, why and how to fix it, in one line.
- `// lint-allow(rule): reason` suppresses exactly one line; the reason has at least 3 words and is not the rule name; an allow that suppresses nothing is an error.
- A scope that matches no file aborts the run with exit 2, so a rename cannot silently switch a rule off.
- New rules land with a failing fixture first; a fixture that does not fail means the bug did not exist.
- Name heuristics are documented as limits in the README (Result aliases, name+arity matching, `self`-only method graph).

## Decided for the crate, not built yet

- `cargo metadata` project model; config file with scopes, severities and presets (`strict` for `comment-without-why`; opt-in for `magic-number`).
- Baseline/ratchet for existing codebases; JSON/SARIF output with columns; rustc-style `file:line:col: error[rule]` + a footer pointing to the `lint-allow` syntax.
- A `Rule { name, why, fix, bad, good, limits }` registry replacing the string lists, an `explain <rule>` command, and the README generated from it.
- Optional dylint layer (CI only) for rules that need types: `drop(Result)`, `.ok()`/`unwrap_or_default` on `Result`.
- A doc listing clippy lints to enable alongside (`map_err_ignore`, `let_underscore_must_use`, `wildcard_imports`, `eq_op`, `assertions_on_constants`, `ignore_without_reason`, `allow-*-in-tests`).

## Rejected

Trait with one impl (mocks), generic with one instantiation (needs types), structural duplication (evaded by one token), generic-reason word list for `lint-allow` (rephrased away), replacing `short-ident` with `min_ident_chars` (it has no context exemption).

## Deferred

Test rules approved but not built:

- `weak-assertion`: needs a judgement of what counts as weak (`is_some()` vs the value, `len() > 0`) that name matching cannot make without false positives.
- `test-without-subject`: a test must cite some item of the crate (a type in a turbofish or annotation counts, a lone `const` does not); needs per-crate item facts and tuning on `src/` first.
- `float-assert-eq`: opt-in only, since exact float equality is right for values that are copied, not computed.
- `#[cfg(test)]` on a fn or impl outside a test module: clippy's `tests_outside_test_module` covers part of it, and the rest needs a definition of "test-only helper" first.

Rules measured or considered and left out:

- `.ok()` in `swallowed-error`: no syntactic criterion separates a fallback from a swallowed error (`player.rs:149` vs `download.rs:241`).
- `missing-module-doc`: Goodhart, the doc written to satisfy it is generic, and `AGENTS.md` already has the module map.
- `stale-doc-reference`: precision unknown, needs a corpus measurement first.
- `toctou-path`: check-then-use on a path needs dataflow this linter does not have.
- `shell-injection`: `Command::new("sh").arg("-c")` with interpolation needs a sound line between a fixed and a built string; no corpus case yet.
- `unitless-duration`: needs exemptions first, names with a unit as the last segment (`ms`, `millis`, `us`, `micros`, `ns`, `nanos`, `secs`, `seconds`, `mins`, `minutes`, `hours`, `days`) and fields of `Serialize`/`Deserialize` structs.
- `deref-newtype`: `Deref` on a newtype is sometimes the point; telling that apart takes types.
- `#![deny(warnings)]` in `blanket-expect`: it does not silence a lint, it raises one, so it is not the same smell; undecided whether it belongs.
