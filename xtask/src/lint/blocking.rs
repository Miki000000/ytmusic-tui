use ra_ap_syntax::ast::{self, AstNode as _};
use ra_ap_syntax::{SyntaxKind, SyntaxNode, WalkEvent};

use super::Cx;
use super::flow;
use super::macros::{self, Body};
use super::paths::Uses;
use super::project::{CrateFacts, FileFacts, FileOrigin, FnKey, enclosing_type};
use super::types;

const RULE: &str = "blocking-in-async";
const PROBE_RULE: &str = "blocking-fs-probe";
const TRANSITIVE_RULE: &str = "blocking-transitive";
const UNANALYZABLE_RULE: &str = "unanalyzable-macro";
/// No async API shares these names, so the receiver type does not matter.
const ALWAYS_BLOCKING: [&str; 7] = [
    "block_on",
    "blocking_recv",
    "blocking_send",
    "blocking_lock",
    "blocking_read",
    "blocking_write",
    "recv_timeout",
];
/// No future has these methods, so a `.recv()` feeding one is std's blocking `recv`.
const RESULT_ONLY: [&str; 10] = [
    "unwrap",
    "expect",
    "ok",
    "err",
    "is_ok",
    "is_err",
    "unwrap_or",
    "unwrap_or_else",
    "unwrap_or_default",
    "map_err",
];
const STDIN_READS: [&str; 6] = [
    "read_line",
    "read_to_string",
    "read_to_end",
    "read_exact",
    "read",
    "lines",
];
/// `Path`/`PathBuf` methods that stat or read the filesystem; tokio's versions are awaited.
const FS_PROBES: [&str; 10] = [
    "exists",
    "try_exists",
    "is_file",
    "is_dir",
    "is_symlink",
    "metadata",
    "symlink_metadata",
    "read_dir",
    "read_link",
    "canonicalize",
];
/// `(constructor the chain starts from, blocking methods on the value it builds)`.
const CHAIN_BLOCKERS: [(&[&str], &[&str]); 9] = [
    (
        &["std", "process", "Command", "new"],
        &["output", "status", "wait", "wait_with_output"],
    ),
    (&["std", "io", "stdin"], &STDIN_READS),
    (&["std", "thread", "spawn"], &["join"]),
    (&["std", "thread", "Builder", "new"], &["join"]),
    (
        &["std", "net", "TcpListener", "bind"],
        &["accept", "incoming"],
    ),
    (
        &["std", "net", "UdpSocket", "bind"],
        &["recv_from", "send_to", "recv", "send"],
    ),
    (&["std", "sync", "Barrier", "new"], &["wait"]),
    (&["std", "fs", "OpenOptions", "new"], &["open"]),
    (&["std", "fs", "File", "options"], &["open"]),
];

pub struct Site {
    pub offset: usize,
    pub rule: &'static str,
    pub what: String,
}

impl Site {
    /// Probes and unanalyzable macros are reported where they are, but do not make a function a
    /// blocker for its callers: a probe's receiver may be a value that was already awaited.
    pub fn blocks(&self) -> bool {
        self.rule == RULE
    }
}

/// A call into a function of this crate, resolved later against the crate's call graph. Several
/// keys when the callee's module is unknown (a glob import), of which at most one exists.
pub struct Call {
    pub offset: usize,
    pub keys: Vec<FnKey>,
    pub shown: String,
}

#[derive(Default)]
pub struct Found {
    pub sites: Vec<Site>,
    pub calls: Vec<Call>,
}

enum Finding {
    Site(&'static str, String),
    Call(Vec<FnKey>, String),
}

struct Walk<'w> {
    uses: &'w Uses,
    origin: &'w FileOrigin,
    facts: Option<&'w CrateFacts>,
    anchor: Option<&'w SyntaxNode>,
    map: &'w dyn Fn(usize) -> usize,
}

pub fn check(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses, file: &FileFacts<'_>) {
    let walk = Walk {
        uses,
        origin: &file.origin,
        facts: file.facts,
        anchor: None,
        map: &|offset| offset,
    };
    let mut found = Found::default();
    async_bodies(root, None, &walk, &mut found);
    for site in found.sites {
        let msg = match site.rule {
            PROBE_RULE => format!(
                "`{}` hits the filesystem inside async code and stalls the runtime worker; use `tokio::fs` or move it into `spawn_blocking`",
                site.what
            ),
            UNANALYZABLE_RULE => format!(
                "`{}` has arms this linter cannot read, so blocking calls inside go unchecked; write the arms as `pattern = future => handler`",
                site.what
            ),
            _ => format!(
                "blocking `{}` inside async code stalls the runtime worker; use the async equivalent (`tokio::fs`, `tokio::time::sleep`, `tokio::process`) or move it into `spawn_blocking`/`std::thread`",
                site.what
            ),
        };
        cx.at(site.offset, site.rule, msg);
    }
    let Some(facts) = file.facts else { return };
    for call in found.calls {
        if let Some(chain) = call.keys.iter().find_map(|key| facts.blocking_chain(key)) {
            cx.at(
                call.offset,
                TRANSITIVE_RULE,
                format!(
                    "`{}` blocks: {chain}; that stalls the runtime worker, so break the chain at the first link by making that callee async or calling it through `spawn_blocking`",
                    call.shown
                ),
            );
        }
    }
}

/// What a sync function body blocks on and which crate functions it calls, for the call graph.
pub fn sync_body(
    body: &SyntaxNode,
    uses: &Uses,
    origin: &FileOrigin,
    facts: Option<&CrateFacts>,
) -> Found {
    let walk = Walk {
        uses,
        origin,
        facts,
        anchor: None,
        map: &|offset| offset,
    };
    let mut found = Found::default();
    visit_body(body, &walk, &mut found);
    found
}

/// `wrapper` is the synthetic `async fn` of a macro expansion: its body is not async code.
fn async_bodies(root: &SyntaxNode, wrapper: Option<&SyntaxNode>, walk: &Walk<'_>, out: &mut Found) {
    for node in root
        .descendants()
        .filter(|node| is_async(node) && Some(node) != wrapper)
    {
        visit_body(&node, walk, out);
    }
    for mac in root.descendants().filter_map(ast::MacroCall::cast) {
        if let Body::Parsed(expansion) = macros::expand(&mac, walk.anchor) {
            let inner = |offset| (walk.map)(expansion.map(offset));
            let nested = Walk {
                anchor: Some(&expansion.anchor),
                map: &inner,
                ..*walk
            };
            let inner_wrapper = expansion
                .root
                .children()
                .find(|node| node.kind() == SyntaxKind::FN);
            async_bodies(&expansion.root, inner_wrapper.as_ref(), &nested, out);
        }
    }
}

fn is_async(node: &SyntaxNode) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::FN | SyntaxKind::BLOCK_EXPR | SyntaxKind::CLOSURE_EXPR
    ) && node
        .children_with_tokens()
        .any(|element| element.kind() == SyntaxKind::ASYNC_KW)
}

/// Nested async bodies and macro-nested async bodies are left to `async_bodies`.
fn visit_body(body: &SyntaxNode, walk: &Walk<'_>, out: &mut Found) {
    let mut events = body.preorder();
    while let Some(event) = events.next() {
        let WalkEvent::Enter(node) = event else {
            continue;
        };
        if node == *body {
            continue;
        }
        if is_async(&node) || node.kind() == SyntaxKind::FN || runs_elsewhere(&node) {
            events.skip_subtree();
            continue;
        }
        if let Some(mac) = ast::MacroCall::cast(node.clone()) {
            visit_macro(&mac, walk, out);
            continue;
        }
        let Some((finding, at)) = classify(&node, walk) else {
            continue;
        };
        let offset = (walk.map)(at);
        match finding {
            Finding::Site(rule, what) => out.sites.push(Site { offset, rule, what }),
            Finding::Call(keys, shown) => out.calls.push(Call {
                offset,
                keys,
                shown,
            }),
        }
    }
}

fn visit_macro(mac: &ast::MacroCall, walk: &Walk<'_>, out: &mut Found) {
    match macros::expand(mac, walk.anchor) {
        Body::Parsed(expansion) => {
            let inner = |offset| (walk.map)(expansion.map(offset));
            let nested = Walk {
                anchor: Some(&expansion.anchor),
                map: &inner,
                ..*walk
            };
            let body = expansion
                .root
                .children()
                .find(|node| node.kind() == SyntaxKind::FN)
                .and_then(|wrapper| {
                    wrapper
                        .children()
                        .find(|node| node.kind() == SyntaxKind::BLOCK_EXPR)
                });
            if let Some(body) = body {
                visit_body(&body, &nested, out);
            }
        }
        Body::Opaque => {}
        Body::Unanalyzable(name) => out.sites.push(Site {
            offset: (walk.map)(mac.syntax().text_range().start().into()),
            rule: UNANALYZABLE_RULE,
            what: format!("{name}!"),
        }),
    }
}

/// These closures run off the executor, so blocking inside them is the sanctioned pattern.
fn runs_elsewhere(node: &SyntaxNode) -> bool {
    if node.kind() != SyntaxKind::CLOSURE_EXPR {
        return false;
    }
    let Some(call) = node
        .parent()
        .filter(|parent| parent.kind() == SyntaxKind::ARG_LIST)
        .and_then(|args| args.parent())
    else {
        return false;
    };
    let name = ast::CallExpr::cast(call.clone())
        .and_then(|call| call.expr())
        .and_then(|callee| {
            let ast::Expr::PathExpr(path_expr) = callee else {
                return None;
            };
            path_expr.path()?.segment()?.name_ref()
        })
        .or_else(|| ast::MethodCallExpr::cast(call).and_then(|method| method.name_ref()));
    name.is_some_and(|name| matches!(name.text(), "spawn" | "spawn_blocking"))
}

/// Method findings point at the method name, so in a chain split over lines they land on the
/// line of `.output()` rather than of `Command::new`.
fn classify(node: &SyntaxNode, walk: &Walk<'_>) -> Option<(Finding, usize)> {
    let at = node.text_range().start().into();
    if let Some(call) = ast::CallExpr::cast(node.clone()) {
        let ast::Expr::PathExpr(callee) = call.expr()? else {
            return None;
        };
        let path = callee.path()?;
        if let Some(full) = walk.uses.resolve_at(&path, walk.anchor)
            && blocking_path(&full)
        {
            return Some((Finding::Site(RULE, full.join("::")), at));
        }
        let keys = walk.origin.call_keys(&path, walk.uses, walk.anchor);
        return Some((Finding::Call(keys, path.syntax().text().to_string()), at));
    }
    let call = ast::MethodCallExpr::cast(node.clone())?;
    let name_ref = call.name_ref()?;
    let name = name_ref.text().to_owned();
    let name_at = name_ref.syntax().text_range().start().into();
    if method_blocks(&call, &name, walk) {
        return Some((Finding::Site(RULE, format!(".{name}()")), name_at));
    }
    if FS_PROBES.contains(&name.as_str()) && !awaited(call.syntax()) && !receiver_awaited(&call) {
        return Some((Finding::Site(PROBE_RULE, format!(".{name}()")), name_at));
    }
    let receiver = call.receiver()?;
    let owner_at = walk.anchor.unwrap_or_else(|| call.syntax());
    let on_self = matches!(&receiver, ast::Expr::PathExpr(path)
        if path.path().and_then(|full| full.as_single_name_ref()).is_some_and(|ident| ident.text() == "self"));
    let ty = if on_self {
        enclosing_type(owner_at)
    } else {
        walk.facts.and_then(|facts| {
            let scope = types::Scope {
                uses: walk.uses,
                facts,
                anchor: walk.anchor,
            };
            scope.receiver_type(&receiver, call.syntax(), owner_at)
        })
    }?;
    let shown = format!("{}.{name}()", receiver.syntax().text());
    Some((
        Finding::Call(vec![FnKey::Assoc { ty, name }], shown),
        name_at,
    ))
}

fn method_blocks(call: &ast::MethodCallExpr, name: &str, walk: &Walk<'_>) -> bool {
    if ALWAYS_BLOCKING.contains(&name) || (name == "recv" && feeds_result(call)) {
        return true;
    }
    let Some(root) = call
        .receiver()
        .and_then(|receiver| flow::chain_of(receiver.syntax()).root)
        .and_then(|root| root.expr())
        .and_then(|callee| walk.uses.resolve_expr_at(&callee, walk.anchor))
    else {
        return false;
    };
    CHAIN_BLOCKERS
        .iter()
        .any(|(start, methods)| *root == **start && methods.contains(&name))
}

fn blocking_path(full: &[String]) -> bool {
    let segs: Vec<&str> = full.iter().map(String::as_str).collect();
    match segs.as_slice() {
        [.., "block_on"]
        | ["std", "io", "read_to_string"]
        | ["std", "thread", "scope"]
        | ["std", "thread", "JoinHandle", "join"]
        | ["std", "sync", "Barrier", "wait"]
        | ["std", "net", "TcpListener", "accept" | "incoming"]
        | [
            "std",
            "net",
            "UdpSocket",
            "recv_from" | "send_to" | "recv" | "send",
        ] => true,
        [first, middle @ .., _]
            if !matches!(*first, "crate" | "self" | "super") && middle.contains(&"blocking") =>
        {
            true
        }
        ["std", "fs", name] => name.starts_with(|ch: char| ch.is_ascii_lowercase()),
        ["std", "fs", "File", name] => {
            matches!(*name, "open" | "create" | "create_new" | "open_buffered")
        }
        ["std", "thread", name] => {
            matches!(*name, "sleep" | "sleep_ms" | "park" | "park_timeout")
        }
        ["std", "net", "TcpStream", name] => matches!(*name, "connect" | "connect_timeout"),
        ["std", "sync", "Condvar", name] => name.starts_with("wait"),
        _ => false,
    }
}

fn awaited(call: &SyntaxNode) -> bool {
    let mut node = call.clone();
    while let Some(parent) = node
        .parent()
        .filter(|parent| parent.kind() == SyntaxKind::PAREN_EXPR)
    {
        node = parent;
    }
    node.parent()
        .is_some_and(|parent| parent.kind() == SyntaxKind::AWAIT_EXPR)
}

/// A probe on a value that came out of an `.await` (a tokio `Metadata`, `FileType`) reads
/// memory, not the filesystem: either the chain itself awaited, or the probe runs in a closure
/// handed to a method of an awaited chain.
fn receiver_awaited(call: &ast::MethodCallExpr) -> bool {
    let chain_awaits = |receiver: Option<ast::Expr>| {
        receiver.is_some_and(|receiver| flow::chain_of(receiver.syntax()).awaited)
    };
    chain_awaits(call.receiver())
        || call
            .syntax()
            .ancestors()
            .filter(|node| node.kind() == SyntaxKind::CLOSURE_EXPR)
            .filter_map(|closure| closure.parent()?.parent())
            .filter_map(ast::MethodCallExpr::cast)
            .any(|owner| chain_awaits(owner.receiver()))
}

fn feeds_result(call: &ast::MethodCallExpr) -> bool {
    let mut node = call.syntax().clone();
    while let Some(parent) = node
        .parent()
        .filter(|parent| parent.kind() == SyntaxKind::PAREN_EXPR)
    {
        node = parent;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    if parent.kind() == SyntaxKind::TRY_EXPR {
        return true;
    }
    if let Some(method) = ast::MethodCallExpr::cast(parent.clone()) {
        let is_receiver = method
            .receiver()
            .is_some_and(|receiver| *receiver.syntax() == node);
        return is_receiver
            && method
                .name_ref()
                .is_some_and(|name| RESULT_ONLY.contains(&name.text()));
    }
    matched_patterns(parent).iter().any(|pat| {
        let ast::Pat::TupleStructPat(tuple) = pat else {
            return false;
        };
        tuple
            .path()
            .and_then(|path| path.as_single_name_ref())
            .is_some_and(|name| matches!(name.text(), "Ok" | "Err"))
    })
}

fn matched_patterns(parent: SyntaxNode) -> Vec<ast::Pat> {
    ast::LetExpr::cast(parent.clone())
        .and_then(|binding| binding.pat())
        .or_else(|| ast::LetStmt::cast(parent.clone()).and_then(|binding| binding.pat()))
        .into_iter()
        .chain(
            ast::MatchExpr::cast(parent)
                .and_then(|scrutinee| scrutinee.match_arm_list())
                .into_iter()
                .flat_map(|arms| arms.arms())
                .filter_map(|arm| arm.pat()),
        )
        .collect()
}
