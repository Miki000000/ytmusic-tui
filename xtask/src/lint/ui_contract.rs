//! `ui::draw(frame, &Data, &mut ViewState)` lets the compiler keep the UI from writing `Data`,
//! but only while the UI keeps taking `&Data` and `ViewState` keeps holding only view state.

use ra_ap_syntax::SyntaxNode;
use ra_ap_syntax::ast::{self, AstNode as _, HasName as _};

use super::Cx;
use super::paths::Uses;
use super::project_rules::DATA_ROOT;

const VIEW_ROOT: &str = "ViewState";
/// List selection, scroll offsets and decoded images: what a renderer may change.
const VIEW_FIELD_TYPES: [&str; 3] = ["ListState", "u16", "Option<StatefulProtocol>"];

/// In `src/ui*`, `Data` may only be named behind a shared reference.
pub fn ui_mut_data(cx: &mut Cx<'_>, root: &SyntaxNode, uses: &Uses) {
    for ty in root.descendants().filter_map(ast::PathType::cast) {
        let names_data = ty
            .path()
            .and_then(|path| uses.resolve(&path))
            .is_some_and(|full| full == ["crate", "state", DATA_ROOT]);
        let shared = ty
            .syntax()
            .parent()
            .and_then(ast::RefType::cast)
            .is_some_and(|reference| reference.mut_token().is_none());
        if names_data && !shared {
            cx.at(
                ty.syntax().text_range().start().into(),
                "ui-mut-data",
                format!("the ui may only take `&{DATA_ROOT}`, since anything else lets it write the view model that only app may write; take `&{DATA_ROOT}`"),
            );
        }
    }
}

/// In `src/state.rs`, every `ViewState` field must be one of `VIEW_FIELD_TYPES`.
pub fn view_state_fields(cx: &mut Cx<'_>, root: &SyntaxNode) {
    const RULE: &str = "view-state-fields";
    let Some(view) = root
        .descendants()
        .filter_map(ast::Struct::cast)
        .find(|item| item.name().is_some_and(|name| name.text() == VIEW_ROOT))
    else {
        cx.diag(
            1,
            RULE,
            format!("`{VIEW_ROOT}` is not defined here, so nothing is checked and the rule is silently off; update VIEW_ROOT"),
        );
        return;
    };
    let field_types = view.syntax().descendants().filter_map(|node| {
        ast::RecordField::cast(node.clone())
            .and_then(|field| field.ty())
            .or_else(|| ast::TupleField::cast(node).and_then(|field| field.ty()))
    });
    for ty in field_types {
        let written: String = ty.syntax().text().to_string().split_whitespace().collect();
        if !VIEW_FIELD_TYPES.contains(&written.as_str()) {
            cx.at(
                ty.syntax().text_range().start().into(),
                RULE,
                format!(
                    "`{written}` is not view state, and the ui may mutate `{VIEW_ROOT}`; keep data in the app-owned `Data` and only {} here",
                    VIEW_FIELD_TYPES.join(", ")
                ),
            );
        }
    }
}
