//! State a cycle member's associated types on the bound kept for a body.
//!
//! The structural engine keeps a bare cyclic bound (`Stmt<S>: Tr<A>`) as a where-clause on the local
//! `__DecycleBody` impl that runs the user's body, where it pins the body's generics (see
//! `reduce_generics`). A where-clause candidate takes precedence over impls, so in the body
//! `<Stmt<S> as Tr<A>>::Error` stays an opaque projection that carries only the trait's declared
//! bounds, even though `Stmt`'s impl, right there in the module, says `type Error = X`. A body that
//! needs that equality (`?` converting `Stmt`'s error into its own) fails to compile.
//!
//! The fix is the binding a user would write by hand: `Stmt<S>: Tr<A, Error = X>`, with `X` read off
//! the member's impl and its parameters mapped through the bound. The body impl is called from the
//! terminator impl, which proves the bound through the member's natural impl, whose `type Error` is
//! the same `X`, so the binding always holds.
//!
//! A binding is added only when it is certainly right and certainly well-formed where it lands
//! (rustc checks a where-clause binding's well-formedness at the impl that carries it):
//!
//! - **The member's impl is known.** Exactly one impl of the trait in the module matches the bound,
//!   by one-way matching of its header (its own generic parameters are the variables). A match means
//!   that impl applies to the bound, so by coherence it is the impl rustc selects.
//! - **The type stays within reach.** It may not mention `Self` or a cycle member, so neither a
//!   member's projection (`type Error = <Expr<S> as Tr<A>>::Error`) nor anything whose
//!   well-formedness needs a cyclic bound. Anything else it can need is a non-cyclic predicate of the
//!   member's impl, which the terminator impl already proves (that is how it proves the bound, through
//!   the member's natural impl), and the body impl's where-clause holds every predicate the
//!   terminator impl's does.
//! - **Nothing is guessed.** A generic associated type, a `#[cfg]`-gated or `default` one, a type
//!   with `_`, `impl Trait` or a macro, a parameter used as a path (`T::Out`) or in a const
//!   expression, and a name the receiving impl's own parameters would capture are all skipped. So is
//!   an associated type the bound already binds.
//!
//! A skipped associated type is left as before: the bound is kept as written.
//!
//! The ranked engine does not use this. Once both bounds of a two-member cycle carry the binding on
//! their rank-lowered form (`Stmt<S>: TrRanked<Rank, A, Error = X>`), a method call whose rank the
//! trait solver infers overflows (`E0275`), where the bare bounds settle the rank.

use std::collections::{HashMap, HashSet};
use syn::visit::Visit;
use syn::visit_mut::VisitMut;
use syn::{
    AngleBracketedGenericArguments, GenericArgument, GenericParam, Generics, Ident, ImplItem,
    ItemImpl, Lifetime, Path, PathArguments, PathSegment, Type, TypePath,
};
use template_quote::ToTokens;

/// The associated-type bindings `bounded: <trait_seg>` gets from the one impl among `impls` it
/// names, as `(ident, type)` pairs in the impl's order.
///
/// `impls` may hold impls of any trait and type: only those of `trait_seg`'s trait (by ident) for
/// `bounded`'s head are considered. `members` holds the cycle members' idents, and
/// `receiving` the generics of the impl that will carry the bound.
pub(crate) fn member_bindings<'a>(
    bounded: &Type,
    trait_seg: &PathSegment,
    impls: impl IntoIterator<Item = &'a ItemImpl>,
    members: &HashSet<String>,
    receiving: &Generics,
) -> Vec<(Ident, Type)> {
    let Some(head) = head_ident(bounded) else {
        return Vec::new();
    };
    let receiving_names = generic_names(receiving);
    let mut matched: Option<(&ItemImpl, Matcher)> = None;
    for im in impls {
        let Some((_, trait_path, _)) = &im.trait_ else {
            continue;
        };
        let Some(impl_seg) = trait_path.segments.last() else {
            continue;
        };
        if impl_seg.ident != trait_seg.ident || head_ident(&im.self_ty).as_ref() != Some(&head) {
            continue;
        }
        let mut m = Matcher::new(&im.generics, &receiving_names);
        if m.ty(&im.self_ty, bounded) == Match::Yes
            && m.args(&impl_seg.arguments, &trait_seg.arguments) == Match::Yes
        {
            if matched.is_some() {
                return Vec::new();
            }
            matched = Some((im, m));
        }
    }
    let Some((im, m)) = matched else {
        return Vec::new();
    };
    let bound_already = bound_idents(&trait_seg.arguments);
    im.items
        .iter()
        .filter_map(|item| {
            let ImplItem::Type(t) = item else {
                return None;
            };
            let plain = t.generics.params.is_empty()
                && t.generics.where_clause.is_none()
                && t.defaultness.is_none()
                && !t
                    .attrs
                    .iter()
                    .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"));
            if !plain || bound_already.contains(&t.ident.to_string()) {
                return None;
            }
            m.substitute(&t.ty, members).map(|ty| (t.ident.clone(), ty))
        })
        .collect()
}

/// Append `bindings` to the last segment of `path`: `Tr<A>` becomes `Tr<A, Error = X>`.
pub(crate) fn add_bindings(path: &mut Path, bindings: Vec<(Ident, Type)>) {
    if bindings.is_empty() {
        return;
    }
    let Some(seg) = path.segments.last_mut() else {
        return;
    };
    if let PathArguments::None = seg.arguments {
        seg.arguments = PathArguments::AngleBracketed(AngleBracketedGenericArguments {
            colon2_token: None,
            lt_token: Default::default(),
            args: Default::default(),
            gt_token: Default::default(),
        });
    }
    let PathArguments::AngleBracketed(ab) = &mut seg.arguments else {
        return;
    };
    for (ident, ty) in bindings {
        ab.args.push(syn::parse_quote!(#ident = #ty));
    }
}

/// The last segment's ident of a plain path type (`self::Stmt<S>`, `Stmt<S>` → `Stmt`).
fn head_ident(ty: &Type) -> Option<Ident> {
    match ty {
        Type::Path(TypePath { qself: None, path }) => path.segments.last().map(|s| s.ident.clone()),
        Type::Group(g) => head_ident(&g.elem),
        Type::Paren(p) => head_ident(&p.elem),
        _ => None,
    }
}

/// Every parameter name `g` declares: types, consts and lifetimes (without the `'`).
fn generic_names(g: &Generics) -> HashSet<String> {
    g.params
        .iter()
        .map(|p| match p {
            GenericParam::Type(t) => t.ident.to_string(),
            GenericParam::Const(c) => c.ident.to_string(),
            GenericParam::Lifetime(l) => l.lifetime.ident.to_string(),
        })
        .collect()
}

/// The associated items a path segment already binds or constrains (`Tr<Error = X>`).
fn bound_idents(args: &PathArguments) -> HashSet<String> {
    let PathArguments::AngleBracketed(ab) = args else {
        return HashSet::new();
    };
    ab.args
        .iter()
        .filter_map(|a| match a {
            GenericArgument::AssocType(t) => Some(t.ident.to_string()),
            GenericArgument::AssocConst(c) => Some(c.ident.to_string()),
            GenericArgument::Constraint(c) => Some(c.ident.to_string()),
            _ => None,
        })
        .collect()
}

fn tokens(t: &impl ToTokens) -> String {
    t.to_token_stream().to_string()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Match {
    /// The pattern, with its variables bound, is the target.
    Yes,
    /// The pattern cannot be the target.
    No,
    /// Not decided syntactically.
    Unknown,
}

fn all(results: impl IntoIterator<Item = Match>) -> Match {
    let mut out = Match::Yes;
    for r in results {
        match r {
            Match::No => return Match::No,
            Match::Unknown => out = Match::Unknown,
            Match::Yes => {}
        }
    }
    out
}

/// One-way matching of an impl header (the pattern, whose generic parameters are variables)
/// against a bound (the target, whose types are fixed).
struct Matcher<'r> {
    type_vars: HashSet<String>,
    const_vars: HashSet<String>,
    lifetime_vars: HashSet<String>,
    types: HashMap<String, GenericArgument>,
    lifetimes: HashMap<String, Lifetime>,
    /// The receiving impl's parameter names: a target ident among them is a parameter, never the
    /// pattern's type of the same name.
    receiving: &'r HashSet<String>,
}

impl<'r> Matcher<'r> {
    fn new(g: &Generics, receiving: &'r HashSet<String>) -> Self {
        let mut m = Matcher {
            type_vars: HashSet::new(),
            const_vars: HashSet::new(),
            lifetime_vars: HashSet::new(),
            types: HashMap::new(),
            lifetimes: HashMap::new(),
            receiving,
        };
        for p in &g.params {
            match p {
                GenericParam::Type(t) => m.type_vars.insert(t.ident.to_string()),
                GenericParam::Const(c) => m.const_vars.insert(c.ident.to_string()),
                GenericParam::Lifetime(l) => m.lifetime_vars.insert(l.lifetime.ident.to_string()),
            };
        }
        m
    }

    /// The variable a pattern type is, if it is one.
    fn var_of(&self, ty: &Type) -> Option<String> {
        let Type::Path(TypePath { qself: None, path }) = ty else {
            return None;
        };
        let id = path.get_ident()?.to_string();
        (self.type_vars.contains(&id) || self.const_vars.contains(&id)).then_some(id)
    }

    fn bind(&mut self, var: String, target: GenericArgument) -> Match {
        if let Some(prev) = self.types.get(&var) {
            return if tokens(prev) == tokens(&target) {
                Match::Yes
            } else {
                Match::Unknown
            };
        }
        self.types.insert(var, target);
        Match::Yes
    }

    fn mentions_var(&self, t: &impl ToTokens) -> bool {
        let mut idents = Vec::new();
        collect_idents(t, &mut idents);
        idents.iter().any(|i| {
            self.type_vars.contains(i)
                || self.const_vars.contains(i)
                || self.lifetime_vars.contains(i)
        })
    }

    /// A part this matcher does not take apart: the same tokens, with no variable inside.
    fn opaque(&self, p: &impl ToTokens, t: &impl ToTokens) -> Match {
        if !self.mentions_var(p) && tokens(p) == tokens(t) {
            Match::Yes
        } else {
            Match::Unknown
        }
    }

    fn ty(&mut self, p: &Type, t: &Type) -> Match {
        match (p, t) {
            (Type::Group(g), _) => self.ty(&g.elem, t),
            (Type::Paren(g), _) => self.ty(&g.elem, t),
            (_, Type::Group(g)) => self.ty(p, &g.elem),
            (_, Type::Paren(g)) => self.ty(p, &g.elem),
            // A const parameter in a trait argument parses as a type too (`Tr<N>`); it binds the
            // same way, and `substitute` never puts it into a type.
            _ if self.var_of(p).is_some() => {
                let var = self.var_of(p).unwrap();
                self.bind(var, GenericArgument::Type(t.clone()))
            }
            (
                Type::Path(TypePath {
                    qself: None,
                    path: pp,
                }),
                Type::Path(TypePath {
                    qself: None,
                    path: tp,
                }),
            ) => self.path(pp, tp),
            (Type::Reference(pr), Type::Reference(tr)) => {
                if pr.mutability.is_some() != tr.mutability.is_some() {
                    return Match::No;
                }
                let lt = match (&pr.lifetime, &tr.lifetime) {
                    (None, _) => Match::Yes,
                    (Some(pl), _) if pl.ident == "_" => Match::Yes,
                    (Some(pl), Some(tl)) => self.lifetime(pl, tl),
                    (Some(_), None) => Match::Unknown,
                };
                all([lt, self.ty(&pr.elem, &tr.elem)])
            }
            (Type::Ptr(pp), Type::Ptr(tp)) => {
                if pp.mutability.is_some() != tp.mutability.is_some() {
                    return Match::No;
                }
                self.ty(&pp.elem, &tp.elem)
            }
            (Type::Tuple(pt), Type::Tuple(tt)) => {
                if pt.elems.len() != tt.elems.len() {
                    return Match::No;
                }
                let r: Vec<Match> = pt
                    .elems
                    .iter()
                    .zip(&tt.elems)
                    .map(|(a, b)| self.ty(a, b))
                    .collect();
                all(r)
            }
            (Type::Slice(ps), Type::Slice(ts)) => self.ty(&ps.elem, &ts.elem),
            (Type::Array(pa), Type::Array(ta)) => {
                let len = self.opaque(&pa.len, &ta.len);
                all([len, self.ty(&pa.elem, &ta.elem)])
            }
            // Two different shapes, neither a projection: never the same type (an alias could
            // be, but a missed match only leaves the bound as written).
            _ if plain_shape(p) && plain_shape(t) => Match::No,
            _ => self.opaque(p, t),
        }
    }

    fn lifetime(&mut self, p: &Lifetime, t: &Lifetime) -> Match {
        let name = p.ident.to_string();
        if self.lifetime_vars.contains(&name) {
            if let Some(prev) = self.lifetimes.get(&name) {
                return if prev.ident == t.ident {
                    Match::Yes
                } else {
                    Match::Unknown
                };
            }
            self.lifetimes.insert(name, t.clone());
            return Match::Yes;
        }
        if p.ident == t.ident && !self.receiving.contains(&t.ident.to_string()) {
            Match::Yes
        } else {
            Match::Unknown
        }
    }

    fn path(&mut self, p: &Path, t: &Path) -> Match {
        let (p, t) = (strip_self(p), strip_self(t));
        if p.leading_colon.is_some() != t.leading_colon.is_some()
            || p.segments.len() != t.segments.len()
        {
            return Match::Unknown;
        }
        if t.segments.len() == 1 && self.receiving.contains(&t.segments[0].ident.to_string()) {
            // The target is one of the receiving impl's parameters, which no fixed pattern type
            // names (a pattern variable was bound above).
            return Match::No;
        }
        let mut results = Vec::new();
        for (ps, ts) in p.segments.iter().zip(&t.segments) {
            if ps.ident != ts.ident {
                return if p.segments.len() == 1 {
                    Match::No
                } else {
                    Match::Unknown
                };
            }
            results.push(self.args(&ps.arguments, &ts.arguments));
        }
        all(results)
    }

    /// Positional generic arguments, pairwise; a binding the target carries is not matched.
    fn args(&mut self, p: &PathArguments, t: &PathArguments) -> Match {
        let positional = |args: &PathArguments| -> Option<Vec<GenericArgument>> {
            match args {
                PathArguments::None => Some(Vec::new()),
                PathArguments::AngleBracketed(ab) => Some(
                    ab.args
                        .iter()
                        .filter(|a| {
                            matches!(
                                a,
                                GenericArgument::Type(_)
                                    | GenericArgument::Lifetime(_)
                                    | GenericArgument::Const(_)
                            )
                        })
                        .cloned()
                        .collect(),
                ),
                PathArguments::Parenthesized(_) => None,
            }
        };
        let (Some(pa), Some(ta)) = (positional(p), positional(t)) else {
            return self.opaque(p, t);
        };
        if pa.len() != ta.len() {
            return Match::Unknown;
        }
        let mut results = Vec::new();
        for (a, b) in pa.iter().zip(&ta) {
            results.push(match (a, b) {
                (GenericArgument::Type(at), GenericArgument::Type(bt)) => self.ty(at, bt),
                (GenericArgument::Type(at), GenericArgument::Const(_)) => match self.var_of(at) {
                    Some(var) if self.const_vars.contains(&var) => self.bind(var, b.clone()),
                    _ => Match::Unknown,
                },
                (GenericArgument::Lifetime(al), GenericArgument::Lifetime(bl)) => {
                    self.lifetime(al, bl)
                }
                _ => self.opaque(a, b),
            });
        }
        all(results)
    }

    /// The pattern-side type `ty` in the target's terms, or `None` when it cannot be said there
    /// safely (see the module docs).
    fn substitute(&self, ty: &Type, members: &HashSet<String>) -> Option<Type> {
        let mut idents = Vec::new();
        collect_idents(ty, &mut idents);
        let excluded = idents.iter().any(|i| {
            i == "Self"
                || members.contains(i)
                || self.const_vars.contains(i)
                || (self.receiving.contains(i)
                    && !self.type_vars.contains(i)
                    && !self.lifetime_vars.contains(i))
        });
        if excluded || !Supported::check(ty, &self.type_vars) {
            return None;
        }
        let mut out = ty.clone();
        let mut sub = Substitute { m: self, ok: true };
        sub.visit_type_mut(&mut out);
        sub.ok.then_some(out)
    }
}

/// A type whose shape alone tells it apart from another: a plain path, a reference, a pointer, a
/// tuple, a slice or an array.
fn plain_shape(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Path(TypePath { qself: None, .. })
            | Type::Reference(_)
            | Type::Ptr(_)
            | Type::Tuple(_)
            | Type::Slice(_)
            | Type::Array(_)
    )
}

/// `self::X` → `X`; any other path unchanged.
fn strip_self(p: &Path) -> std::borrow::Cow<'_, Path> {
    if p.leading_colon.is_none() && p.segments.len() > 1 && p.segments[0].ident == "self" {
        let mut out = p.clone();
        out.segments = p.segments.iter().skip(1).cloned().collect();
        std::borrow::Cow::Owned(out)
    } else {
        std::borrow::Cow::Borrowed(p)
    }
}

/// Every ident (and lifetime name) in `t`'s tokens.
fn collect_idents(t: &impl ToTokens, out: &mut Vec<String>) {
    fn walk(ts: proc_macro2::TokenStream, out: &mut Vec<String>) {
        for tt in ts {
            match tt {
                proc_macro2::TokenTree::Ident(i) => out.push(i.to_string()),
                proc_macro2::TokenTree::Group(g) => walk(g.stream(), out),
                _ => {}
            }
        }
    }
    walk(t.to_token_stream(), out);
}

/// Does `ty` hold only shapes a binding can carry: no `_`, `impl Trait` or macro, and no variable
/// used as a path's first segment (`T::Out`)?
struct Supported<'a> {
    type_vars: &'a HashSet<String>,
    ok: bool,
}

impl Supported<'_> {
    fn check(ty: &Type, type_vars: &HashSet<String>) -> bool {
        let mut v = Supported {
            type_vars,
            ok: true,
        };
        v.visit_type(ty);
        v.ok
    }
}

impl<'ast> Visit<'ast> for Supported<'_> {
    fn visit_type(&mut self, ty: &'ast Type) {
        match ty {
            Type::Infer(_) | Type::ImplTrait(_) | Type::Macro(_) | Type::Verbatim(_) => {
                self.ok = false
            }
            _ => syn::visit::visit_type(self, ty),
        }
    }
    fn visit_path(&mut self, p: &'ast Path) {
        if p.segments.len() > 1 && self.type_vars.contains(&p.segments[0].ident.to_string()) {
            self.ok = false;
        }
        syn::visit::visit_path(self, p);
    }
    fn visit_expr(&mut self, _: &'ast syn::Expr) {
        // An array length or const argument: kept as written (no variable can be in it, see
        // `substitute`).
    }
}

/// Replace each variable with what it was bound to, without descending into a replacement.
struct Substitute<'m, 'r> {
    m: &'m Matcher<'r>,
    ok: bool,
}

impl VisitMut for Substitute<'_, '_> {
    fn visit_type_mut(&mut self, ty: &mut Type) {
        if let Some(var) = self.m.var_of(ty) {
            match self.m.types.get(&var) {
                Some(GenericArgument::Type(t)) => *ty = t.clone(),
                _ => self.ok = false,
            }
            return;
        }
        syn::visit_mut::visit_type_mut(self, ty);
    }
    fn visit_lifetime_mut(&mut self, lt: &mut Lifetime) {
        let name = lt.ident.to_string();
        if self.m.lifetime_vars.contains(&name) {
            match self.m.lifetimes.get(&name) {
                Some(t) => *lt = t.clone(),
                None => self.ok = false,
            }
        }
    }
}

#[cfg(test)]
mod tests;
