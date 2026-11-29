//! Rules that only make sense for this project: where credentials live, what playback may touch,
//! who owns the view model. Nothing outside this file and `ui_contract.rs` depends on them except
//! the facts `Project` gathers for them, so a project-agnostic linter can drop both files, the
//! `PROJECT_RULES` list and those facts.

use std::collections::BTreeMap;
use std::path::Path;

use ra_ap_syntax::ast::{self, AstNode as _, HasArgList as _, HasName as _};
use ra_ap_syntax::{SyntaxElement, SyntaxKind, SyntaxNode};

use super::Cx;
use super::paths::Uses;
use super::policy::joined;
use super::project::Project;

/// The view-model type the UI reads; everything reachable from it must be free of interior
/// mutability, since the UI's read-only access is what keeps it from writing.
pub const DATA_ROOT: &str = "Data";
pub const DATA_FILES: [&str; 2] = [STATE_FILE, MODEL_FILE];

const AUTH: &str = "src/auth.rs";
const PLAYER: &str = "src/player.rs";
const PREFETCH: &str = "src/app/prefetch.rs";
const UI_FILE: &str = "src/ui.rs";
const UI_DIR: &str = "src/ui/";
const APP_FILE: &str = "src/app.rs";
const APP_DIR: &str = "src/app/";
pub const STATE_FILE: &str = "src/state.rs";
pub const MODEL_FILE: &str = "src/model.rs";
const MAIN_FILE: &str = "src/main.rs";
const PLAYBACK: [&str; 2] = [PLAYER, PREFETCH];
/// Every path a rule is scoped to, so the lint refuses to run if one matches no file: a rename
/// would otherwise switch the rule off without a trace. `check` tests scopes through the same
/// constants, so the guard and the rules cannot drift apart.
pub const SCOPED_PATHS: [&str; 10] = [
    AUTH, PLAYER, PREFETCH, UI_FILE, UI_DIR, STATE_FILE, MODEL_FILE, APP_FILE, APP_DIR, MAIN_FILE,
];

/// A scope ending in `/` is a directory, anything else one file.
pub fn in_scope(path: &str, scope: &str) -> bool {
    path == scope || scope.ends_with('/') && path.starts_with(scope)
}

const FILE_MODE: u128 = 0o600;
const DIR_MODE: u128 = 0o700;
const INTERIOR_MUTABLE: [&str; 9] = [
    "Cell",
    "RefCell",
    "UnsafeCell",
    "OnceCell",
    "OnceLock",
    "LazyCell",
    "LazyLock",
    "Mutex",
    "RwLock",
];

pub fn check(cx: &mut Cx<'_>, path: &Path, root: &SyntaxNode, uses: &Uses, project: &Project) {
    let rel = path.to_str().unwrap_or_default();
    let within = |scopes: &[&str]| scopes.iter().any(|scope| in_scope(rel, scope));
    if within(&[AUTH]) {
        credential_files(cx, root, uses);
    }
    if within(&PLAYBACK) {
        playback_cookies(cx, root, uses);
    }
    let in_ui = within(&[UI_FILE, UI_DIR]);
    let owner = in_ui || within(&[APP_FILE, APP_DIR, STATE_FILE, MAIN_FILE]);
    if rel.starts_with("src/") && !owner {
        state_boundary(cx, root, uses, project);
    }
    if within(&DATA_FILES) {
        data_interior_mutability(cx, path, root, project);
    }
    if within(&[STATE_FILE]) {
        super::ui_contract::view_state_fields(cx, root);
    }
    if in_ui {
        super::ui_contract::ui_mut_data(cx, root, uses);
    }
}

/// `&Data` keeps the UI from writing only if nothing inside can be mutated through `&`.
fn data_interior_mutability(cx: &mut Cx<'_>, path: &Path, root: &SyntaxNode, project: &Project) {
    const RULE: &str = "data-interior-mutability";
    if path == Path::new(STATE_FILE) && !project.data_types.contains(DATA_ROOT) {
        cx.diag(
            1,
            RULE,
            format!("`{DATA_ROOT}` is not defined here, so nothing is checked and the rule is silently off; update DATA_ROOT"),
        );
    }
    for adt in root.descendants().filter_map(ast::Adt::cast) {
        let reachable = adt
            .name()
            .is_some_and(|name| project.data_types.contains(name.text()));
        if !reachable {
            continue;
        }
        for used in adt.syntax().descendants().filter_map(ast::NameRef::cast) {
            let in_field = used
                .syntax()
                .ancestors()
                .take_while(|node| node != adt.syntax())
                .any(|node| {
                    matches!(
                        node.kind(),
                        SyntaxKind::RECORD_FIELD | SyntaxKind::TUPLE_FIELD
                    )
                });
            let text = used.text();
            if in_field && (INTERIOR_MUTABLE.contains(&text) || text.starts_with("Atomic")) {
                cx.at(
                    start(used.syntax()),
                    RULE,
                    format!("`{text}` lets the UI mutate `{DATA_ROOT}` through a shared reference, defeating the `&{DATA_ROOT}` guarantee; move it out of the view model"),
                );
            }
        }
    }
}

/// Integer `const`s of the file, so `.mode(PRIVATE)` checks like `.mode(0o600)`.
fn int_consts(root: &SyntaxNode) -> BTreeMap<String, u128> {
    root.descendants()
        .filter_map(ast::Const::cast)
        .filter_map(|item| {
            let name = item.name()?.text().to_owned();
            Some((name, int_literal(item.body().as_ref())?))
        })
        .collect()
}

fn credential_files(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    let consts = int_consts(root);
    for call in root.descendants().filter_map(ast::CallExpr::cast) {
        let Some(full) = call
            .expr()
            .and_then(|callee| uses.resolve_expr_at(&callee, None))
        else {
            continue;
        };
        if let Some((rule, msg)) = credential_problem(&call, &joined(&full), &consts) {
            cx.at(start(call.syntax()), rule, msg);
        }
    }
}

fn credential_problem(
    call: &ast::CallExpr,
    full: &[&str],
    consts: &BTreeMap<String, u128>,
) -> Option<(&'static str, String)> {
    const FILE_RULE: &str = "credential-file-mode";
    const DIR_RULE: &str = "credential-dir-mode";
    match full {
        ["std" | "tokio", "fs", "write" | "copy"]
        | ["std" | "tokio", "fs", "File", "create" | "create_new"] => Some((
            FILE_RULE,
            format!(
                "`{}` creates files with the umask mode, which can leave credentials world-readable; use OpenOptions with .mode(0o600)",
                full.join("::")
            ),
        )),
        ["std" | "tokio", "fs", "create_dir" | "create_dir_all"] => Some((
            DIR_RULE,
            format!(
                "`{}` creates directories with the umask mode, which can expose what is inside; use DirBuilder with .mode(0o700)",
                full.join("::")
            ),
        )),
        ["std" | "tokio", "fs", "OpenOptions", "new"]
        | ["std" | "tokio", "fs", "File", "options"] => {
            let builder = Builder {
                terminal: "open",
                mode: FILE_MODE,
                always_creates: false,
            };
            builder.problem(call, consts).map(|msg| (FILE_RULE, msg))
        }
        ["std" | "tokio", "fs", "DirBuilder", "new"] => {
            let builder = Builder {
                terminal: "create",
                mode: DIR_MODE,
                always_creates: true,
            };
            builder.problem(call, consts).map(|msg| (DIR_RULE, msg))
        }
        _ => None,
    }
}

struct Builder {
    terminal: &'static str,
    mode: u128,
    always_creates: bool,
}

impl Builder {
    /// A builder split across statements cannot be checked, so it must be one chain up to the
    /// terminal call; if it creates, it must set the private mode.
    fn problem(&self, call: &ast::CallExpr, consts: &BTreeMap<String, u128>) -> Option<String> {
        let (mut creates, mut private, mut finished) = (self.always_creates, false, false);
        let mut node = call.syntax().clone();
        while let Some(parent) = node.parent() {
            let wrapper = matches!(
                parent.kind(),
                SyntaxKind::TRY_EXPR | SyntaxKind::AWAIT_EXPR | SyntaxKind::PAREN_EXPR
            );
            let method = ast::MethodCallExpr::cast(parent.clone())
                .filter(|method| method.receiver().is_some_and(|recv| *recv.syntax() == node));
            if let Some(method) = method {
                let arg = method.arg_list().and_then(|args| args.args().next());
                let name = method
                    .name_ref()
                    .map(|name| name.text().to_owned())
                    .unwrap_or_default();
                if name == "create" && self.terminal == "open" || name == "create_new" {
                    creates |= !matches!(&arg, Some(ast::Expr::Literal(lit)) if lit.syntax().text() == "false");
                } else if name == "mode" {
                    private = mode_value(arg.as_ref(), consts) == Some(self.mode);
                }
                finished |= name == self.terminal;
            } else if !wrapper {
                break;
            }
            node = parent;
        }
        if !finished {
            Some(format!(
                "this builder is split across statements, so its mode cannot be checked; build it in one chain ending in `.{}()`",
                self.terminal
            ))
        } else if creates && !private {
            Some(format!(
                "what this creates would get the umask mode, exposing credentials; set `.mode({:#o})` (a literal or a `const` of it)",
                self.mode
            ))
        } else {
            None
        }
    }
}

fn int_literal(expr: Option<&ast::Expr>) -> Option<u128> {
    let Some(ast::Expr::Literal(literal)) = expr else {
        return None;
    };
    let ast::LiteralKind::IntNumber(number) = literal.kind() else {
        return None;
    };
    number.value().ok()
}

fn mode_value(arg: Option<&ast::Expr>, consts: &BTreeMap<String, u128>) -> Option<u128> {
    if let Some(ast::Expr::PathExpr(path_expr)) = arg {
        let name = path_expr.path()?.as_single_name_ref()?.text().to_owned();
        return consts.get(&name).copied();
    }
    int_literal(arg)
}

fn playback_cookies(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    for tok in root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .filter(|tok| matches!(tok.kind(), SyntaxKind::IDENT | SyntaxKind::STRING))
    {
        let text = tok.text().to_ascii_lowercase().replace("no-cookie", "");
        if text.contains("cookie") {
            cx.at(
                tok.text_range().start().into(),
                "playback-cookies",
                "playback must not use cookies, since yt-dlp web clients need JS challenge solving and cookies only add risk; remove it (cookies are for rustypipe metadata only)"
                    .into(),
            );
        }
    }
    for path in root.descendants().filter_map(ast::Path::cast) {
        let reaches_auth = uses
            .resolve(&path)
            .is_some_and(|full| full.starts_with(&["crate".to_owned(), "auth".to_owned()]));
        if path.parent_path().is_none() && reaches_auth {
            cx.at(
                start(path.syntax()),
                "playback-cookies",
                "playback must not reach `crate::auth`, since credentials could leak into mpv or yt-dlp; pass playback only plain arguments".into(),
            );
        }
    }
}

fn state_boundary(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses, project: &Project) {
    let names_state = |full: &[String]| match full {
        [krate, module, item] if krate == "crate" && module == "state" => {
            item == "*" || project.state_structs.contains(item)
        }
        _ => false,
    };
    let mut hits: Vec<usize> = uses
        .leaves
        .iter()
        .filter(|(_, full)| names_state(full))
        .map(|(offset, _)| usize::from(*offset))
        .collect();
    hits.extend(
        root.descendants()
            .filter_map(ast::Path::cast)
            .filter(|path| {
                path.parent_path().is_none()
                    && !path
                        .syntax()
                        .ancestors()
                        .any(|ancestor| ancestor.kind() == SyntaxKind::USE)
            })
            .filter(|path| uses.resolve(path).is_some_and(|full| names_state(&full)))
            .map(|path| start(path.syntax())),
    );
    for offset in hits {
        cx.at(
            offset,
            "state-boundary",
            "view-model structs belong to app (writer) and ui (reader) only, so other modules would couple to their layout; pass plain values or model types instead".into(),
        );
    }
}

fn start(node: &SyntaxNode) -> usize {
    node.text_range().start().into()
}
