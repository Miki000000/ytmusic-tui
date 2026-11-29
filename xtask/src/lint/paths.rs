use std::collections::BTreeMap;

use ra_ap_syntax::ast::{self, AstNode as _, HasName as _, PathSegmentKind};
use ra_ap_syntax::{SyntaxNode, TextSize};

pub struct Uses {
    /// `None` for a name imported from two paths, since picking either could misreport.
    names: BTreeMap<String, Option<Vec<String>>>,
    pub leaves: Vec<(TextSize, Vec<String>)>,
}

impl Uses {
    pub fn new(root: &SyntaxNode) -> Self {
        let mut leaves = Vec::new();
        let mut pairs = Vec::new();
        for tree in root
            .descendants()
            .filter_map(ast::Use::cast)
            .filter_map(|u| u.use_tree())
        {
            collect(&tree, &[], &mut leaves, &mut pairs);
        }
        pairs.sort();
        let names = pairs
            .chunk_by(|a, b| a.0 == b.0)
            .filter_map(|group| {
                let (name, path) = group.first()?;
                let unique = group.iter().all(|(_, p)| p == path);
                Some((name.clone(), unique.then(|| path.clone())))
            })
            .collect();
        Self { names, leaves }
    }

    pub fn resolve(&self, path: &ast::Path) -> Option<Vec<String>> {
        let segs = segments(path)?;
        let (first, rest) = segs.split_first()?;
        let mut full = match self.names.get(first) {
            Some(Some(p)) => p.clone(),
            Some(None) => return None,
            None => vec![first.clone()],
        };
        full.extend(rest.iter().cloned());
        Some(full)
    }

    pub fn resolve_expr(&self, expr: &ast::Expr) -> Option<Vec<String>> {
        let ast::Expr::PathExpr(p) = expr else {
            return None;
        };
        self.resolve(&p.path()?)
    }
}

pub fn segments(path: &ast::Path) -> Option<Vec<String>> {
    path.segments()
        .map(|s| match s.kind()? {
            PathSegmentKind::Name(n) => Some(n.text().to_owned()),
            PathSegmentKind::CrateKw => Some("crate".to_owned()),
            PathSegmentKind::SelfKw => Some("self".to_owned()),
            PathSegmentKind::SuperKw => Some("super".to_owned()),
            PathSegmentKind::SelfTypeKw => Some("Self".to_owned()),
            PathSegmentKind::Type { .. } => None,
        })
        .collect()
}

type Named = Vec<(String, Vec<String>)>;

fn collect(
    tree: &ast::UseTree,
    prefix: &[String],
    leaves: &mut Vec<(TextSize, Vec<String>)>,
    named: &mut Named,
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
    if full.last().is_some_and(|s| s == "self") {
        full.truncate(full.len() - 1);
    }
    let local = match tree.rename() {
        Some(r) if r.underscore_token().is_some() => None,
        Some(r) => r.name().map(|n| n.text().to_owned()),
        None => full.last().cloned(),
    };
    if let Some(local) = local {
        named.push((local, full.clone()));
    }
    leaves.push((offset, full));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(src: &str, path: &str) -> Option<Vec<String>> {
        let root = crate::lint::parse(&format!("{src}\nfn _w() {{ {path}(); }}"));
        let uses = Uses::new(&root);
        let call = root.descendants().filter_map(ast::CallExpr::cast).last()?;
        uses.resolve_expr(&call.expr()?)
    }

    #[test]
    fn resolves_through_imports() {
        let cases = [
            ("use std::fs;", "fs::read", Some("std::fs::read")),
            (
                "use std::fs::File;",
                "File::open",
                Some("std::fs::File::open"),
            ),
            (
                "use std::{io::{self, stdin}};",
                "stdin",
                Some("std::io::stdin"),
            ),
            (
                "use std::process::Command as Cmd;",
                "Cmd::new",
                Some("std::process::Command::new"),
            ),
            ("use tokio::fs;", "fs::read", Some("tokio::fs::read")),
            ("", "fs::read", Some("fs::read")),
            ("use std::fs;\nfn g() { use tokio::fs; }", "fs::read", None),
        ];
        for (src, path, want) in cases {
            let got = resolve(src, path).map(|p| p.join("::"));
            assert_eq!(got.as_deref(), want, "{src} / {path}");
        }
    }
}
