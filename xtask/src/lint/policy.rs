use std::collections::BTreeSet;
use std::path::Path;

use ra_ap_syntax::ast::{self, AstNode as _, HasName as _, SelfParamKind};
use ra_ap_syntax::{SyntaxElement, SyntaxKind, SyntaxNode};

use super::Cx;
use super::paths::Uses;
use ra_ap_syntax::ast::{HasArgList as _, HasGenericArgs as _};

/// Per-file linting cannot see `src/state.rs` from `src/ui/*`, so these are read up front.
#[derive(Debug, Default)]
pub struct Project {
    pub state_structs: BTreeSet<String>,
    /// A name taking `&mut self` under any type counts as a write, since receivers are untyped.
    pub read_methods: BTreeSet<String>,
}

impl Project {
    pub fn new(state: &str, others: &[&str]) -> Self {
        let state_root = super::parse(state);
        let state_structs = state_root
            .descendants()
            .filter_map(ast::Struct::cast)
            .filter_map(|s| s.name())
            .map(|n| n.text().to_owned())
            .collect();
        let (mut reads, mut writes) = (BTreeSet::new(), BTreeSet::new());
        for root in std::iter::once(state_root).chain(others.iter().map(|t| super::parse(t))) {
            for f in root.descendants().filter_map(ast::Fn::cast) {
                let (Some(name), Some(sp)) =
                    (f.name(), f.param_list().and_then(|p| p.self_param()))
                else {
                    continue;
                };
                let set = if sp.kind() == SelfParamKind::MutRef {
                    &mut writes
                } else {
                    &mut reads
                };
                set.extend([name.text().to_owned()]);
            }
        }
        Self {
            state_structs,
            read_methods: reads.difference(&writes).cloned().collect(),
        }
    }
}

pub fn check(cx: &mut Cx<'_>, path: &Path, root: &SyntaxNode, uses: &Uses, project: &Project) {
    error_types(cx, root, uses);
    if path == Path::new("src/auth.rs") {
        credential_files(cx, root, uses);
    }
    if path == Path::new("src/player.rs") || path == Path::new("src/app/prefetch.rs") {
        playback_cookies(cx, root, uses);
    }
    let in_ui = path == Path::new("src/ui.rs") || path.starts_with("src/ui");
    let in_app = path == Path::new("src/app.rs") || path.starts_with("src/app");
    let owner =
        in_ui || in_app || path == Path::new("src/state.rs") || path == Path::new("src/main.rs");
    if path.starts_with("src") && !owner {
        state_boundary(cx, root, uses, project);
    }
    if in_ui {
        super::ui_state::check(cx, root, uses, project);
    }
}

fn start(n: &SyntaxNode) -> usize {
    n.text_range().start().into()
}

fn error_types(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    for ty in root.descendants().filter_map(ast::PathType::cast) {
        let Some(path) = ty.path() else { continue };
        let is_box = uses.resolve(&path).is_some_and(|p| {
            matches!(
                p.iter().map(String::as_str).collect::<Vec<_>>().as_slice(),
                ["Box"] | ["std" | "alloc", "boxed", "Box"]
            )
        });
        let dyn_bounds = path
            .segment()
            .and_then(|s| s.generic_arg_list())
            .and_then(|l| l.generic_args().next())
            .and_then(|a| match a {
                ast::GenericArg::TypeArg(t) => t.ty(),
                ast::GenericArg::AssocTypeArg(_)
                | ast::GenericArg::ConstArg(_)
                | ast::GenericArg::LifetimeArg(_) => None,
            })
            .and_then(|t| {
                let ast::Type::DynTraitType(d) = t else {
                    return None;
                };
                d.type_bound_list()
            });
        let std_error = dyn_bounds.into_iter().flat_map(|l| l.bounds()).any(|b| {
            let Some(ast::Type::PathType(p)) = b.ty() else {
                return false;
            };
            p.path().and_then(|p| uses.resolve(&p)).is_some_and(|p| {
                matches!(
                    p.iter().map(String::as_str).collect::<Vec<_>>().as_slice(),
                    ["std" | "core", "error", "Error"]
                )
            })
        });
        if is_box && std_error {
            cx.at(
                start(ty.syntax()),
                "forbidden-error-types",
                "`Box<dyn Error>`: use color_eyre::Report".into(),
            );
        }
    }
}

fn credential_files(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    const RULE: &str = "credential-file-mode";
    for call in root.descendants().filter_map(ast::CallExpr::cast) {
        let Some(full) = call.expr().and_then(|e| uses.resolve_expr(&e)) else {
            continue;
        };
        let segs: Vec<&str> = full.iter().map(String::as_str).collect();
        let at = start(call.syntax());
        match segs.as_slice() {
            ["std" | "tokio", "fs", "write" | "copy"]
            | ["std" | "tokio", "fs", "File", "create" | "create_new"] => cx.at(
                at,
                RULE,
                format!(
                    "`{}` creates files with the umask mode; use OpenOptions with .mode(0o600)",
                    full.join("::")
                ),
            ),
            ["std" | "tokio", "fs", "OpenOptions", "new"]
            | ["std" | "tokio", "fs", "File", "options"] => {
                if let Some(msg) = open_options_problem(&call) {
                    cx.at(at, RULE, msg.into());
                }
            }
            _ => {}
        }
    }
}

/// A builder split across statements cannot be checked, so it must be one chain up to `.open()`.
fn open_options_problem(call: &ast::CallExpr) -> Option<&'static str> {
    let mut node = call.syntax().clone();
    let (mut creates, mut private, mut opens) = (false, false, false);
    while let Some(parent) = node.parent() {
        if matches!(
            parent.kind(),
            SyntaxKind::TRY_EXPR | SyntaxKind::AWAIT_EXPR | SyntaxKind::PAREN_EXPR
        ) {
            node = parent;
            continue;
        }
        let Some(m) = ast::MethodCallExpr::cast(parent.clone()) else {
            break;
        };
        if m.receiver().is_none_or(|r| *r.syntax() != node) {
            break;
        }
        let arg = m.arg_list().and_then(|a| a.args().next());
        let name = m
            .name_ref()
            .map(|n| n.text().to_owned())
            .unwrap_or_default();
        if name == "create" || name == "create_new" {
            creates |= !is_literal(arg.as_ref(), "false");
        } else if name == "mode" {
            private = int_value(arg.as_ref()) == Some(0o600);
        } else if name == "open" {
            opens = true;
        }
        node = parent;
    }
    if !opens {
        Some("build OpenOptions in one chain ending in `.open()` so its mode is checkable")
    } else if creates && !private {
        Some("files created here must use `.mode(0o600)`")
    } else {
        None
    }
}

fn is_literal(e: Option<&ast::Expr>, text: &str) -> bool {
    matches!(e, Some(ast::Expr::Literal(l)) if l.syntax().text() == text)
}

fn int_value(e: Option<&ast::Expr>) -> Option<u128> {
    let Some(ast::Expr::Literal(l)) = e else {
        return None;
    };
    let ast::LiteralKind::IntNumber(n) = l.kind() else {
        return None;
    };
    n.value().ok()
}

fn playback_cookies(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    for tok in root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .filter(|t| matches!(t.kind(), SyntaxKind::IDENT | SyntaxKind::STRING))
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
        if path.parent_path().is_none()
            && uses
                .resolve(&path)
                .is_some_and(|p| p.starts_with(&["crate".to_owned(), "auth".to_owned()]))
        {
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
        [c, s, item] if c == "crate" && s == "state" => {
            item == "*" || project.state_structs.contains(item)
        }
        _ => false,
    };
    let mut hits: Vec<usize> = uses
        .leaves
        .iter()
        .filter(|(_, full)| names_state(full))
        .map(|(at, _)| usize::from(*at))
        .collect();
    hits.extend(
        root.descendants()
            .filter_map(ast::Path::cast)
            .filter(|p| {
                p.parent_path().is_none()
                    && !p.syntax().ancestors().any(|a| a.kind() == SyntaxKind::USE)
            })
            .filter(|p| uses.resolve(p).is_some_and(|f| names_state(&f)))
            .map(|p| start(p.syntax())),
    );
    for at in hits {
        cx.at(
            at,
            "state-boundary",
            "view-model structs belong to app (writer) and ui (reader) only".into(),
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::lint::tests::{clean, rules, rules_at};

    #[test]
    fn forbidden_error_types() {
        for src in [
            "use std::error::Error;\nfn f() -> Result<(), Box<dyn Error>> { Ok(()) }",
            "fn f() -> Result<(), Box<dyn std::error::Error + Send + Sync>> { Ok(()) }",
            "fn f() -> Result<(), Box<dyn core::error::Error + Send + Sync + 'static>> { Ok(()) }",
            "use std::error::Error as E;\nfn f() -> Result<(), Box<dyn Send + E>> { Ok(()) }",
            "use std::error;\ntype Resultado<T> = Result<T, Box<dyn error::Error>>;",
        ] {
            assert_eq!(rules(src), ["forbidden-error-types"], "{src}");
        }
        clean(
            "fn f() -> color_eyre::Result<()> { Ok(()) }\nfn g(f: Box<dyn Fn()>, h: Box<dyn From<io::Error>>) {}",
        );
        clean("trait Error {}\nfn f(e: Box<dyn Error>) {}");
        clean("fn f(e: Box<dyn Fn() -> Result<(), String>>) {}");
    }

    #[test]
    fn credential_file_mode() {
        let auth = |src| rules_at("src/auth.rs", src);
        for src in [
            "fn f() { std::fs::write(p, t); }",
            "use std::fs::File;\nfn f() { File::create(p); }",
            "use std::fs::OpenOptions;\nfn f() { OpenOptions::new().write(true).create(true).open(p); }",
            "fn f() { std::fs::OpenOptions::new().create(true).mode(0o644).open(p); }",
            "fn f() { let mut o = std::fs::OpenOptions::new(); o.create(true); }",
        ] {
            assert_eq!(auth(src), ["credential-file-mode"], "{src}");
        }
        for src in [
            "fn f() { std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p)?; }",
            "fn f() { std::fs::OpenOptions::new().read(true).open(p); }",
            "fn f() { std::fs::read_to_string(p); }",
        ] {
            assert_eq!(auth(src), Vec::<&str>::new(), "{src}");
        }
        clean("fn f() { std::fs::write(p, t); }");
    }

    #[test]
    fn playback_cookies() {
        let player = |src| rules_at("src/player.rs", src);
        assert_eq!(
            player("fn f() { cmd.arg(\"--cookies-from-browser\"); }"),
            ["playback-cookies"]
        );
        assert_eq!(
            player("fn f() { let cookies = load(); }"),
            ["playback-cookies"]
        );
        assert_eq!(
            player("fn f() { crate::auth::load(); }"),
            ["playback-cookies"]
        );
        assert_eq!(
            player("fn f() { cmd.arg(format!(\"--cookies={p}\")); }"),
            ["playback-cookies"]
        );
        assert_eq!(
            player(
                "// cookies stay out, since playback is anonymous\nfn f() { cmd.arg(\"--no-cookies\"); }"
            ),
            Vec::<&str>::new()
        );
        assert_eq!(
            rules_at("src/auth.rs", "fn f() { cmd.arg(\"--cookies\"); }"),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn state_boundary() {
        let src =
            "use crate::state::{LibrarySection, State};\nfn f(s: &crate::state::QueueState) {}";
        let project = crate::lint::Project::new(
            "struct State;\nstruct QueueState;\nenum LibrarySection {}",
            &[],
        );
        let at = |path| {
            crate::lint::lint_source(std::path::Path::new(path), src, &project)
                .iter()
                .map(|d| d.rule)
                .collect::<Vec<_>>()
        };
        assert_eq!(at("src/api.rs"), ["state-boundary", "state-boundary"]);
        assert_eq!(at("src/app/keys.rs"), Vec::<&str>::new());
        assert_eq!(at("xtask/src/main.rs"), Vec::<&str>::new());
    }
}
