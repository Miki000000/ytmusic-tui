//! Rules about what code and comments say about themselves: leftovers, notes to the reviewer,
//! lint attributes that are too wide, tests that prove nothing.

use ra_ap_syntax::ast::{self, AstNode as _, HasName as _};
use ra_ap_syntax::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken};

use super::Cx;
use super::attrs;
use super::comments::words;
use super::project::{CrateFacts, FileFacts};
use super::test_rules;

/// Phrases that announce unfinished work; matched as whole words, in comments and strings.
const DEFERRAL_PHRASES: [&[&str]; 4] = [
    &["for", "now"],
    &["not", "yet", "implemented"],
    &["in", "a", "real", "implementation"],
    &["for", "simplicity"],
];
/// Single words that mean the same, but only in comments, since a string may name one legitimately.
const DEFERRAL_WORDS: [&str; 3] = ["stub", "placeholder", "dummy"];
const TEMPORARY_NOUNS: [&str; 4] = ["fix", "workaround", "solution", "hack"];
/// A comment that tells the history of an edit instead of the reason for the code.
const NARRATIVE_PHRASES: [&[&str]; 5] = [
    &["now", "uses"],
    &["previously"],
    &["no", "longer"],
    &["changed", "to"],
    &["as", "requested"],
];
const LINT_GROUPS: [&str; 18] = [
    "warnings",
    "unused",
    "clippy::all",
    "clippy::pedantic",
    "clippy::nursery",
    "clippy::restriction",
    "clippy::style",
    "clippy::complexity",
    "clippy::perf",
    "clippy::correctness",
    "clippy::suspicious",
    "clippy::cargo",
    "rust_2018_idioms",
    "rust_2021_compatibility",
    "rust_2024_compatibility",
    "future_incompatible",
    "nonstandard_style",
    "let_underscore",
];
const VERSION_WORDS: [&str; 7] = [
    "_old",
    "_fixed",
    "_improved",
    "_enhanced",
    "_backup",
    "_updated",
    "_refactored",
];
/// Attributes that change nothing about how a function is called.
const NEUTRAL_ATTRS: [&str; 7] = [
    "doc",
    "inline",
    "must_use",
    "expect",
    "deprecated",
    "cold",
    "track_caller",
];

pub fn check(cx: &mut Cx<'_>, root: &SyntaxNode, file: &FileFacts<'_>) {
    token_rules(cx, root);
    test_assertions(cx, root);
    blanket_expect(cx, root);
    version_suffixes(cx, root);
    const_names(cx, root);
    if let Some(facts) = file.facts {
        unused_underscore_params(cx, root, facts);
    }
}

fn start(node: &SyntaxNode) -> usize {
    node.text_range().start().into()
}

fn has_phrase(text: &[String], phrase: &[&str]) -> bool {
    text.windows(phrase.len())
        .any(|window| window.iter().zip(phrase).all(|(word, want)| word == want))
}

fn token_rules(cx: &mut Cx<'_>, root: &SyntaxNode) {
    for tok in root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
    {
        let offset = tok.text_range().start().into();
        if tok.kind() == SyntaxKind::STRING {
            let text = words(tok.text());
            if DEFERRAL_PHRASES
                .iter()
                .any(|phrase| has_phrase(&text, phrase))
            {
                cx.at(offset, "deferral-phrase", DEFERRAL_MSG.into());
            }
        } else if is_comment(tok.kind()) {
            comment_rules(cx, &tok, offset);
        }
    }
}

const DEFERRAL_MSG: &str = "this announces unfinished work, which tends to stay forever; finish it now, or delete the code that needs the excuse";

const fn is_comment(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::COMMENT | SyntaxKind::OUTER_DOC_COMMENT | SyntaxKind::INNER_DOC_COMMENT
    )
}

fn comment_rules(cx: &mut Cx<'_>, tok: &SyntaxToken, offset: usize) {
    let raw = tok.text().to_ascii_lowercase();
    let text = words(&raw);
    let temporary = text.windows(2).any(|pair| match pair {
        [first, second] => first == "temporary" && TEMPORARY_NOUNS.contains(&second.as_str()),
        _ => false,
    });
    let mock = text.iter().any(|word| word == "mock")
        && !tok.parent().is_some_and(|parent| attrs::in_test(&parent));
    let deferral = DEFERRAL_PHRASES
        .iter()
        .any(|phrase| has_phrase(&text, phrase))
        || text
            .iter()
            .any(|word| DEFERRAL_WORDS.contains(&word.as_str()))
        || temporary
        || mock;
    if deferral {
        cx.at(offset, "deferral-phrase", DEFERRAL_MSG.into());
    }
    let narrative = NARRATIVE_PHRASES
        .iter()
        .any(|phrase| has_phrase(&text, phrase))
        || raw.contains("fixed:");
    if narrative {
        cx.at(
            offset,
            "narrative-comment",
            "comments say why the code is the way it is, not how it changed; delete the history (git has it)".into(),
        );
    }
}

fn test_assertions(cx: &mut Cx<'_>, root: &SyntaxNode) {
    for function in root.descendants().filter_map(ast::Fn::cast) {
        let expects_panic = attrs::attrs_of(function.syntax())
            .any(|attr| attrs::path_of(&attr) == ["should_panic"]);
        let returns_result = function.ret_type().is_some_and(|returned| {
            returned
                .syntax()
                .descendants()
                .filter_map(ast::NameRef::cast)
                .any(|name| name.text() == "Result")
        });
        let (Some(body), Some(name)) = (function.body(), function.name()) else {
            continue;
        };
        if test_rules::is_test_fn(&function)
            && !expects_panic
            && !test_rules::can_fail(&body, returns_result)
        {
            cx.at(
                start(name.syntax()),
                "test-without-assertion",
                "this test cannot fail, so it proves nothing; assert something (`assert_eq!`), call `.expect(\"..\")` or `panic!` (both allowed in tests), use `?` in a `Result` test that does not end in a bare `Ok(..)`, or delete it".into(),
            );
        }
    }
}

/// Lint names in `#[allow(a, b::c, reason = "..")]`, each as written (`clippy::all`).
fn lint_names(attr: &ast::Attr) -> Vec<String> {
    let tokens = attrs::tokens_of(attr);
    let open = tokens.iter().position(|tok| tok == "(");
    let close = tokens.iter().rposition(|tok| tok == ")");
    let (Some(open), Some(close)) = (open, close) else {
        return Vec::new();
    };
    tokens
        .get(open + 1..close)
        .unwrap_or_default()
        .split(|tok| tok == ",")
        .filter(|chunk| !chunk.iter().any(|tok| tok == "="))
        .map(<[String]>::concat)
        .collect()
}

fn blanket_expect(cx: &mut Cx<'_>, root: &SyntaxNode) {
    for attr in root.descendants().filter_map(ast::Attr::cast) {
        let path = attrs::path_of(&attr);
        let Some(kind) = path
            .first()
            .filter(|name| matches!(name.as_str(), "allow" | "expect"))
        else {
            continue;
        };
        if attr.excl_token().is_some() {
            cx.at(
                start(attr.syntax()),
                "blanket-expect",
                format!("`#![{kind}(..)]` silences a lint for a whole module; put `#[expect(<lint>, reason = \"..\")]` on the one item that needs it"),
            );
            continue;
        }
        if let Some(group) = lint_names(&attr)
            .into_iter()
            .find(|lint| LINT_GROUPS.contains(&lint.as_str()))
        {
            cx.at(
                start(attr.syntax()),
                "blanket-expect",
                format!("`{group}` is a lint group and hides unrelated findings; name the one lint in `#[expect(<lint>, reason = \"..\")]`"),
            );
        }
    }
}

/// The name without its version suffix, `None` when it has none.
fn version_stem(name: &str) -> Option<&str> {
    let lower = name.to_ascii_lowercase();
    let numbered = lower.rsplit_once("_v").filter(|(stem, digits)| {
        !stem.is_empty() && !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit())
    });
    let cut = match numbered {
        Some((stem, _)) => stem.len(),
        None => VERSION_WORDS
            .iter()
            .find(|suffix| lower.len() > suffix.len() && lower.ends_with(*suffix))
            .map(|suffix| lower.len() - suffix.len())?,
    };
    name.get(..cut)
}

/// Where a definition lives: the kind of item and the scope its siblings share.
type DefScope = (&'static str, String);

fn start_of(node: &SyntaxNode) -> String {
    start(node).to_string()
}

/// The scope that holds `node`; every `impl` of one type is one scope, since methods meet there.
fn container(node: &SyntaxNode) -> String {
    let holder = node.ancestors().skip(1).find(|ancestor| {
        matches!(
            ancestor.kind(),
            SyntaxKind::SOURCE_FILE
                | SyntaxKind::MODULE
                | SyntaxKind::FN
                | SyntaxKind::TRAIT
                | SyntaxKind::IMPL
        )
    });
    holder.map_or_else(String::new, |found| {
        ast::Impl::cast(found.clone())
            .and_then(|item| item.self_ty())
            .map_or_else(
                || start_of(&found),
                |ty| format!("impl {}", ty.syntax().text()),
            )
    })
}

/// `None` for names this rule does not look at, such as a method of a trait impl.
fn def_scope(name: &ast::Name) -> Option<DefScope> {
    let parent = name.syntax().parent()?;
    let in_trait_impl = parent
        .ancestors()
        .skip(1)
        .find_map(ast::Impl::cast)
        .is_some_and(|item| item.trait_().is_some());
    match Some(parent.kind()) {
        Some(SyntaxKind::FN) if !in_trait_impl => Some(("fn", container(&parent))),
        Some(SyntaxKind::STRUCT) => Some(("struct", container(&parent))),
        Some(SyntaxKind::ENUM) => Some(("enum", container(&parent))),
        Some(SyntaxKind::CONST) => Some(("const", container(&parent))),
        Some(SyntaxKind::STATIC) => Some(("static", container(&parent))),
        Some(SyntaxKind::VARIANT) => parent
            .ancestors()
            .find(|node| node.kind() == SyntaxKind::ENUM)
            .map(|owner| ("variant", start_of(&owner))),
        Some(SyntaxKind::RECORD_FIELD) => parent
            .ancestors()
            .find(|node| matches!(node.kind(), SyntaxKind::STRUCT | SyntaxKind::VARIANT))
            .map(|owner| ("field", start_of(&owner))),
        Some(SyntaxKind::IDENT_PAT)
            if name
                .syntax()
                .ancestors()
                .any(|ancestor| ancestor.kind() == SyntaxKind::LET_STMT) =>
        {
            let owner = parent
                .ancestors()
                .find(|node| node.kind() == SyntaxKind::FN);
            Some(("let", owner.as_ref().map(start_of).unwrap_or_default()))
        }
        _ => None,
    }
}

fn version_suffixes(cx: &mut Cx<'_>, root: &SyntaxNode) {
    let defined: Vec<(DefScope, ast::Name)> = root
        .descendants()
        .filter_map(ast::Name::cast)
        .filter_map(|name| Some((def_scope(&name)?, name)))
        .collect();
    let known: std::collections::HashSet<(&DefScope, String)> = defined
        .iter()
        .map(|(scope, name)| (scope, name.text().to_owned()))
        .collect();
    for (scope, name) in &defined {
        let text = name.text();
        let Some(stem) = version_stem(text) else {
            continue;
        };
        if known.contains(&(scope, stem.to_owned())) {
            cx.at(
                start(name.syntax()),
                "version-suffix-ident",
                format!(
                    "`{text}` lives next to `{stem}`, so two versions of one thing exist; replace `{stem}` and drop the suffix"
                ),
            );
        }
    }
}

const SMALL_NUMBERS: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 8] = [
    "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

/// English words of `value`, as they would be written in a constant's name.
fn spelled(value: u128) -> Vec<&'static str> {
    let word = |table: &[&'static str], at: u128| {
        usize::try_from(at)
            .ok()
            .and_then(|index| table.get(index).copied())
            .unwrap_or_default()
    };
    let (head, rest) = match value {
        0..20 => return vec![word(&SMALL_NUMBERS, value)],
        20..100 => (vec![word(&TENS, value / 10 - 2)], value % 10),
        100..1000 => (
            vec![word(&SMALL_NUMBERS, value / 100), "hundred"],
            value % 100,
        ),
        _ => (
            [spelled(value / 1000), vec!["thousand"]].concat(),
            value % 1000,
        ),
    };
    if rest == 0 {
        head
    } else {
        [head, spelled(rest)].concat()
    }
}

fn const_names(cx: &mut Cx<'_>, root: &SyntaxNode) {
    let items = root
        .descendants()
        .filter_map(ast::Const::cast)
        .map(|item| (item.name(), item.body()))
        .chain(
            root.descendants()
                .filter_map(ast::Static::cast)
                .map(|item| (item.name(), item.body())),
        );
    for (name, body) in items {
        let (Some(name), Some(ast::Expr::Literal(literal))) = (name, body) else {
            continue;
        };
        let ast::LiteralKind::IntNumber(number) = literal.kind() else {
            continue;
        };
        let Some(value) = number.value().ok() else {
            continue;
        };
        let parts: Vec<String> = name
            .text()
            .split('_')
            .map(str::to_ascii_lowercase)
            .collect();
        let digits = value.to_string();
        let said = spelled(value);
        if parts.contains(&digits) || has_phrase(&parts, &said) {
            cx.at(
                start(name.syntax()),
                "const-named-after-value",
                format!(
                    "`{}` just spells its value `{value}`, so it lies when the value changes; name what the number means",
                    name.text()
                ),
            );
        }
    }
}

/// Whether the function's signature is dictated from outside, so a parameter it ignores is
/// not its own choice: a trait method, a foreign function, or one a framework attribute wires up.
fn signature_is_imposed(function: &ast::Fn) -> bool {
    let owner = function.syntax().ancestors().skip(1).find(|node| {
        matches!(
            node.kind(),
            SyntaxKind::IMPL | SyntaxKind::TRAIT | SyntaxKind::FN | SyntaxKind::MODULE
        )
    });
    let in_trait = owner.as_ref().is_some_and(|node| {
        node.kind() == SyntaxKind::TRAIT
            || ast::Impl::cast(node.clone()).is_some_and(|item| item.trait_().is_some())
    });
    let foreign = function.abi().is_some()
        || function.syntax().ancestors().any(|node| {
            matches!(
                node.kind(),
                SyntaxKind::EXTERN_BLOCK | SyntaxKind::EXTERN_ITEM_LIST
            )
        });
    let framework = attrs::attrs_of(function.syntax()).any(|attr| {
        !attrs::path_of(&attr)
            .first()
            .is_some_and(|name| NEUTRAL_ATTRS.contains(&name.as_str()))
    });
    let cfg_gated_body = function.body().is_some_and(|body| {
        body.syntax()
            .descendants()
            .filter_map(ast::Attr::cast)
            .any(|attr| {
                attrs::tokens_of(&attr)
                    .iter()
                    .find(|tok| !matches!(tok.as_str(), "#" | "!" | "["))
                    .is_some_and(|head| head == "cfg")
            })
    });
    in_trait || foreign || framework || cfg_gated_body
}

fn unused_underscore_params(cx: &mut Cx<'_>, root: &SyntaxNode, facts: &CrateFacts) {
    for function in root.descendants().filter_map(ast::Fn::cast) {
        let Some(fn_name) = function.name().map(|name| name.text().to_owned()) else {
            continue;
        };
        let ambiguous = facts.fn_names.get(&fn_name).is_some_and(|count| *count > 1);
        if ambiguous || facts.value_names.contains(&fn_name) || signature_is_imposed(&function) {
            continue;
        }
        for param in function
            .param_list()
            .into_iter()
            .flat_map(|list| list.params())
        {
            let Some(ast::Pat::IdentPat(pat)) = param.pat() else {
                continue;
            };
            let Some(name) = pat.name().filter(|name| name.text().starts_with('_')) else {
                continue;
            };
            cx.at(
                start(name.syntax()),
                "unused-underscore-param",
                format!("`{}` is a parameter of `{fn_name}` that nothing reads, and nothing outside it requires; remove it from the signature and its callers", name.text()),
            );
        }
    }
}
