use std::collections::BTreeSet;

use ra_ap_syntax::ast::{self, AstNode as _, HasArgList as _, HasName as _};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

use super::Cx;
use super::macros::{self, Body};
use super::paths::{Uses, segments};
use super::policy::Project;

const RULE: &str = "ui-state-write";
const MUTABLE_FIELDS: [&str; 3] = ["list", "scroll", "cover"];
const PROJECTORS: [&str; 7] = [
    "as_mut",
    "as_deref_mut",
    "iter_mut",
    "get_mut",
    "first_mut",
    "last_mut",
    "values_mut",
];
/// Behind `&mut`, a by-value `self` call only compiles for `Copy`, so these never write.
const STD_READS: &[&str] = &[
    "as_deref",
    "as_ref",
    "as_slice",
    "as_str",
    "chars",
    "clone",
    "cloned",
    "contains",
    "copied",
    "first",
    "get",
    "is_empty",
    "is_none",
    "is_some",
    "is_some_and",
    "is_none_or",
    "iter",
    "last",
    "len",
    "map_or",
    "map_or_else",
    "to_owned",
    "to_string",
    "trim",
    "lines",
    "elapsed",
    "eq",
    "starts_with",
    "ends_with",
    "unwrap_or",
    "unwrap_or_default",
    "as_secs",
    "as_secs_f64",
    "as_millis",
    "keys",
    "values",
    "saturating_sub",
    "min",
    "max",
    "selected",
    "offset",
    "split",
    "char_indices",
    "is_ascii",
    "chunks",
    "windows",
    "position",
    "zip",
];

struct Ctx<'p> {
    reads: BTreeSet<&'p str>,
    local_fns: BTreeSet<String>,
    local_mods: BTreeSet<String>,
    uses: &'p Uses,
}

pub fn check(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses, project: &Project) {
    let ctx = Ctx {
        reads: STD_READS
            .iter()
            .copied()
            .chain(project.read_methods.iter().map(String::as_str))
            .collect(),
        local_fns: names(root.descendants().filter_map(ast::Fn::cast)),
        local_mods: names(root.descendants().filter_map(ast::Module::cast)),
        uses,
    };
    params(cx, root, uses);
    visit(cx, root, &|o| o, false, &ctx);
}

fn names<N: ast::HasName>(items: impl Iterator<Item = N>) -> BTreeSet<String> {
    items
        .filter_map(|i| i.name())
        .map(|n| n.text().to_owned())
        .collect()
}

/// Mutations are tracked through the name `state`, so a `&mut State` must not hide behind another.
fn params(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    for param in root.descendants().filter_map(ast::Param::cast) {
        let Some(ast::Type::RefType(r)) = param.ty() else {
            continue;
        };
        let Some(ast::Type::PathType(t)) = r.ty() else {
            continue;
        };
        let is_state = t
            .path()
            .and_then(|p| uses.resolve(&p))
            .is_some_and(|p| p == ["crate", "state", "State"]);
        let named_state = matches!(param.pat(), Some(ast::Pat::IdentPat(i))
            if i.name().is_some_and(|n| n.text() == "state"));
        if r.mut_token().is_some() && is_state && !named_state {
            cx.at(
                param.syntax().text_range().start().into(),
                RULE,
                "name a `&mut State` parameter `state` so its writes stay checkable".into(),
            );
        }
    }
}

fn visit(
    cx: &mut Cx<'_>,
    tree: &SyntaxNode,
    map: &dyn Fn(usize) -> usize,
    in_macro: bool,
    ctx: &Ctx<'_>,
) {
    for node in tree.descendants() {
        if let Some(mac) = ast::MacroCall::cast(node.clone())
            && let Body::Parsed(exp) = macros::expand(&mac)
        {
            visit(cx, &exp.root, &|o| map(exp.map(o)), true, ctx);
            continue;
        }
        if state_is_shared(&node) {
            continue;
        }
        if let Some(msg) = violation(&node, in_macro, ctx, ctx.uses) {
            cx.at(map(node.text_range().start().into()), RULE, msg);
        }
    }
}

fn violation(node: &SyntaxNode, in_macro: bool, ctx: &Ctx<'_>, uses: &Uses) -> Option<String> {
    if let Some(b) = ast::BinExpr::cast(node.clone())
        && matches!(b.op_kind(), Some(ast::BinaryOp::Assignment { .. }))
    {
        let chain = place(&b.lhs()?, "state").filter(|c| !allowed(c))?;
        return Some(format!("ui assigns to `{}`", show(&chain)));
    }
    if let Some(r) = ast::RefExpr::cast(node.clone())
        && r.mut_token().is_some()
    {
        let chain = place(&r.expr()?, "state").filter(|c| !allowed(c))?;
        return Some(format!("ui borrows `{}` mutably", show(&chain)));
    }
    if let Some(m) = ast::MethodCallExpr::cast(node.clone()) {
        let chain = place(&m.receiver()?, "state").filter(|c| !allowed(c))?;
        let name = m.name_ref()?.text().to_owned();
        let ok = ctx.reads.contains(name.as_str()) || projects_allowed(&m, &name);
        return (!ok).then(|| format!("`.{name}()` on `{}` may mutate it", show(&chain)));
    }
    let p = ast::PathExpr::cast(node.clone())?;
    let is_state = p.path()?.as_single_name_ref()?.text() == "state";
    (is_state && escapes(&p, in_macro, ctx, uses))
        .then(|| "`state` escapes; pass it only to ui functions or project a field".to_owned())
}

/// The compiler already forbids writes through `&State`, so those bodies need no check.
fn state_is_shared(node: &SyntaxNode) -> bool {
    let Some(f) = node.ancestors().find_map(ast::Fn::cast) else {
        return false;
    };
    f.param_list()
        .into_iter()
        .flat_map(|l| l.params())
        .any(|p| {
            let named_state = matches!(p.pat(), Some(ast::Pat::IdentPat(i))
            if i.name().is_some_and(|n| n.text() == "state"));
            let shared = matches!(p.ty(), Some(ast::Type::RefType(r)) if r.mut_token().is_none());
            named_state && shared
        })
}

fn show(chain: &[String]) -> String {
    std::iter::once("state")
        .chain(chain.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(".")
}

fn allowed(chain: &[String]) -> bool {
    chain.iter().any(|f| MUTABLE_FIELDS.contains(&f.as_str()))
}

fn place(e: &ast::Expr, root: &str) -> Option<Vec<String>> {
    if let ast::Expr::PathExpr(p) = e {
        return (p.path()?.as_single_name_ref()?.text() == root).then(Vec::new);
    }
    if let ast::Expr::FieldExpr(f) = e {
        let mut chain = place(&f.expr()?, root)?;
        chain.push(f.name_ref()?.text().to_owned());
        return Some(chain);
    }
    if let ast::Expr::IndexExpr(i) = e {
        let mut chain = place(&i.base()?, root)?;
        chain.push("[]".to_owned());
        return Some(chain);
    }
    if let ast::Expr::ParenExpr(p) = e {
        return place(&p.expr()?, root);
    }
    if let ast::Expr::PrefixExpr(p) = e
        && p.op_kind() == Some(ast::UnaryOp::Deref)
    {
        return place(&p.expr()?, root);
    }
    None
}

fn projects_allowed(call: &ast::MethodCallExpr, name: &str) -> bool {
    let Some(outer) = call.syntax().parent().and_then(ast::MethodCallExpr::cast) else {
        return false;
    };
    let receiver_is_call = outer
        .receiver()
        .is_some_and(|r| r.syntax() == call.syntax());
    let maps = outer.name_ref().is_some_and(|n| n.text() == "map");
    let Some(ast::Expr::ClosureExpr(c)) = outer.arg_list().and_then(|a| a.args().next()) else {
        return false;
    };
    let params: Vec<ast::Param> = c
        .param_list()
        .into_iter()
        .flat_map(|l| l.params())
        .collect();
    let Some(Some(ast::Pat::IdentPat(param))) = params.first().map(ast::Param::pat) else {
        return false;
    };
    let Some(param) = param.name().map(|n| n.text().to_owned()) else {
        return false;
    };
    let Some(ast::Expr::RefExpr(body)) = c.body() else {
        return false;
    };
    let narrowed = body.mut_token().is_some()
        && body
            .expr()
            .and_then(|e| place(&e, &param))
            .is_some_and(|chain| allowed(&chain));
    PROJECTORS.contains(&name) && receiver_is_call && maps && params.len() == 1 && narrowed
}

fn escapes(p: &ast::PathExpr, in_macro: bool, ctx: &Ctx<'_>, uses: &Uses) -> bool {
    let mut node = p.syntax().clone();
    while let Some(parent) = node.parent() {
        let deref = ast::PrefixExpr::cast(parent.clone())
            .is_some_and(|e| e.op_kind() == Some(ast::UnaryOp::Deref));
        if parent.kind() == SyntaxKind::PAREN_EXPR || deref {
            node = parent;
            continue;
        }
        let kind = parent.kind();
        if matches!(
            kind,
            SyntaxKind::FIELD_EXPR | SyntaxKind::METHOD_CALL_EXPR | SyntaxKind::INDEX_EXPR
        ) {
            return parent.first_child() != Some(node);
        }
        if kind == SyntaxKind::ARG_LIST {
            return !ui_callee(&parent, ctx, uses);
        }
        return !(kind == SyntaxKind::REF_EXPR || (in_macro && kind == SyntaxKind::ARRAY_EXPR));
    }
    true
}

fn ui_callee(args: &SyntaxNode, ctx: &Ctx<'_>, uses: &Uses) -> bool {
    let Some(ast::Expr::PathExpr(callee)) = args
        .parent()
        .and_then(ast::CallExpr::cast)
        .and_then(|c| c.expr())
    else {
        return false;
    };
    let Some(path) = callee.path() else {
        return false;
    };
    let segs = segments(&path).unwrap_or_default();
    match segs.as_slice() {
        [single] => ctx.local_fns.contains(single),
        [first, ..] if first == "self" || first == "super" || ctx.local_mods.contains(first) => {
            true
        }
        _ => uses
            .resolve(&path)
            .is_some_and(|p| p.starts_with(&["crate".to_owned(), "ui".to_owned()])),
    }
}

#[cfg(test)]
mod tests {
    use crate::lint::{Project, lint_source};

    fn ui(src: &str) -> Vec<&'static str> {
        let project = Project::new(
            "struct State;\nimpl QueueState { fn current_track(&self) {} fn next(&mut self) {} }",
            &[],
        );
        let src = format!("use crate::state::State;\n{src}");
        lint_source(std::path::Path::new("src/ui/lists.rs"), &src, &project)
            .iter()
            .map(|d| d.rule)
            .collect()
    }

    #[test]
    fn flags_writes_outside_allowed_fields() {
        for body in [
            "state.view = View::Queue;",
            "state.tick += 1;",
            "let q = &mut state.queue;",
            "state.queue.tracks.clear();",
            "state.queue.next();",
            "let acc = state.account.as_mut();",
            "let s = state;",
            "helper(&mut state.search);",
            "crate::app::poke(state);",
            "frame.render(x, state);",
            "for t in state.queue.tracks.iter_mut() {}",
            "println!(\"{}\", { state.tick = 0; 1 });",
        ] {
            let src = format!("fn draw(frame: &mut Frame, state: &mut State) {{ {body} }}");
            assert_eq!(ui(&src), ["ui-state-write"], "{body}");
        }
        assert_eq!(ui("fn draw(s: &mut State) {}"), ["ui-state-write"]);
    }

    #[test]
    fn spares_allowed_mutation_and_reads() {
        for body in [
            "frame.render_stateful_widget(w, a, &mut state.search.list);",
            "state.lyrics.scroll = 3;",
            "if let Some(c) = state.cover.as_mut() { draw_cover(c); }",
            "let list = state.account.as_mut().map(|a| &mut a.list);",
            "let n = state.queue.tracks.len();",
            "let t = state.queue.current_track();",
            "let q = &state.queue;",
            "lists::draw(frame, area, state);",
            "helper(state);",
            "super::theme::paint(state);",
            "let x = format!(\"{}\", state.tick);",
        ] {
            let src = format!(
                "mod lists;\nfn helper(state: &mut State) {{}}\nfn draw(frame: &mut Frame, state: &mut State) {{ {body} }}"
            );
            assert_eq!(ui(&src), Vec::<&str>::new(), "{body}");
        }
        assert_eq!(
            ui("fn bar(state: &State) { let s = state; }"),
            Vec::<&str>::new()
        );
    }
}
