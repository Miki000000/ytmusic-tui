use std::collections::BTreeMap;
use std::path::Path;

use ra_ap_syntax::ast::{self, AstNode as _, HasArgList as _, HasGenericArgs as _, HasName as _};
use ra_ap_syntax::{SyntaxElement, SyntaxKind, SyntaxNode};

use super::Cx;
use super::paths::Uses;
use super::project::{DATA_FILES, DATA_ROOT, Project};

const AUTH: &str = "src/auth.rs";
const PLAYBACK: [&str; 2] = ["src/player.rs", "src/app/prefetch.rs"];
/// Every path a rule is scoped to; the lint refuses to run if one matches no file, since a
/// rename would otherwise switch the rule off without a trace.
pub const SCOPED_PATHS: [&str; 7] = [
    AUTH,
    "src/player.rs",
    "src/app/prefetch.rs",
    "src/ui.rs",
    "src/ui/",
    DATA_FILES[0],
    DATA_FILES[1],
];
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
    error_types(cx, root, uses);
    unresolved_globs(cx, uses);
    if path == Path::new(AUTH) {
        credential_files(cx, root, uses);
    }
    if PLAYBACK.iter().any(|scoped| path == Path::new(scoped)) {
        playback_cookies(cx, root, uses);
    }
    let in_ui = path == Path::new("src/ui.rs") || path.starts_with("src/ui");
    let in_app = path == Path::new("src/app.rs") || path.starts_with("src/app");
    let owner =
        in_ui || in_app || path == Path::new("src/state.rs") || path == Path::new("src/main.rs");
    if path.starts_with("src") && !owner {
        state_boundary(cx, root, uses, project);
    }
    if DATA_FILES.iter().any(|scoped| path == Path::new(scoped)) {
        data_interior_mutability(cx, path, root, project);
    }
    if path == Path::new(DATA_FILES[0]) {
        super::ui_contract::view_state_fields(cx, root);
    }
    if in_ui {
        super::ui_contract::ui_mut_data(cx, root, uses);
    }
}

fn start(node: &SyntaxNode) -> usize {
    node.text_range().start().into()
}

/// `&Data` keeps the UI from writing only if nothing inside can be mutated through `&`.
fn data_interior_mutability(cx: &mut Cx<'_>, path: &Path, root: &SyntaxNode, project: &Project) {
    const RULE: &str = "data-interior-mutability";
    if path == Path::new(DATA_FILES[0]) && !project.data_types.contains(DATA_ROOT) {
        cx.diag(
            1,
            RULE,
            format!("`{DATA_ROOT}` is not defined here, so nothing is checked; update DATA_ROOT"),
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
                    format!("`{text}` lets the UI mutate `{DATA_ROOT}` through a shared reference; move it out of the view model"),
                );
            }
        }
    }
}

fn joined(full: &[String]) -> Vec<&str> {
    full.iter().map(String::as_str).collect()
}

fn unresolved_globs(cx: &mut Cx<'_>, uses: &Uses) {
    for (offset, module) in uses.opaque_globs() {
        cx.at(
            offset.into(),
            "unresolved-glob",
            format!("cannot resolve glob import `{module}::*`; import the names you use"),
        );
    }
}

fn error_types(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    for ty in root.descendants().filter_map(ast::PathType::cast) {
        let Some(path) = ty.path() else { continue };
        let is_box = uses.resolve(&path).is_some_and(|full| {
            matches!(
                joined(&full).as_slice(),
                ["Box"] | ["std" | "alloc", "boxed", "Box"]
            )
        });
        if is_box && boxes_std_error(&path, uses) {
            cx.at(
                start(ty.syntax()),
                "forbidden-error-types",
                "`Box<dyn Error>`: use color_eyre::Report".into(),
            );
        }
    }
}

fn boxes_std_error(path: &ast::Path, uses: &Uses) -> bool {
    let bounds = path
        .segment()
        .and_then(|segment| segment.generic_arg_list())
        .and_then(|list| list.generic_args().next())
        .and_then(|arg| match arg {
            ast::GenericArg::TypeArg(type_arg) => type_arg.ty(),
            ast::GenericArg::AssocTypeArg(_)
            | ast::GenericArg::ConstArg(_)
            | ast::GenericArg::LifetimeArg(_) => None,
        })
        .and_then(|ty| {
            let ast::Type::DynTraitType(dyn_trait) = ty else {
                return None;
            };
            dyn_trait.type_bound_list()
        });
    bounds
        .into_iter()
        .flat_map(|list| list.bounds())
        .any(|bound| {
            let Some(ast::Type::PathType(bound_ty)) = bound.ty() else {
                return false;
            };
            bound_ty
                .path()
                .and_then(|bound_path| uses.resolve(&bound_path))
                .is_some_and(|full| {
                    matches!(joined(&full).as_slice(), ["std" | "core", "error", "Error"])
                })
        })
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
                "`{}` creates files with the umask mode; use OpenOptions with .mode(0o600)",
                full.join("::")
            ),
        )),
        ["std" | "tokio", "fs", "create_dir" | "create_dir_all"] => Some((
            DIR_RULE,
            format!(
                "`{}` creates directories with the umask mode; use DirBuilder with .mode(0o700)",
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
                "build this in one chain ending in `.{}()` so its mode is checkable",
                self.terminal
            ))
        } else if creates && !private {
            Some(format!(
                "what this creates must use `.mode({:#o})` (a literal or a `const` of it)",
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
                "playback must not use cookies (yt-dlp web clients need JS challenge solving)"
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
                "playback must not reach `crate::auth`".into(),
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
            "view-model structs belong to app (writer) and ui (reader) only".into(),
        );
    }
}
