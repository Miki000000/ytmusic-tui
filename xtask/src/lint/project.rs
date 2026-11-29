//! Facts gathered from every file before linting, since per-file rules cannot otherwise see
//! `src/state.rs` from `src/ui/*` or a callee's body from its caller.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use ra_ap_syntax::ast::{self, AstNode as _, HasGenericArgs as _, HasName as _};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

use super::blocking::{self, Site};
use super::paths::{Uses, segments};
use super::project_rules::{DATA_FILES, DATA_ROOT, STATE_FILE};
use super::types;

#[derive(Debug, Clone, Copy)]
pub struct SourceFileRef<'a> {
    pub path: &'a str,
    pub text: &'a str,
}

#[derive(Debug, Default)]
pub struct Project {
    pub state_structs: BTreeSet<String>,
    /// Types of `DATA_FILES` reachable from `DATA_ROOT` through field types.
    pub data_types: BTreeSet<String>,
    crates: BTreeMap<String, CrateFacts>,
}

/// A crate function as calls name it: a module path, or `Type::name` for anything defined in
/// an `impl` or `trait`, however many files or modules that `impl` is split over.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum FnKey {
    Path(String),
    Assoc { ty: String, name: String },
}

impl FnKey {
    fn shown(&self) -> String {
        match self {
            Self::Path(path) => path.trim_start_matches("crate::").to_owned(),
            Self::Assoc { ty, name } => format!("{ty}::{name}"),
        }
    }
}

/// Name of the type whose `impl` (or the `trait`) the node sits in.
pub fn enclosing_type(at: &SyntaxNode) -> Option<String> {
    let owner = at
        .ancestors()
        .find(|node| matches!(node.kind(), SyntaxKind::IMPL | SyntaxKind::TRAIT))?;
    if let Some(item) = ast::Impl::cast(owner.clone()) {
        let ast::Type::PathType(ty) = item.self_ty()? else {
            return None;
        };
        return Some(ty.path()?.segment()?.name_ref()?.text().to_owned());
    }
    Some(ast::Trait::cast(owner)?.name()?.text().to_owned())
}

/// `segs` as absolute `crate::…` segments, given the module the path is written in.
fn absolute(segs: &[String], module: &[String]) -> Vec<String> {
    let rest = |skip: usize| segs.get(skip..).unwrap_or_default();
    match segs.first().map(String::as_str) {
        Some("crate") => segs.to_vec(),
        Some("self") => [module, rest(1)].concat(),
        Some("super") => {
            let ups = segs.iter().take_while(|seg| *seg == "super").count();
            let keep = module.len().saturating_sub(ups).max(1);
            [module.get(..keep).unwrap_or_default(), rest(ups)].concat()
        }
        _ => [module, segs].concat(),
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
    /// `(name, arity)` of every method / free or associated function of the crate, true when
    /// some definition of that name and arity declares a `Result` in its return type.
    pub method_returns: BTreeMap<(String, usize), bool>,
    pub function_returns: BTreeMap<(String, usize), bool>,
    /// How many functions of the crate share each name, so a name that is not unique is never
    /// trusted to mean one function.
    pub fn_names: BTreeMap<String, usize>,
    /// Functions named as a value (passed, stored, returned) rather than called.
    pub value_names: BTreeSet<String>,
    pub modules: BTreeSet<String>,
    pub types: BTreeSet<String>,
    /// `(struct, field)` to the crate type the field holds, looking through `&`/`Arc`/`Rc`/`Box`.
    pub field_types: BTreeMap<(String, String), String>,
    /// `(type, name)` of every associated function without `self` that returns `Self`, mapped to
    /// whether the return is wrapped in `Result`/`Option` (so callers must unwrap it).
    pub constructors: BTreeMap<(String, String), bool>,
    functions: BTreeMap<FnKey, FnInfo>,
    blocking: BTreeMap<FnKey, Blocking>,
}

impl CrateFacts {
    /// Whether a path names this crate's own item; `None` when it cannot be told.
    pub fn owns(&self, path: &ast::Path, uses: &Uses, anchor: Option<&SyntaxNode>) -> Option<bool> {
        let written = segments(path)?;
        let resolved = uses.resolve_at(path, anchor)?;
        let first = resolved.first()?.as_str();
        let unimported = written.len() == 1 && resolved == written;
        Some(
            unimported
                || matches!(first, "crate" | "self" | "super" | "Self")
                || self.modules.contains(first)
                || self.types.contains(first),
        )
    }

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
}

impl FileOrigin {
    pub fn new(path: &str) -> Self {
        Self {
            module: module_of(path),
        }
    }

    /// The module of `at`: this file's, plus the inline `mod`s around the node.
    fn module_at(&self, at: &SyntaxNode) -> Vec<String> {
        let mut inline: Vec<String> =
            names_of(at.ancestors().filter_map(ast::Module::cast)).collect();
        inline.reverse();
        [&self.module[..], &inline[..]].concat()
    }

    /// Every function a call path may mean. More than one only when the name came from a glob
    /// of this crate, whose contents are not known until the whole crate is read.
    pub fn call_keys(
        &self,
        path: &ast::Path,
        uses: &Uses,
        anchor: Option<&SyntaxNode>,
    ) -> Vec<FnKey> {
        let at = anchor.unwrap_or_else(|| path.syntax());
        let Some(written) = segments(path) else {
            return Vec::new();
        };
        if let [owner, name] = written.as_slice()
            && owner == "Self"
        {
            return Self::method_key(at, name).into_iter().collect();
        }
        let Some(resolved) = uses.resolve_at(path, anchor) else {
            return Vec::new();
        };
        if let [.., ty, name] = resolved.as_slice()
            && ty.starts_with(char::is_uppercase)
        {
            let (ty, name) = (ty.clone(), name.clone());
            return vec![FnKey::Assoc { ty, name }];
        }
        let path_key = |segs: Vec<String>| FnKey::Path(segs.join("::"));
        let mut keys = vec![path_key(absolute(&resolved, &self.module_at(at)))];
        if let [name] = written.as_slice()
            && resolved == written
        {
            for (scope, glob) in uses.crate_globs_at(at) {
                let base = absolute(&glob, &self.module_at(&scope));
                keys.push(path_key([base, vec![name.clone()]].concat()));
            }
        }
        keys
    }

    /// `self.name()` or `Self::name()` written at `at`.
    pub fn method_key(at: &SyntaxNode, name: &str) -> Option<FnKey> {
        Some(FnKey::Assoc {
            ty: enclosing_type(at)?,
            name: name.to_owned(),
        })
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
            state_structs: text_of(STATE_FILE)
                .map(|state| struct_names(&super::parse(state)))
                .unwrap_or_default(),
            data_types: reachable_types(&data_roots),
            crates: BTreeMap::new(),
        };
        let parsed: Vec<(&SourceFileRef<'_>, SyntaxNode, Uses)> = files
            .iter()
            .map(|file| {
                let root = super::parse(file.text);
                let uses = Uses::new(&root);
                (file, root, uses)
            })
            .collect();
        for (file, root, _) in &parsed {
            let facts = project
                .crates
                .entry(crate_of(file.path).to_owned())
                .or_default();
            collect_items(facts, file, root);
        }
        for (file, root, uses) in &parsed {
            if let Some(facts) = project.crates.get_mut(crate_of(file.path)) {
                let fields = field_types(facts, root, uses);
                facts.field_types.extend(fields);
            }
        }
        for (file, root, uses) in &parsed {
            if let Some(facts) = project.crates.get_mut(crate_of(file.path)) {
                record_functions(facts, file, root, uses);
            }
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

fn collect_items(facts: &mut CrateFacts, file: &SourceFileRef<'_>, root: &SyntaxNode) {
    facts
        .modules
        .extend(FileOrigin::new(file.path).module.into_iter().skip(1));
    facts
        .modules
        .extend(names_of(root.descendants().filter_map(ast::Module::cast)));
    facts
        .types
        .extend(names_of(root.descendants().filter_map(ast::Adt::cast)));
    facts
        .types
        .extend(names_of(root.descendants().filter_map(ast::Trait::cast)));
    record_values(facts, root);
    for function in root.descendants().filter_map(ast::Fn::cast) {
        record_signature(facts, &function);
    }
}

/// Needs every type of the crate known, so it runs after `collect_items` of all files.
fn field_types(
    facts: &CrateFacts,
    root: &SyntaxNode,
    uses: &Uses,
) -> Vec<((String, String), String)> {
    let scope = types::Scope {
        uses,
        facts,
        anchor: None,
    };
    root.descendants()
        .filter_map(ast::Struct::cast)
        .filter_map(|item| {
            let owner = item.name()?.text().to_owned();
            let ast::FieldList::RecordFieldList(list) = item.field_list()? else {
                return None;
            };
            Some(
                list.fields()
                    .filter_map(|field| {
                        let name = field.name()?.text().to_owned();
                        let ty = scope.local_type(&field.ty()?)?;
                        Some(((owner.clone(), name), ty))
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .flatten()
        .collect()
}

/// Needs field types and constructors of the whole crate, so it runs last.
fn record_functions(
    facts: &mut CrateFacts,
    file: &SourceFileRef<'_>,
    root: &SyntaxNode,
    uses: &Uses,
) {
    let origin = FileOrigin::new(file.path);
    for function in root.descendants().filter_map(ast::Fn::cast) {
        if function.async_token().is_none() {
            record_function(facts, file, &function, &origin, uses);
        }
    }
}

/// Functions named without being called: passed on, stored, returned.
fn record_values(facts: &mut CrateFacts, root: &SyntaxNode) {
    for path in root.descendants().filter_map(ast::PathExpr::cast) {
        let called = path
            .syntax()
            .parent()
            .and_then(ast::CallExpr::cast)
            .and_then(|call| call.expr())
            .is_some_and(|callee| callee.syntax() == path.syntax());
        let last = path.path().and_then(|full| full.segment()?.name_ref());
        if let (false, Some(last)) = (called, last) {
            facts.value_names.extend([last.text().to_owned()]);
        }
    }
}

/// What callers can see of a function: its name, arity, bool parameters and whether it returns
/// a `Result`.
fn record_signature(facts: &mut CrateFacts, function: &ast::Fn) {
    let Some(fn_name) = function.name().map(|name| name.text().to_owned()) else {
        return;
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
        .entry(fn_name.clone())
        .or_default()
        .extend(bool_positions(params.as_ref()));
    let arity = params.as_ref().map_or(0, |list| list.params().count());
    let returns_result = function
        .ret_type()
        .and_then(|returned| returned.ty())
        .is_some_and(|ty| {
            ty.syntax()
                .descendants()
                .filter_map(ast::NameRef::cast)
                .any(|segment| segment.text() == "Result")
        });
    let returns = if is_method {
        &mut facts.method_returns
    } else {
        &mut facts.function_returns
    };
    *returns.entry((fn_name.clone(), arity)).or_default() |= returns_result;
    if !is_method
        && let Some(owner) = enclosing_type(function.syntax())
        && let Some(wrapped) = function
            .ret_type()
            .and_then(|returned| returned.ty())
            .and_then(|ty| returns_owner(&ty, &owner))
    {
        facts
            .constructors
            .extend([((owner, fn_name.clone()), wrapped)]);
    }
    *facts.fn_names.entry(fn_name).or_default() += 1;
}

/// `Some(false)` for `Self` or the owner itself, `Some(true)` for `Result<Self..>`/`Option<Self>`.
fn returns_owner(ty: &ast::Type, owner: &str) -> Option<bool> {
    let ast::Type::PathType(path_type) = ty else {
        return None;
    };
    let segment = path_type.path()?.segment()?;
    let name = segment.name_ref()?.text().to_owned();
    if name == "Self" || name == owner {
        return Some(false);
    }
    let inner = segment
        .generic_arg_list()?
        .generic_args()
        .find_map(|arg| ast::TypeArg::cast(arg.syntax().clone())?.ty())?;
    (matches!(name.as_str(), "Result" | "Option") && returns_owner(&inner, owner) == Some(false))
        .then_some(true)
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
    let owner = function
        .syntax()
        .ancestors()
        .skip(1)
        .find(|node| {
            matches!(
                node.kind(),
                SyntaxKind::IMPL | SyntaxKind::TRAIT | SyntaxKind::FN | SyntaxKind::MODULE
            )
        })
        .filter(|node| matches!(node.kind(), SyntaxKind::IMPL | SyntaxKind::TRAIT));
    if let Some(ty) = owner.as_ref().and_then(enclosing_type) {
        return FnKey::Assoc {
            ty,
            name: name.to_owned(),
        };
    }
    FnKey::Path(
        [&origin.module_at(function.syntax())[..], &[name.to_owned()]]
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
    let found = blocking::sync_body(body.syntax(), uses, origin, Some(facts));
    let direct = found
        .sites
        .into_iter()
        .find(Site::blocks)
        .map(|site| BlockSite {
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
        .extend(found.calls.into_iter().flat_map(|call| call.keys));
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
