//! Types of local receivers, just enough to turn `store.load()` into the `Store::load` call-graph
//! key: annotated parameters and `let`s, `self.field`, and `let x = Type::ctor(..)`. Anything
//! rebound by a pattern this module cannot read is unknown, never the earlier binding.

use ra_ap_syntax::SyntaxNode;
use ra_ap_syntax::ast::{self, AstNode as _, HasGenericArgs as _, HasName as _};

use super::paths::{Uses, segments};
use super::project::{CrateFacts, enclosing_type};

/// What the nearest binding of a name, looking outwards from a call, is.
enum Bound {
    Unbound,
    /// Rebound by a pattern that gives the name no readable type.
    Opaque,
    Let {
        ty: Option<ast::Type>,
        init: Option<ast::Expr>,
    },
    Param(Option<ast::Type>),
}

fn binds(pat: &ast::Pat, name: &str) -> bool {
    pat.syntax()
        .descendants()
        .filter_map(ast::IdentPat::cast)
        .any(|ident| ident.name().is_some_and(|bound| bound.text() == name))
}

fn is_exactly(pat: &ast::Pat, name: &str) -> bool {
    matches!(pat, ast::Pat::IdentPat(ident)
        if ident.pat().is_none() && ident.name().is_some_and(|bound| bound.text() == name))
}

/// Constructs that bind names for their body without being a `let`.
fn shadows(scope: &SyntaxNode, name: &str) -> bool {
    let binds_any = |pats: Vec<ast::Pat>| pats.iter().any(|pat| binds(pat, name));
    if let Some(closure) = ast::ClosureExpr::cast(scope.clone()) {
        return binds_any(
            closure
                .param_list()
                .into_iter()
                .flat_map(|list| list.params())
                .filter_map(|param| param.pat())
                .collect(),
        );
    }
    if let Some(looped) = ast::ForExpr::cast(scope.clone()) {
        return binds_any(looped.pat().into_iter().collect());
    }
    if let Some(arm) = ast::MatchArm::cast(scope.clone()) {
        return binds_any(arm.pat().into_iter().collect());
    }
    let condition = ast::IfExpr::cast(scope.clone())
        .and_then(|branch| branch.condition())
        .or_else(|| ast::WhileExpr::cast(scope.clone()).and_then(|looped| looped.condition()));
    condition.is_some_and(|condition| {
        binds_any(
            condition
                .syntax()
                .descendants()
                .filter_map(ast::LetExpr::cast)
                .filter_map(|test| test.pat())
                .collect(),
        )
    })
}

fn lookup(name: &str, at: &SyntaxNode) -> Bound {
    let at_start = at.text_range().start();
    for scope in at.ancestors().skip(1) {
        if let Some(list) = ast::StmtList::cast(scope.clone()) {
            let found = list
                .statements()
                .filter_map(|stmt| match stmt {
                    ast::Stmt::LetStmt(binding) => Some(binding),
                    ast::Stmt::ExprStmt(_) | ast::Stmt::Item(_) => None,
                })
                .filter(|binding| binding.syntax().text_range().end() <= at_start)
                .filter(|binding| binding.pat().is_some_and(|pat| binds(&pat, name)))
                .last();
            if let Some(binding) = found {
                let exact = binding.pat().is_some_and(|pat| is_exactly(&pat, name));
                return if exact {
                    Bound::Let {
                        ty: binding.ty(),
                        init: binding.initializer(),
                    }
                } else {
                    Bound::Opaque
                };
            }
        } else if let Some(function) = ast::Fn::cast(scope.clone()) {
            let found = function
                .param_list()
                .into_iter()
                .flat_map(|list| list.params())
                .find(|param| param.pat().is_some_and(|pat| binds(&pat, name)));
            return match found {
                Some(param) if param.pat().is_some_and(|pat| is_exactly(&pat, name)) => {
                    Bound::Param(param.ty())
                }
                Some(_) => Bound::Opaque,
                None => Bound::Unbound,
            };
        } else if shadows(&scope, name) {
            return Bound::Opaque;
        }
    }
    Bound::Unbound
}

/// One layer off a constructor call (`.await`, parentheses, `?`, `.unwrap()`, `.expect(..)`);
/// the last two say the `Result`/`Option` was unwrapped.
fn unwrap_step(expr: &ast::Expr, unwrapped: &mut bool) -> Option<ast::Expr> {
    if let ast::Expr::AwaitExpr(awaited) = expr {
        return awaited.expr();
    }
    if let ast::Expr::ParenExpr(paren) = expr {
        return paren.expr();
    }
    if let ast::Expr::TryExpr(tried) = expr {
        *unwrapped = true;
        return tried.expr();
    }
    let ast::Expr::MethodCallExpr(call) = expr else {
        return None;
    };
    if call
        .name_ref()
        .is_some_and(|name| matches!(name.text(), "unwrap" | "expect"))
    {
        *unwrapped = true;
        return call.receiver();
    }
    None
}

/// What is needed to say whether a name written in a file is a type of this crate.
pub struct Scope<'a> {
    pub uses: &'a Uses,
    pub facts: &'a CrateFacts,
    /// The macro call when the code being read is a macro expansion.
    pub anchor: Option<&'a SyntaxNode>,
}

impl Scope<'_> {
    /// The crate type a receiver expression holds, `None` when it cannot be told.
    pub fn receiver_type(
        &self,
        receiver: &ast::Expr,
        call: &SyntaxNode,
        owner_at: &SyntaxNode,
    ) -> Option<String> {
        if let ast::Expr::PathExpr(path) = receiver {
            let name = path.path()?.as_single_name_ref()?.text().to_owned();
            return match lookup(&name, call) {
                Bound::Let { ty: Some(ty), .. } | Bound::Param(Some(ty)) => self.local_type(&ty),
                Bound::Let { ty: None, init } => self.constructed_type(&init?, owner_at),
                Bound::Param(None) | Bound::Opaque | Bound::Unbound => None,
            };
        }
        let ast::Expr::FieldExpr(field) = receiver else {
            return None;
        };
        let ast::Expr::PathExpr(base) = field.expr()? else {
            return None;
        };
        if base.path()?.as_single_name_ref()?.text() != "self" {
            return None;
        }
        let key = (
            enclosing_type(owner_at)?,
            field.name_ref()?.text().to_owned(),
        );
        self.facts.field_types.get(&key).cloned()
    }

    /// The type of this crate that `ty` names, looking through `&`, `&mut`, `Arc`, `Rc` and `Box`.
    pub fn local_type(&self, ty: &ast::Type) -> Option<String> {
        if let ast::Type::RefType(reference) = ty {
            return self.local_type(&reference.ty()?);
        }
        if let ast::Type::ParenType(paren) = ty {
            return self.local_type(&paren.ty()?);
        }
        let ast::Type::PathType(path_type) = ty else {
            return None;
        };
        let path = path_type.path()?;
        let segment = path.segment()?;
        let name = segment.name_ref()?.text().to_owned();
        if matches!(name.as_str(), "Arc" | "Rc" | "Box") {
            let inner = segment
                .generic_arg_list()?
                .generic_args()
                .find_map(|arg| ast::TypeArg::cast(arg.syntax().clone())?.ty())?;
            return self.local_type(&inner);
        }
        (self.facts.owns(&path, self.uses, self.anchor)? && self.facts.types.contains(&name))
            .then_some(name)
    }

    /// `Type::ctor(..)`, with the `?`/`unwrap` its `Result`/`Option` return needs.
    fn constructed_type(&self, init: &ast::Expr, owner_at: &SyntaxNode) -> Option<String> {
        let mut expr = init.clone();
        let mut unwrapped = false;
        while let Some(inner) = unwrap_step(&expr, &mut unwrapped) {
            expr = inner;
        }
        let ast::Expr::CallExpr(call) = expr else {
            return None;
        };
        let ast::Expr::PathExpr(callee) = call.expr()? else {
            return None;
        };
        let path = callee.path()?;
        let written = segments(&path)?;
        let (ty, name) = if let [owner, name] = written.as_slice()
            && owner == "Self"
        {
            (enclosing_type(owner_at)?, name.clone())
        } else {
            let resolved = self.uses.resolve_at(&path, self.anchor)?;
            let [.., ty, name] = resolved.as_slice() else {
                return None;
            };
            if !self.facts.owns(&path, self.uses, self.anchor)? {
                return None;
            }
            (ty.clone(), name.clone())
        };
        let wrapped = self.facts.constructors.get(&(ty.clone(), name))?;
        (*wrapped == unwrapped && self.facts.types.contains(&ty)).then_some(ty)
    }
}
