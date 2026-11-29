//! Facts gathered from every file before linting, since per-file rules cannot otherwise see
//! `src/state.rs` from `src/ui/*` or a callee's body from its caller.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use ra_ap_syntax::ast::{self, AstNode as _, HasName as _, SelfParamKind};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

use super::blocking;
use super::paths::{Uses, segments};

/// The view-model type the UI reads; everything reachable from it must be free of interior
/// mutability, since the UI's read-only access is what keeps it from writing.
pub const DATA_ROOT: &str = "State";
pub const DATA_FILES: [&str; 2] = ["src/state.rs", "src/model.rs"];

#[derive(Debug, Clone, Copy)]
pub struct SourceFileRef<'a> {
    pub path: &'a str,
    pub text: &'a str,
}

#[derive(Debug, Default)]
pub struct Project {
    pub state_structs: BTreeSet<String>,
    /// A name taking `&mut self` under any type counts as a write, since receivers are untyped.
    pub read_methods: BTreeSet<String>,
    /// Types of `DATA_FILES` reachable from `DATA_ROOT` through field types.
    pub data_types: BTreeSet<String>,
    crates: BTreeMap<String, CrateFacts>,
}

/// A crate function as calls name it: a module path, or a method of an `impl` in a file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum FnKey {
    Path(String),
    Method { file: String, name: String },
}

impl FnKey {
    fn shown(&self) -> String {
        match self {
            Self::Path(path) => path.trim_start_matches("crate::").to_owned(),
            Self::Method { name, .. } => format!("self.{name}()"),
        }
    }
}

#[derive(Debug, Clone)]
struct BlockSite {
    file: String,
    line: usize,
    what: String,
}

#[derive(Debug, Default)]
struct FnInfo {
    direct: Option<BlockSite>,
    calls: BTreeSet<FnKey>,
}

#[derive(Debug)]
enum Blocking {
    Direct(BlockSite),
    Via(FnKey),
}

#[derive(Debug, Default)]
pub struct CrateFacts {
    /// `(arity, index)` of every `bool` parameter, keyed by method name.
    pub bool_methods: BTreeMap<String, BTreeSet<(usize, usize)>>,
    /// Same, keyed by the last path segment of free and associated functions.
    pub bool_functions: BTreeMap<String, BTreeSet<(usize, usize)>>,
    pub modules: BTreeSet<String>,
    pub types: BTreeSet<String>,
    functions: BTreeMap<FnKey, FnInfo>,
    blocking: BTreeMap<FnKey, Blocking>,
}

impl CrateFacts {
    /// `a → b → .is_dir() at src/x.rs:7`, or `None` when the callee never blocks.
    pub fn blocking_chain(&self, key: &FnKey) -> Option<String> {
        let mut hops = Vec::new();
        let mut current = key;
        loop {
            hops.push(format!("`{}`", current.shown()));
            match self.blocking.get(current)? {
                Blocking::Direct(site) => {
                    let path = hops.join(" → ");
                    return Some(format!(
                        "{path} → `{}` at {}:{}",
                        site.what, site.file, site.line
                    ));
                }
                Blocking::Via(next) => current = next,
            }
        }
    }

    /// Fixed point over the call graph: a function blocks if its body does or if it calls one
    /// that does. Iterating to a fixed point instead of recursing makes cycles harmless.
    fn close_over_calls(&mut self) {
        self.blocking = self
            .functions
            .iter()
            .filter_map(|(key, func)| Some((key.clone(), Blocking::Direct(func.direct.clone()?))))
            .collect();
        loop {
            let newly: Vec<(FnKey, FnKey)> = self
                .functions
                .iter()
                .filter(|(key, _)| !self.blocking.contains_key(*key))
                .filter_map(|(key, func)| {
                    let callee = func
                        .calls
                        .iter()
                        .find(|callee| self.blocking.contains_key(*callee))?;
                    Some((key.clone(), callee.clone()))
                })
                .collect();
            if newly.is_empty() {
                return;
            }
            self.blocking.extend(
                newly
                    .into_iter()
                    .map(|(key, callee)| (key, Blocking::Via(callee))),
            );
        }
    }
}

/// Where a file sits in its crate, to turn written call paths into `FnKey`s.
#[derive(Debug, Clone)]
pub struct FileOrigin {
    module: Vec<String>,
    path: String,
}

impl FileOrigin {
    pub fn new(path: &str) -> Self {
        Self {
            module: module_of(path),
            path: path.to_owned(),
        }
    }

    pub fn call_key(
        &self,
        path: &ast::Path,
        uses: &Uses,
        anchor: Option<&SyntaxNode>,
    ) -> Option<FnKey> {
        let written = segments(path)?;
        let resolved = uses.resolve_at(path, anchor)?;
        let full = match (resolved.first()?.as_str(), written.first()?.as_str()) {
            ("crate", _) => resolved,
            (_, "self") => [&self.module[..], written.get(1..)?].concat(),
            (_, "super") => {
                let parent = self.module.get(..self.module.len().checked_sub(1)?)?;
                [parent, written.get(1..)?].concat()
            }
            (_, "Self") => return Some(self.method_key(written.last()?)),
            _ => [&self.module[..], &written[..]].concat(),
        };
        Some(FnKey::Path(full.join("::")))
    }

    pub fn method_key(&self, name: &str) -> FnKey {
        FnKey::Method {
            file: self.path.clone(),
            name: name.to_owned(),
        }
    }
}

pub struct FileFacts<'p> {
    pub facts: Option<&'p CrateFacts>,
    pub origin: FileOrigin,
}

impl Project {
    pub fn build(files: &[SourceFileRef<'_>]) -> Self {
        let text_of = |wanted: &str| {
            files
                .iter()
                .find(|file| file.path == wanted)
                .map(|file| file.text)
        };
        let data_roots: Vec<SyntaxNode> = DATA_FILES
            .iter()
            .filter_map(|wanted| text_of(wanted))
            .map(super::parse)
            .collect();
        let mut project = Self {
            state_structs: text_of("src/state.rs")
                .map(|state| struct_names(&super::parse(state)))
                .unwrap_or_default(),
            read_methods: read_methods(&data_roots),
            data_types: reachable_types(&data_roots),
            crates: BTreeMap::new(),
        };
        for file in files {
            let facts = project
                .crates
                .entry(crate_of(file.path).to_owned())
                .or_default();
            collect_items(facts, file);
        }
        for facts in project.crates.values_mut() {
            facts.close_over_calls();
        }
        project
    }

    pub fn file(&self, path: &Path) -> FileFacts<'_> {
        let path = path.to_string_lossy().into_owned();
        FileFacts {
            facts: self.crates.get(crate_of(&path)),
            origin: FileOrigin::new(&path),
        }
    }
}

fn crate_of(path: &str) -> &'static str {
    if path.starts_with("xtask/") {
        "xtask"
    } else {
        "main"
    }
}

/// `src/ui/lists.rs` is `crate::ui::lists`; `main.rs` and `lib.rs` are the crate root.
fn module_of(path: &str) -> Vec<String> {
    let relative = path
        .strip_prefix("xtask/src/")
        .or_else(|| path.strip_prefix("src/"))
        .unwrap_or(path);
    let stem = relative.strip_suffix(".rs").unwrap_or(relative);
    std::iter::once("crate")
        .chain(
            stem.split('/')
                .filter(|part| !matches!(*part, "main" | "lib")),
        )
        .map(str::to_owned)
        .collect()
}

fn struct_names(root: &SyntaxNode) -> BTreeSet<String> {
    names_of(root.descendants().filter_map(ast::Struct::cast)).collect()
}

fn read_methods(roots: &[SyntaxNode]) -> BTreeSet<String> {
    let (mut reads, mut writes) = (BTreeSet::new(), BTreeSet::new());
    for function in roots
        .iter()
        .flat_map(SyntaxNode::descendants)
        .filter_map(ast::Fn::cast)
    {
        let (Some(name), Some(receiver)) = (
            function.name(),
            function.param_list().and_then(|params| params.self_param()),
        ) else {
            continue;
        };
        let target = if receiver.kind() == SelfParamKind::MutRef {
            &mut writes
        } else {
            &mut reads
        };
        target.extend([name.text().to_owned()]);
    }
    reads.difference(&writes).cloned().collect()
}

/// Breadth-first from `DATA_ROOT` over the type names used in each type's fields.
fn reachable_types(roots: &[SyntaxNode]) -> BTreeSet<String> {
    let fields: BTreeMap<String, BTreeSet<String>> = roots
        .iter()
        .flat_map(SyntaxNode::descendants)
        .filter_map(ast::Adt::cast)
        .filter_map(|adt| {
            let name = adt.name()?.text().to_owned();
            let used = adt
                .syntax()
                .descendants()
                .filter_map(ast::NameRef::cast)
                .map(|used| used.text().to_owned())
                .collect();
            Some((name, used))
        })
        .collect();
    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::from([DATA_ROOT.to_owned()]);
    while let Some(name) = queue.pop_front() {
        let Some(used) = fields.get(&name) else {
            continue;
        };
        if seen.insert(name) {
            queue.extend(used.iter().cloned());
        }
    }
    seen
}

fn names_of<N: ast::HasName>(items: impl Iterator<Item = N>) -> impl Iterator<Item = String> {
    items
        .filter_map(|item| item.name())
        .map(|name| name.text().to_owned())
}

fn collect_items(facts: &mut CrateFacts, file: &SourceFileRef<'_>) {
    let root = super::parse(file.text);
    let uses = Uses::new(&root);
    let origin = FileOrigin::new(file.path);
    facts.modules.extend(origin.module.iter().skip(1).cloned());
    facts
        .modules
        .extend(names_of(root.descendants().filter_map(ast::Module::cast)));
    facts
        .types
        .extend(names_of(root.descendants().filter_map(ast::Adt::cast)));
    facts
        .types
        .extend(names_of(root.descendants().filter_map(ast::Trait::cast)));
    for function in root.descendants().filter_map(ast::Fn::cast) {
        let Some(name) = function.name().map(|name| name.text().to_owned()) else {
            continue;
        };
        let params = function.param_list();
        let is_method = params
            .as_ref()
            .and_then(ast::ParamList::self_param)
            .is_some();
        let target = if is_method {
            &mut facts.bool_methods
        } else {
            &mut facts.bool_functions
        };
        target
            .entry(name.clone())
            .or_default()
            .extend(bool_positions(params.as_ref()));
        if function.async_token().is_none() {
            record_function(facts, file, &function, &origin, &uses);
        }
    }
}

fn bool_positions(params: Option<&ast::ParamList>) -> Vec<(usize, usize)> {
    let list: Vec<ast::Param> = params
        .into_iter()
        .flat_map(ast::ParamList::params)
        .collect();
    list.iter()
        .enumerate()
        .filter(|(_, param)| param.ty().is_some_and(|ty| ty.syntax().text() == "bool"))
        .map(|(index, _)| (list.len(), index))
        .collect()
}

fn function_key(function: &ast::Fn, name: &str, origin: &FileOrigin) -> FnKey {
    let in_impl = function
        .syntax()
        .ancestors()
        .take_while(|node| node.kind() != SyntaxKind::MODULE)
        .any(|node| matches!(node.kind(), SyntaxKind::IMPL | SyntaxKind::TRAIT));
    if in_impl {
        return origin.method_key(name);
    }
    let mut inline_mods: Vec<String> =
        names_of(function.syntax().ancestors().filter_map(ast::Module::cast)).collect();
    inline_mods.reverse();
    FnKey::Path(
        [&origin.module[..], &inline_mods[..], &[name.to_owned()]]
            .concat()
            .join("::"),
    )
}

fn record_function(
    facts: &mut CrateFacts,
    file: &SourceFileRef<'_>,
    function: &ast::Fn,
    origin: &FileOrigin,
    uses: &Uses,
) {
    let (Some(name), Some(body)) = (function.name(), function.body()) else {
        return;
    };
    let found = blocking::sync_body(body.syntax(), uses, origin);
    let direct = found.sites.into_iter().next().map(|site| BlockSite {
        file: file.path.to_owned(),
        line: file
            .text
            .get(..site.offset)
            .map_or(1, |before| before.matches('\n').count() + 1),
        what: site.what,
    });
    let func = facts
        .functions
        .entry(function_key(function, name.text(), origin))
        .or_default();
    if func.direct.is_none() {
        func.direct = direct;
    }
    func.calls
        .extend(found.calls.into_iter().map(|call| call.key));
}

#[cfg(test)]
mod tests {
    use super::module_of;

    #[test]
    fn module_paths_follow_the_file_tree() {
        assert_eq!(module_of("src/main.rs"), ["crate"]);
        assert_eq!(module_of("src/ui/lists.rs"), ["crate", "ui", "lists"]);
        assert_eq!(
            module_of("xtask/src/lint/paths.rs"),
            ["crate", "lint", "paths"]
        );
    }
}
