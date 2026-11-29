use std::collections::{BTreeMap, HashMap};

use ra_ap_syntax::ast::{self, AstNode as _, HasName as _, PathSegmentKind};
use ra_ap_syntax::{SyntaxKind, SyntaxNode, TextSize};

/// Globs over these modules hide which blocking function a bare name is.
const OPAQUE_GLOBS: [&[&str]; 7] = [
    &["std", "fs"],
    &["std", "io"],
    &["std", "io", "prelude"],
    &["std", "thread"],
    &["std", "net"],
    &["std", "process"],
    &["std", "sync"],
];

/// Imports of one `use`-bearing scope (file, inline `mod`, or block).
type Scope = BTreeMap<String, Option<Vec<String>>>;

type NamedImport = (String, Vec<String>);

pub struct Uses {
    /// `None` for a name imported twice in one scope, since picking either could misreport.
    scopes: HashMap<SyntaxNode, Scope>,
    pub leaves: Vec<(TextSize, Vec<String>)>,
    /// `use crate::x::*` / `super::*` / `self::*` of this crate, with the scope they sit in.
    globs: Vec<(SyntaxNode, Vec<String>)>,
}

impl Uses {
    pub fn new(root: &SyntaxNode) -> Self {
        let mut leaves = Vec::new();
        let mut globs = Vec::new();
        let mut by_scope: BTreeMap<usize, (SyntaxNode, Vec<NamedImport>)> = BTreeMap::new();
        for item in root.descendants().filter_map(ast::Use::cast) {
            let (Some(tree), Some(scope)) = (item.use_tree(), item.syntax().parent()) else {
                continue;
            };
            let entry = by_scope
                .entry(scope.text_range().start().into())
                .or_insert_with(|| (scope, Vec::new()));
            let before = leaves.len();
            collect(&tree, &[], &mut leaves, &mut entry.1);
            for (_, full) in leaves.iter().skip(before) {
                if let Some((star, module)) = full.split_last()
                    && star == "*"
                    && module
                        .first()
                        .is_some_and(|head| matches!(head.as_str(), "crate" | "self" | "super"))
                {
                    globs.push((entry.0.clone(), module.to_vec()));
                }
            }
        }
        let scopes = by_scope
            .into_values()
            .map(|(scope, mut pairs)| {
                pairs.sort();
                (scope, dedupe(&pairs))
            })
            .collect();
        Self {
            scopes,
            leaves,
            globs,
        }
    }

    /// `anchor` is a node of the linted file where `path` is written; macro expansions pass
    /// the macro call, so their paths see the imports in scope at the call.
    pub fn resolve_at(&self, path: &ast::Path, anchor: Option<&SyntaxNode>) -> Option<Vec<String>> {
        let segs = segments(path)?;
        let (first, rest) = segs.split_first()?;
        let start = anchor.cloned().unwrap_or_else(|| path.syntax().clone());
        let mut full = vec![first.clone()];
        for scope in start.ancestors() {
            if let Some(found) = self.scopes.get(&scope).and_then(|names| names.get(first)) {
                full = found.clone()?;
                break;
            }
            // Items of an inline `mod` do not inherit the parent's imports, so the walk stops here.
            if scope.kind() == SyntaxKind::MODULE {
                break;
            }
        }
        full.extend(rest.iter().cloned());
        Some(full)
    }

    pub fn resolve(&self, path: &ast::Path) -> Option<Vec<String>> {
        self.resolve_at(path, None)
    }

    pub fn resolve_expr_at(
        &self,
        expr: &ast::Expr,
        anchor: Option<&SyntaxNode>,
    ) -> Option<Vec<String>> {
        let ast::Expr::PathExpr(path_expr) = expr else {
            return None;
        };
        self.resolve_at(&path_expr.path()?, anchor)
    }

    /// Crate-local globs visible at `at`, innermost scope first; like named imports, a glob of
    /// an outer scope is not visible inside an inline `mod`.
    pub fn crate_globs_at(&self, at: &SyntaxNode) -> Vec<(SyntaxNode, Vec<String>)> {
        let mut found = Vec::new();
        for scope in at.ancestors() {
            found.extend(
                self.globs
                    .iter()
                    .filter(|(owner, _)| *owner == scope)
                    .cloned(),
            );
            if scope.kind() == SyntaxKind::MODULE {
                break;
            }
        }
        found
    }

    /// Glob imports whose names may shadow blocking std functions.
    pub fn opaque_globs(&self) -> impl Iterator<Item = (TextSize, String)> + '_ {
        self.leaves.iter().filter_map(|(offset, full)| {
            let (star, module) = full.split_last()?;
            let opaque = star == "*" && OPAQUE_GLOBS.iter().any(|glob| *glob == module);
            opaque.then(|| (*offset, module.join("::")))
        })
    }
}

fn dedupe(pairs: &[(String, Vec<String>)]) -> Scope {
    pairs
        .chunk_by(|left, right| left.0 == right.0)
        .filter_map(|group| {
            let (name, path) = group.first()?;
            let unique = group.iter().all(|(_, other)| other == path);
            Some((name.clone(), unique.then(|| path.clone())))
        })
        .collect()
}

pub fn segments(path: &ast::Path) -> Option<Vec<String>> {
    path.segments()
        .map(|segment| match segment.kind()? {
            PathSegmentKind::Name(name) => Some(name.text().to_owned()),
            PathSegmentKind::CrateKw => Some("crate".to_owned()),
            PathSegmentKind::SelfKw => Some("self".to_owned()),
            PathSegmentKind::SuperKw => Some("super".to_owned()),
            PathSegmentKind::SelfTypeKw => Some("Self".to_owned()),
            PathSegmentKind::Type { .. } => None,
        })
        .collect()
}

fn collect(
    tree: &ast::UseTree,
    prefix: &[String],
    leaves: &mut Vec<(TextSize, Vec<String>)>,
    named: &mut Vec<(String, Vec<String>)>,
) {
    let mut full = prefix.to_vec();
    if let Some(path) = tree.path() {
        let Some(segs) = segments(&path) else { return };
        full.extend(segs);
    }
    if let Some(list) = tree.use_tree_list() {
        for sub in list.use_trees() {
            collect(&sub, &full, leaves, named);
        }
        return;
    }
    let offset = tree.syntax().text_range().start();
    if tree.star_token().is_some() {
        full.push("*".to_owned());
        leaves.push((offset, full));
        return;
    }
    if full.last().is_some_and(|last| last == "self") {
        full.truncate(full.len() - 1);
    }
    let local = match tree.rename() {
        Some(rename) if rename.underscore_token().is_some() => None,
        Some(rename) => rename.name().map(|name| name.text().to_owned()),
        None => full.last().cloned(),
    };
    if let Some(local) = local {
        named.push((local, full.clone()));
    }
    leaves.push((offset, full));
}

#[cfg(test)]
mod tests {
    use super::{Uses, ast};
    use ra_ap_syntax::ast::AstNode as _;

    fn resolve_last_call(src: &str) -> Option<String> {
        let root = crate::lint::parse(src);
        let uses = Uses::new(&root);
        let call = root.descendants().filter_map(ast::CallExpr::cast).last()?;
        let ast::Expr::PathExpr(callee) = call.expr()? else {
            return None;
        };
        uses.resolve(&callee.path()?).map(|full| full.join("::"))
    }

    #[test]
    fn resolves_through_imports() {
        let cases = [
            (
                "use std::fs;\nfn w() { fs::read(); }",
                Some("std::fs::read"),
            ),
            (
                "use std::fs::File;\nfn w() { File::open(); }",
                Some("std::fs::File::open"),
            ),
            (
                "use std::{io::{self, stdin}};\nfn w() { stdin(); }",
                Some("std::io::stdin"),
            ),
            (
                "use std::process::Command as Cmd;\nfn w() { Cmd::new(); }",
                Some("std::process::Command::new"),
            ),
            ("fn w() { fs::read(); }", Some("fs::read")),
        ];
        for (src, want) in cases {
            assert_eq!(resolve_last_call(src).as_deref(), want, "{src}");
        }
    }

    #[test]
    fn inner_use_shadows_only_inside_its_block() {
        let outer = "use std::fs;\nfn g() { use tokio::fs; }\nfn w() { fs::read(); }";
        let inner = "use std::fs;\nfn w() { use tokio::fs; fs::read(); }";
        let module = "use std::fs;\nmod m { fn w() { fs::read(); } }";
        assert_eq!(
            resolve_last_call(outer).as_deref(),
            Some("std::fs::read"),
            "outer"
        );
        assert_eq!(
            resolve_last_call(inner).as_deref(),
            Some("tokio::fs::read"),
            "inner"
        );
        assert_eq!(
            resolve_last_call(module).as_deref(),
            Some("fs::read"),
            "module"
        );
    }
}
