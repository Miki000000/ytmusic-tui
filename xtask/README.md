# `cargo xtask lint`

Project-specific semantic linter. It parses each file with `ra_ap_syntax` (edition 2024, pinned) and is deterministic: no type information, names resolve only through `use` items (scoped: a `use` inside a block shadows the outer one only there; an inline `mod` does not inherit its parent's imports). Clippy covers what needs types; this covers project rules clippy cannot express.

```sh
cargo xtask lint                 # report; exits 1 if any `deny` finding
cargo xtask measure <rule>       # count one rule's findings by file and by message
```

It refuses to run (exit 2) when a path a rule is scoped to (`SCOPED_PATHS` in `src/lint/policy.rs`) matches no file, so renaming `src/auth.rs` cannot switch its rule off unnoticed.

## Levels

Set per rule in `RULES` (`src/lint.rs`): `deny` fails the run, `warn` is only reported. A new rule starts at `warn` while `src/` still has findings and moves to `deny` as soon as it reaches zero, so the count cannot grow back.

## Rules

| Rule | Level | Flags |
|---|---|---|
| `comment-without-why` | deny | a `//` comment group with no reason word (`because`, `since`, `so`, `otherwise`, `unless`, `in case`). Docs (`///`, `//!`) are out of scope. Fix by deleting the comment. |
| `redundant-doc` | deny | a doc, or any clause of it with two or more content words, made only of words already in the item's name and signature (module docs: the file name). |
| `redundant-comment` | deny | a `//` comment made only of words from the code line it annotates (operators count as words: `+=` is "increment"). |
| `commented-out-code` | deny | a comment group ending in `;`/`}` that parses as Rust and contains real code nodes (`// done;` does not count). |
| `todo-marker` | deny | `TODO`, `FIXME`, `XXX`, `HACK` as whole words in any comment. |
| `blocking-in-async` | deny | inside `async fn`/block/closure: `std::fs::*` functions, `File::open/create*`, `thread::sleep/park*`, `TcpStream::connect*`, `TcpListener::accept/incoming`, `UdpSocket::recv*/send*`, `Condvar::wait*`, `Barrier::wait`, `JoinHandle::join`, anything ending in `block_on`; methods `blocking_*`, `recv_timeout`; `.recv()` only when used as a `Result` (`?`, `.unwrap()`, `Ok(..)` pattern), so `timeout(d, rx.recv())` passes; `.output()/.status()/.wait()` only on a chain starting at `std::process::Command::new` (tokio's `Command` passes); stdin reads only on a chain starting at `std::io::stdin()`. Sync closures passed to `spawn`/`spawn_blocking` and nested `fn`s are skipped; other sync closures run inline and are checked. `select!`/`select_biased!` (incl. `biased;`, guards, `else`) and `join!`/`try_join!` are rebuilt as Rust and checked; a body that does not fit is reported, not skipped. Format-style macros are checked as expression lists; other macros are opaque. |
| `blocking-fs-probe` | deny | `Path` probes (`exists`, `is_file`, `is_dir`, `metadata`, `read_dir`, `canonicalize`, …) in async code that are not `.await`ed. The receiver type is unknown, so this is a name heuristic. |
| `blocking-transitive` | warn | in async code, a call to a sync function of the same crate that blocks anywhere down its call graph. The graph covers free functions called by path (`foo()`, `module::foo()`, `self::`/`super::`/`crate::`) and `self.method()`/`Self::method()` within a file; blocking is propagated to a fixed point, so cycles are harmless. The message shows the chain down to the blocking call. |
| `forbidden-error-types` | deny | `Box<dyn …>` whose bounds resolve to `std::error::Error`/`core::error::Error`. `anyhow` is banned in `deny.toml`. |
| `credential-file-mode` | deny | in `src/auth.rs`: `fs::write`, `fs::copy`, `File::create*`; `OpenOptions` not built in one chain ending in `.open()`, or that creates without `.mode(0o600)` (literal or a same-file `const`). |
| `credential-dir-mode` | deny | in `src/auth.rs`: `fs::create_dir*`; `DirBuilder` not in one chain ending in `.create()` with `.mode(0o700)` (literal or `const`). |
| `playback-cookies` | deny | in `src/player.rs`, `src/app/prefetch.rs`: identifiers or strings containing "cookie" (except `no-cookie`), and any path into `crate::auth`. |
| `state-boundary` | deny | outside `app`, `ui`, `state.rs`, `main.rs`: naming a struct of `src/state.rs` (enums are fine). |
| `ui-state-write` | deny | in `src/ui*`: assignment, `&mut` borrow, or a possibly-mutating method call on a place rooted at `state` that does not pass through `list`, `scroll` or `cover`; `state` escaping (let-bound, returned, passed to non-ui functions); a `&mut State` parameter not named `state`. Read-only methods are a std list plus `&self`/`self` methods of `src/state.rs` and `src/model.rs`. |
| `data-interior-mutability` | deny | `Cell`, `RefCell`, `UnsafeCell`, `OnceCell`, `OnceLock`, `LazyCell`, `LazyLock`, `Mutex`, `RwLock` or `Atomic*` in a field of `DATA_ROOT` (`src/lint/project.rs`) or of any type of `src/state.rs`/`src/model.rs` reachable from it. Also fails if `DATA_ROOT` is not defined, so the rule cannot go silent. |
| `unresolved-glob` | deny | glob imports of `std::{fs, io, io::prelude, thread, net, process, sync}`, which would hide blocking calls from name resolution. |
| `short-ident` | deny | one-letter bindings (`let`, parameters, `for`/`match`/`if let` patterns), except `i`, `j`, `x`, `y` and parameters of a closure whose body is a single expression. |
| `bool-literal-arg` | deny | `true`/`false` passed where a function or method **of this crate** takes a `bool` (matched by name, arity and position). Paths into other crates and std builder setters (`read`, `create`, `kill_on_drop`, …) are never flagged. |
| `magic-number` | warn | numeric literals other than `0`, `1`, `2`, `-1`, including inside macro arguments (`format!("{}", secs / 3600)`). Exempt: `const`/`static`, enum discriminants, attributes, array lengths, tests, `xtask/`, `.mode(…)` arguments and arguments of `Constraint::*` (a layout declared in one place reads as a table). |

## Where findings land, and `lint-allow`

A finding is reported on the line of the token it is about: the method name for method calls (so in a chain split over lines, the line of `.output()`, not of `Command::new`), the callee path for calls, the literal, the binding name, the `&` of a borrow, the start of an assignment, and for builder rules the constructor that starts the chain.

`// lint-allow(<rule>): <reason>` covers three lines: its own (trailing allow), the next one, and the first code line below it, skipping blank and comment lines. Put it directly above the reported line; in a multi-line chain that means between the previous link and the reported method. An allow without a known rule or a reason, or one that suppresses nothing, is a `lint-allow` error and cannot itself be allowed.

## Tests

`xtask/fixtures/*.rs` hold one fixture per area. `//@ rules: …` limits which rules are compared, `//@ file: src/x.rs` starts a file (all files of a fixture form one project), and `//~ rule` at the end of a line expects that finding on that line. `cargo test -p xtask` fails on any unexpected or missing finding, and on any rule no fixture expects.
