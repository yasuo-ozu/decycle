//! Calls through a wrapper type whose parts are partly outside the cycle.
//!
//! Take `impl Loop for A where (B, crate::other::Leaf): Loop`, with the pair's own impl taken over
//! (`impl<X: Loop, Y: Loop> Loop for (X, Y)`). If `peel` re-targeted the bound at the member
//! (`B: Loop`), nothing would fix the rank of a call through the pair. And every ranked copy of the
//! pair above the floor demands `Leaf: LoopRanked<R>`, which a type outside the cycle never has.
//! So a call through the pair would land on the floor copy, whose re-entry fn no frame registered.
//!
//! Two things handle this, both decided here:
//!
//! * **The wrapper stays ranked.** `peel` keeps `(B, crate::other::Leaf): Loop` next to the member
//!   when an impl taken over implements the wrapper's outer shape. What that impl demands of the
//!   other parts becomes premises (`crate::other::Leaf: Loop`, see `kept_whole_demands`). The
//!   bound is an edge like any other: rank-lowered in the inductive copy, so a call through the
//!   pair resolves at the frame's rank, and registered for the floor.
//! * **Bridges.** A type the chain reaches that no impl taken over implements, and that contains
//!   no cycle member, gets a ranked impl delegating every item to the real trait
//!   (`impl<R> LoopRanked<R> for crate::other::Leaf`). It is outside the cycle, so needs no rank.
//!
//! A chain is planned syntactically against the impls taken over (`Planner`). Anything it cannot
//! prove fails the plan, and a failed plan changes nothing: `settle` drops the kept wrapper bound.
//! A bridge is only emitted when no impl of the ranked trait could overlap it, since an overlap is
//! E0119. So there is no bridge for a type an impl taken over might implement, for a type spelled
//! by a relative path, or for two spellings that may name one type as far as the paths show (the
//! same last segment). A type alias declared outside the module is not visible here: if it and
//! another path name one type, both get a bridge, and the build fails with E0119 (the
//! `wrapper_bridge_outside_alias` case in `tests/ui.rs`).

use super::*;
use syn::visit_mut::VisitMut;

// `parse_quote!` with template-quote interpolation, named so it does not clash with the `syn` glob.
macro_rules! pq {
    ($($tt:tt)*) => {
        syn::parse2(::template_quote::quote!($($tt)*)).unwrap()
    };
}

/// A walk deeper than this fails the plan. Real chains need a few entries; a non-regular bound
/// never closes.
const PLAN_CAP: usize = 256;

/// One type a planned chain reaches, under one trait.
pub(super) struct Entry {
    pub trait_ident: Ident,
    pub ty: Type,
    pub targs: Vec<GenericArgument>,
    pub kind: Kind,
}

pub(super) enum Kind {
    /// Impls taken over implement it: `impls` are their indices among the trait's impls, and
    /// `children` the entries their ranked copies demand.
    Node {
        children: Vec<usize>,
        impls: Vec<usize>,
    },
    /// No impl taken over implements it: it gets a bridge.
    Bridge,
    /// `Self` or a bare parameter of the planning impl: left for the caller to prove.
    Param,
}

/// A bridge one plan needs: `impl<..> TrRanked<.., R, ..> for ty`, delegating to `Tr`.
#[derive(Clone)]
pub(super) struct BridgeReq {
    pub trait_ident: Ident,
    /// The type, with the planning impl's parameters renamed to the bridge's own.
    pub ty: Type,
    /// The bridge's own parameters (lifetimes first), declared as `params`.
    pub params: Vec<GenericParam>,
    /// The `#[cfg]`s of the impl that needs it.
    pub cfgs: Vec<Attribute>,
    /// `trait|type` with the bridge's parameters renamed positionally: equal keys are one bridge.
    pub key: String,
    /// The parameter idents of `ty`, for the overlap check between two bridges.
    pub vars: HashSet<Ident>,
}

/// A planned chain: `entries[0]` is the bound it was planned for.
pub(super) struct Plan {
    pub entries: Vec<Entry>,
    pub bridges: Vec<BridgeReq>,
}

fn is_bare_param(ty: &Type, params: &HashSet<Ident>) -> bool {
    matches!(ty, Type::Path(TypePath { qself: None, path })
        if path.leading_colon.is_none()
            && path.segments.len() == 1
            && path.segments[0].arguments == PathArguments::None
            && params.contains(&path.segments[0].ident))
}

/// Whether `ty` mentions one of `idents` as a single-segment path.
pub(super) fn mentions(ty: &Type, idents: &HashSet<Ident>) -> bool {
    struct V<'a>(&'a HashSet<Ident>, bool);
    impl<'ast> syn::visit::Visit<'ast> for V<'_> {
        fn visit_path(&mut self, p: &'ast Path) {
            if p.leading_colon.is_none()
                && p.segments.len() == 1
                && self.0.contains(&p.segments[0].ident)
            {
                self.1 = true;
            }
            syn::visit::visit_path(self, p);
        }
    }
    let mut v = V(idents, false);
    syn::visit::Visit::visit_type(&mut v, ty);
    v.1
}

pub(super) fn mentions_self(ty: &Type) -> bool {
    mentions(ty, &HashSet::from([Ident::new("Self", Span::call_site())]))
}

/// The bare routed-trait bounds of `im` that its ranked copies rank-lower (those
/// `remove_cyclic_bounds` strips), inline bounds included: `(target, trait, args, has_binder)`.
pub(super) fn cyclic_requirements(
    im: &ItemImpl,
    table: &Table,
    heads: &HashSet<Ident>,
) -> Vec<(Type, Ident, Vec<GenericArgument>, bool)> {
    let params = crate::names::type_param_idents(&im.generics);
    let mut out = Vec::new();
    let mut push = |target: &Type, b: &TypeParamBound, binder: bool| {
        let TypeParamBound::Trait(tb) = b else { return };
        // A bare or `self::` spelling of a ranked trait, whose last segment is the trait's.
        if !crate::names::bare_ident(&tb.path).is_some_and(|i| table.contains_key(i)) {
            return;
        }
        let seg = tb.path.segments.last().unwrap();
        if ranked_target(target, heads, &params).is_some() {
            out.push((
                target.clone(),
                seg.ident.clone(),
                nonlifetime_path_args(&seg.arguments),
                binder || tb.lifetimes.is_some(),
            ));
        }
    };
    for tp in im.generics.type_params() {
        let target: Type = pq!(#{&tp.ident});
        for b in &tp.bounds {
            push(&target, b, false);
        }
    }
    for pt in crate::names::type_predicates(&im.generics) {
        for b in &pt.bounds {
            push(&pt.bounded_ty, b, pt.lifetimes.is_some());
        }
    }
    out
}

/// The type params of `im` whose inline cyclic bound the floor copy keeps on the real trait: those
/// an associated type or const mentions. `type Out = T::Out;` is copied onto the floor and resolves
/// through `T: Tr`.
///
/// A mention is an ident token of the item, macros included. A doc comment or string literal
/// naming `T` is not one.
fn floor_kept_params(im: &ItemImpl) -> HashSet<Ident> {
    fn idents(tokens: TokenStream, out: &mut HashSet<String>) {
        for tt in tokens {
            match tt {
                proc_macro2::TokenTree::Ident(i) => {
                    out.insert(i.to_string());
                }
                proc_macro2::TokenTree::Group(g) => idents(g.stream(), out),
                _ => {}
            }
        }
    }
    let mut words = HashSet::new();
    for item in im
        .items
        .iter()
        .filter(|item| !matches!(item, ImplItem::Fn(_)))
    {
        idents(quote!(#item), &mut words);
    }
    crate::names::type_param_idents(&im.generics)
        .into_iter()
        .filter(|p| words.contains(&p.to_string()))
        .collect()
}

/// The generics of `im`'s floor copy (`impl<..> TrRanked<()> for SelfTy`): the where clause without
/// the cyclic bounds, and the inline bounds as written.
///
/// With `ranked` (the impl is a wrapper a planned chain goes through), each inline cyclic bound is
/// ranked at the floor instead: `impl<X: Tr, Y: Tr> Tr for (X, Y)` gets the floor
/// `impl<X: TrRanked<()>, Y: TrRanked<()>> TrRanked<()> for (X, Y)`. A parameter an associated item
/// mentions (`floor_kept_params`) keeps its bound on the real trait.
///
/// Why: a bound on the real trait goes through the member's delegating impl and the whole rank
/// chain again. Once a planned chain reaches the wrapper from inside, that closes an inductive
/// cycle (E0275). Ranked at `()`, the bound still keeps the floor from applying where only
/// `X: TrRanked<Rank>` is known, and the floors of the parts (or their bridges) discharge it
/// without leaving the rank chain. It would reject a part with no ranked impl and no bridge, so
/// without a planned chain the bound stays as written.
pub(super) fn floor_generics(im: &ItemImpl, table: &Table, ranked: bool) -> Generics {
    if !ranked {
        let mut g = im.generics.clone();
        g.where_clause = remove_cyclic_bounds(&im.generics, table, false).where_clause;
        return g;
    }
    let kept = floor_kept_params(im);
    let replacer = TraitReplacer::new(table, &TokenStream::new(), pq!(()));
    let mut g = im.generics.clone();
    g.where_clause = remove_cyclic_bounds(&im.generics, table, false).where_clause;
    for tp in g.type_params_mut() {
        if kept.contains(&tp.ident) {
            continue;
        }
        for b in tp.bounds.iter_mut() {
            let TypeParamBound::Trait(tb) = b else {
                continue;
            };
            if !matches!(tb.modifier, TraitBoundModifier::None) {
                continue;
            }
            let mut probe = tb.path.clone();
            crate::names::strip_leading_self(&mut probe);
            if names_table_trait(&probe, table) {
                tb.path = probe;
                replacer.try_replace_path(&mut tb.path);
            }
        }
    }
    g
}

/// Whether `im`'s floor copy keeps an inline cyclic bound on the real trait. A chain through such
/// a wrapper could close the inductive cycle the ranked floor bound avoids.
fn floor_keeps_cyclic_bound(im: &ItemImpl, table: &Table) -> bool {
    let kept = floor_kept_params(im);
    im.generics
        .type_params()
        .filter(|tp| kept.contains(&tp.ident))
        .flat_map(|tp| &tp.bounds)
        .any(|b| {
            let TypeParamBound::Trait(tb) = b else {
                return false;
            };
            let mut probe = tb.path.clone();
            crate::names::strip_leading_self(&mut probe);
            names_table_trait(&probe, table)
        })
}

/// The ranked supertraits of `trait_`, with their arguments at the instantiation `targs`: what a
/// ranked impl of `trait_` at `targs` also demands.
pub(super) fn ranked_supers(
    trait_: &ItemTrait,
    targs: &[GenericArgument],
    table: &Table,
) -> Vec<(Ident, Vec<GenericArgument>)> {
    let (_, tparams) = split_lifetimes(&trait_.generics.params);
    let mut subst = Subst::new();
    for (p, a) in tparams.iter().zip(targs.iter()) {
        if let (GenericParam::Type(tp), GenericArgument::Type(t)) = (p, a) {
            subst.insert(tp.ident.to_string(), crate::unify::Value::Type(t.clone()));
        }
    }
    let mut out = Vec::new();
    for b in &trait_.supertraits {
        let TypeParamBound::Trait(tb) = b else {
            continue;
        };
        if let Some(sup) = ranked_supertrait(&tb.path, trait_, table) {
            let args = nonlifetime_path_args(&tb.path.segments.last().unwrap().arguments);
            out.push((sup, apply_targs_subst(&args, &subst)));
        }
    }
    out
}

/// Whether `a` (`avars` free) and `b` (`bvars` free) might be the same type. Conservative: a path
/// is matched by its last segment and arguments only (`crate::other::Leaf` may be an imported
/// `Leaf`). Anything not plainly a different kind of type may be anything.
fn may_unify(a: &Type, avars: &HashSet<Ident>, b: &Type, bvars: &HashSet<Ident>) -> bool {
    let a = crate::names::strip_parens(a);
    let b = crate::names::strip_parens(b);
    if is_bare_param(a, avars) || is_bare_param(b, bvars) {
        return true;
    }
    match (a, b) {
        (
            Type::Path(TypePath {
                qself: None,
                path: pa,
            }),
            Type::Path(TypePath {
                qself: None,
                path: pb,
            }),
        ) => {
            let (Some(la), Some(lb)) = (pa.segments.last(), pb.segments.last()) else {
                return true;
            };
            if !ident_may_equal(&la.ident, &lb.ident) {
                return false;
            }
            match (&la.arguments, &lb.arguments) {
                (PathArguments::AngleBracketed(x), PathArguments::AngleBracketed(y)) => {
                    fn types(args: &AngleBracketedGenericArguments) -> Vec<&Type> {
                        args.args
                            .iter()
                            .filter_map(|g| match g {
                                GenericArgument::Type(t) => Some(t),
                                _ => None,
                            })
                            .collect()
                    }
                    let (xt, yt) = (types(x), types(y));
                    xt.len() != yt.len()
                        || xt
                            .iter()
                            .zip(yt.iter())
                            .all(|(s, t)| may_unify(s, avars, t, bvars))
                }
                _ => true,
            }
        }
        (Type::Tuple(x), Type::Tuple(y)) => {
            x.elems.len() == y.elems.len()
                && x.elems
                    .iter()
                    .zip(y.elems.iter())
                    .all(|(s, t)| may_unify(s, avars, t, bvars))
        }
        (Type::Reference(x), Type::Reference(y)) => {
            x.mutability.is_some() == y.mutability.is_some()
                && may_unify(&x.elem, avars, &y.elem, bvars)
        }
        (Type::Ptr(x), Type::Ptr(y)) => {
            x.mutability.is_some() == y.mutability.is_some()
                && may_unify(&x.elem, avars, &y.elem, bvars)
        }
        (Type::Array(x), Type::Array(y)) => may_unify(&x.elem, avars, &y.elem, bvars),
        (Type::Slice(x), Type::Slice(y)) => may_unify(&x.elem, avars, &y.elem, bvars),
        // Two different plain kinds differ. A projection or any other kind may be anything.
        _ => !(is_plain_kind(a) && is_plain_kind(b)),
    }
}

/// Whether two last path segments might name one type. Equal idents may. Different idents are taken
/// to differ, though an alias outside the module can join them (see the module docs). `nesting`
/// also re-spells a member `C` as `__DecycleNat_C_<module>`, which another path may name as `C`
/// (`crate::m::C`), so that prefix matches too.
fn ident_may_equal(a: &Ident, b: &Ident) -> bool {
    if a == b {
        return true;
    }
    let (a, b) = (crate::helper::unraw(a), crate::helper::unraw(b));
    let aliases = |alias: &str, name: &str| alias.starts_with(&format!("__DecycleNat_{}_", name));
    aliases(&a, &b) || aliases(&b, &a)
}

/// A kind `may_unify` tells apart from the other plain kinds.
fn is_plain_kind(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Path(TypePath { qself: None, .. })
            | Type::Tuple(_)
            | Type::Reference(_)
            | Type::Ptr(_)
            | Type::Array(_)
            | Type::Slice(_)
    )
}

/// Whether a bridge can be written for `ty`: only plain paths, tuples, references, pointers,
/// arrays, slices and trait objects. No projection, `Self`, `_`, macro, or lifted relative path
/// (`nesting` re-spells `super::x::Leaf` through a `__DecycleRelMod_*` alias that cannot be
/// compared).
fn bridgeable_shape(ty: &Type) -> bool {
    struct V(bool);
    impl<'ast> syn::visit::Visit<'ast> for V {
        fn visit_type(&mut self, ty: &'ast Type) {
            match ty {
                Type::Path(TypePath { qself: Some(_), .. })
                | Type::ImplTrait(_)
                | Type::Infer(_)
                | Type::Macro(_)
                | Type::Verbatim(_)
                | Type::Never(_) => self.0 = false,
                _ => syn::visit::visit_type(self, ty),
            }
        }
        fn visit_path(&mut self, p: &'ast Path) {
            if let Some(first) = p.segments.first() {
                let s = first.ident.to_string();
                if first.ident == "Self"
                    || first.ident == "self"
                    || first.ident == "super"
                    || s.starts_with("__DecycleRelMod_")
                {
                    self.0 = false;
                }
            }
            syn::visit::visit_path(self, p);
        }
        fn visit_expr(&mut self, _: &'ast Expr) {
            // An array length: fine as written.
        }
    }
    let mut v = V(true);
    syn::visit::Visit::visit_type(&mut v, ty);
    v.0
}

/// The lifetimes, and the type and const params of `generics`, that `ty` mentions, in order of
/// appearance.
fn mentioned_params(ty: &Type, generics: &Generics) -> (Vec<Lifetime>, Vec<GenericParam>) {
    struct V {
        lts: Vec<Lifetime>,
        idents: Vec<Ident>,
    }
    impl<'ast> syn::visit::Visit<'ast> for V {
        fn visit_lifetime(&mut self, l: &'ast Lifetime) {
            if l.ident != "static" && l.ident != "_" && !self.lts.iter().any(|x| x.ident == l.ident)
            {
                self.lts.push(l.clone());
            }
        }
        fn visit_path(&mut self, p: &'ast Path) {
            if p.leading_colon.is_none()
                && p.segments.len() == 1
                && !self.idents.contains(&p.segments[0].ident)
            {
                self.idents.push(p.segments[0].ident.clone());
            }
            syn::visit::visit_path(self, p);
        }
    }
    let mut v = V {
        lts: Vec::new(),
        idents: Vec::new(),
    };
    syn::visit::Visit::visit_type(&mut v, ty);
    let params = v
        .idents
        .iter()
        .filter_map(|i| {
            generics.params.iter().find(|p| match p {
                GenericParam::Type(t) => &t.ident == i,
                GenericParam::Const(c) => &c.ident == i,
                GenericParam::Lifetime(_) => false,
            })
        })
        .cloned()
        .collect();
    (v.lts, params)
}

/// Plans the ranked chains one impl's bounds reach.
pub(super) struct Planner<'a> {
    table: &'a Table,
    heads: HashSet<Ident>,
    impl_: &'a ItemImpl,
    impl_params: HashSet<Ident>,
    visited: HashMap<String, usize>,
    entries: Vec<Entry>,
    bridges: Vec<BridgeReq>,
}

impl<'a> Planner<'a> {
    /// Plan `ty: trait_ident<targs>`, a bound of `impl_`.
    pub(super) fn plan(
        table: &'a Table,
        impl_: &'a ItemImpl,
        ty: &Type,
        trait_ident: &Ident,
        targs: &[GenericArgument],
    ) -> Option<Plan> {
        let mut p = Planner {
            table,
            heads: cycle_self_heads(table),
            impl_,
            impl_params: crate::names::type_param_idents(&impl_.generics),
            visited: HashMap::new(),
            entries: Vec::new(),
            bridges: Vec::new(),
        };
        p.walk(ty, trait_ident, targs)?;
        Some(Plan {
            entries: p.entries,
            bridges: p.bridges,
        })
    }

    fn walk(&mut self, ty: &Type, trait_ident: &Ident, targs: &[GenericArgument]) -> Option<usize> {
        let key = format!("{}|{}|{}", trait_ident, quote!(#ty), quote!(#(#targs),*));
        if let Some(&ix) = self.visited.get(&key) {
            return Some(ix);
        }
        if self.visited.len() >= PLAN_CAP {
            return None;
        }
        let table = self.table;
        let (trait_, _, impls) = table.get(trait_ident)?;
        let ix = self.entries.len();
        self.visited.insert(key, ix);
        self.entries.push(Entry {
            trait_ident: trait_ident.clone(),
            ty: ty.clone(),
            targs: targs.to_vec(),
            kind: Kind::Param,
        });
        if is_bare_param(ty, &self.impl_params) || is_self_type(ty) {
            return Some(ix);
        }
        let mut children = Vec::new();
        let mut matched = Vec::new();
        for (ci, cand) in impls.iter().enumerate() {
            if !super::head_may_match(cand, ty) {
                continue;
            }
            let vars = crate::names::type_param_idents(&cand.generics);
            let cand_targs = impl_trait_args(cand);
            let Some(subst) =
                crate::unify::unify_obligation(&vars, &cand.self_ty, &cand_targs, ty, targs)
            else {
                continue;
            };
            if vars.iter().any(|v| !subst.contains_key(&v.to_string())) {
                return None;
            }
            // The floor copy of a wrapper that keeps a real cyclic bound would close an inductive
            // cycle through the delegating impls (see `floor_generics`).
            if floor_keeps_cyclic_bound(cand, table) {
                return None;
            }
            matched.push(ci);
            for (target, tr, ta, binder) in cyclic_requirements(cand, table, &self.heads) {
                // A requirement naming none of the impl's parameters is the same at every
                // instantiation. The impl's own frames rank it.
                if !mentions(&target, &vars) && !mentions_self(&target) {
                    continue;
                }
                if binder {
                    return None;
                }
                let target = crate::unify::substitute(
                    &subst_bare_self_in_type(&target, &cand.self_ty),
                    &subst,
                );
                let ta = apply_targs_subst(&ta, &subst);
                children.push(self.walk(&target, &tr, &ta)?);
            }
        }
        // A ranked supertrait (`LoopRanked<R>: BaseRanked<R>`) is demanded of the type too.
        for (sup, sup_targs) in ranked_supers(trait_, targs, table) {
            children.push(self.walk(ty, &sup, &sup_targs)?);
        }
        if !matched.is_empty() {
            self.entries[ix].kind = Kind::Node {
                children,
                impls: matched,
            };
            return Some(ix);
        }
        // No impl taken over implements it: bridge it, if no impl could overlap the bridge.
        if crate::names::names_bare(ty, &self.heads) || !bridgeable_shape(ty) {
            return None;
        }
        if !trait_.items.iter().all(|it| {
            matches!(
                it,
                TraitItem::Fn(_) | TraitItem::Type(_) | TraitItem::Const(_)
            )
        }) {
            return None;
        }
        let own_vars: HashSet<Ident> = self.impl_params.clone();
        for cand in impls {
            if may_unify(
                &cand.self_ty,
                &crate::names::type_param_idents(&cand.generics),
                ty,
                &own_vars,
            ) {
                return None;
            }
        }
        self.entries[ix].kind = Kind::Bridge;
        self.bridges.push(self.bridge_req(ty, trait_ident));
        Some(ix)
    }

    fn bridge_req(&self, ty: &Type, trait_ident: &Ident) -> BridgeReq {
        let (lts, params) = mentioned_params(ty, &self.impl_.generics);
        let maybe_unsized = maybe_unsized_type_params(&self.impl_.generics);
        let mut renamer = crate::GenericRenamer {
            lifetime_renames: HashMap::new(),
            ident_renames: HashMap::new(),
        };
        let mut decl: Vec<GenericParam> = Vec::new();
        for (i, l) in lts.iter().enumerate() {
            let fresh = Lifetime::new(&format!("'__dcl_bl{}", i), l.span());
            decl.push(pq!(#fresh));
            renamer.lifetime_renames.insert(l.ident.to_string(), fresh);
        }
        let mut vars = HashSet::new();
        for (i, p) in params.iter().enumerate() {
            match p {
                GenericParam::Type(t) => {
                    let fresh = name!("DclBp{}", i);
                    if maybe_unsized.contains(&t.ident) {
                        decl.push(pq!(#fresh: ?::core::marker::Sized));
                    } else {
                        decl.push(pq!(#fresh));
                    }
                    vars.insert(fresh.clone());
                    renamer.ident_renames.insert(t.ident.to_string(), fresh);
                }
                GenericParam::Const(c) => {
                    let fresh = name!("DclBc{}", i);
                    let cty = &c.ty;
                    decl.push(pq!(const #fresh: #cty));
                    renamer.ident_renames.insert(c.ident.to_string(), fresh);
                }
                GenericParam::Lifetime(_) => {}
            }
        }
        let mut renamed = ty.clone();
        renamer.visit_type_mut(&mut renamed);
        BridgeReq {
            trait_ident: trait_ident.clone(),
            key: format!("{}|{}", trait_ident, quote!(#renamed)),
            ty: renamed,
            params: decl,
            cfgs: crate::extract_cfg_attrs(&self.impl_.attrs),
            vars,
        }
    }
}

/// What `settle` decided.
pub(super) struct Settled {
    /// The bridges to emit.
    pub bridges: Vec<BridgeReq>,
    /// The keys of the bridges available: those emitted, and those another one covers.
    keys: HashSet<String>,
    /// The impls a surviving plan goes through, as `(trait, index among its impls)`. Their floors
    /// rank their inline cyclic bounds.
    ranked_floors: HashSet<(String, usize)>,
}

impl Settled {
    /// Whether `plan` survived: every bridge it needs is available.
    pub(super) fn admits(&self, plan: &Plan) -> bool {
        plan.bridges.iter().all(|b| self.keys.contains(&b.key))
    }

    /// Whether the floor of the `index`-th impl of `trait_ident` ranks its inline cyclic bounds.
    pub(super) fn ranked_floor(&self, trait_ident: &Ident, index: usize) -> bool {
        self.ranked_floors
            .contains(&(trait_ident.to_string(), index))
    }
}

/// The edges of `im` to plan: each bare routed-trait bound on a participant target other than
/// `Self` or a bare parameter. `wrapper` marks a bound `peel` kept whole (a member inside, but no
/// member head). Returns `(predicate index, bound index, target, trait, args, wrapper)`.
fn plannable_edges(
    im: &ItemImpl,
    table: &Table,
    heads: &HashSet<Ident>,
) -> Vec<(usize, usize, Type, Ident, Vec<GenericArgument>, bool)> {
    let params = crate::names::type_param_idents(&im.generics);
    let mut out = Vec::new();
    let Some(wc) = &im.generics.where_clause else {
        return out;
    };
    for (pi, pred) in wc.predicates.iter().enumerate() {
        let WherePredicate::Type(pt) = pred else {
            continue;
        };
        // `Self`, a bare parameter and a premise are not planned.
        let wrapper = match ranked_target(&pt.bounded_ty, heads, &params) {
            Some(Target::Member) => false,
            Some(Target::Wrapper) => true,
            Some(Target::SelfType | Target::Param) | None => continue,
        };
        for (bi, b) in pt.bounds.iter().enumerate() {
            let TypeParamBound::Trait(tb) = b else {
                continue;
            };
            if tb.path.leading_colon.is_some() || tb.path.segments.len() != 1 {
                continue;
            }
            let seg = &tb.path.segments[0];
            if !table.contains_key(&seg.ident) {
                continue;
            }
            out.push((
                pi,
                bi,
                pt.bounded_ty.clone(),
                seg.ident.clone(),
                nonlifetime_path_args(&seg.arguments),
                wrapper,
            ));
        }
    }
    out
}

/// Plan every edge of every impl, decide which bridges to emit, and drop each kept wrapper bound
/// whose plan fails.
///
/// A bridge survives unless another bridge of the same trait may overlap it (two spellings with the
/// same last segment, or a generic and a concrete one), or the impls needing it disagree on
/// `#[cfg]`s. A plan survives when it succeeded and all its bridges survive. A wrapper bound whose
/// plan fails is removed. A bound headed by a participant is never removed, since it is the impl's
/// own edge. Its plan only decides whether its bridges are emitted.
pub(super) fn settle(traits: &[ItemTrait], table: &mut Table) -> Settled {
    let heads = cycle_self_heads(table);
    let order: Vec<Ident> = {
        let mut seen = HashSet::new();
        traits
            .iter()
            .filter(|t| table.contains_key(&t.ident) && seen.insert(t.ident.clone()))
            .map(|t| t.ident.clone())
            .collect()
    };
    // (trait, impl index, pred, bound, wrapper, plan)
    let mut planned: Vec<(Ident, usize, usize, usize, bool, Option<Plan>)> = Vec::new();
    for tr in &order {
        let impls = &table[tr].2;
        for (ii, im) in impls.iter().enumerate() {
            for (pi, bi, target, trait_ident, targs, wrapper) in plannable_edges(im, table, &heads)
            {
                let plan = Planner::plan(table, im, &target, &trait_ident, &targs);
                planned.push((tr.clone(), ii, pi, bi, wrapper, plan));
            }
        }
    }
    // Bridge candidates, first appearance first.
    let mut cands: Vec<BridgeReq> = Vec::new();
    let mut bad: HashSet<String> = HashSet::new();
    for (_, _, _, _, _, plan) in &planned {
        let Some(plan) = plan else { continue };
        for b in &plan.bridges {
            match cands.iter().find(|c| c.key == b.key) {
                Some(c) => {
                    let cfg = |v: &[Attribute]| quote!(#(#v)*).to_string();
                    if cfg(&c.cfgs) != cfg(&b.cfgs) {
                        bad.insert(b.key.clone());
                    }
                }
                None => cands.push(b.clone()),
            }
        }
    }
    // Two bridges of one trait that may overlap: when one's type is an instance of the other's
    // (`Vec<u8>` of `Vec<P>`), the general one covers it; otherwise neither can be written.
    let mut covered: HashMap<String, String> = HashMap::new();
    let instance_of = |x: &BridgeReq, y: &BridgeReq| {
        let cfg = |v: &[Attribute]| quote!(#(#v)*).to_string();
        cfg(&x.cfgs) == cfg(&y.cfgs) && crate::unify::unify_type(&y.vars, &y.ty, &x.ty).is_some()
    };
    for (i, x) in cands.iter().enumerate() {
        for y in cands.iter().skip(i + 1) {
            if x.trait_ident != y.trait_ident || !may_unify(&x.ty, &x.vars, &y.ty, &y.vars) {
                continue;
            }
            if instance_of(x, y) {
                covered.insert(x.key.clone(), y.key.clone());
            } else if instance_of(y, x) {
                covered.insert(y.key.clone(), x.key.clone());
            } else {
                bad.insert(x.key.clone());
                bad.insert(y.key.clone());
            }
        }
    }
    // A bridge is available when it is fine itself and so is the one covering it (transitively).
    let available = |key: &String| {
        let mut k = key;
        for _ in 0..=cands.len() {
            if bad.contains(k) {
                return false;
            }
            match covered.get(k) {
                Some(next) => k = next,
                None => return true,
            }
        }
        false
    };
    let survives = |plan: &Option<Plan>| {
        plan.as_ref()
            .is_some_and(|p| p.bridges.iter().all(|b| available(&b.key)))
    };
    let mut keys: HashSet<String> = HashSet::new();
    let mut ranked_floors: HashSet<(String, usize)> = HashSet::new();
    let mut drop: Vec<(String, usize, usize, usize)> = Vec::new();
    for (tr, ii, pi, bi, wrapper, plan) in &planned {
        if survives(plan) {
            let plan = plan.as_ref().unwrap();
            for b in &plan.bridges {
                // A covered bridge stands for the one covering it, which is emitted in its place.
                let mut k = &b.key;
                keys.insert(k.clone());
                while let Some(next) = covered.get(k) {
                    k = next;
                    keys.insert(k.clone());
                }
            }
            for e in &plan.entries {
                if let Kind::Node { impls, .. } = &e.kind {
                    ranked_floors.extend(impls.iter().map(|ix| (e.trait_ident.to_string(), *ix)));
                }
            }
        } else if *wrapper {
            drop.push((tr.to_string(), *ii, *pi, *bi));
        }
    }
    // Drop the failed wrapper bounds, last first so that the indices stay valid.
    drop.sort();
    for (tr, ii, pi, bi) in drop.into_iter().rev() {
        let key = table.keys().find(|k| k.to_string() == tr).unwrap().clone();
        let im = &mut table.get_mut(&key).unwrap().2[ii];
        let wc = im.generics.where_clause.as_mut().unwrap();
        let mut preds: Vec<WherePredicate> =
            std::mem::take(&mut wc.predicates).into_iter().collect();
        if let WherePredicate::Type(pt) = &mut preds[pi] {
            let mut bounds: Vec<TypeParamBound> =
                std::mem::take(&mut pt.bounds).into_iter().collect();
            bounds.remove(bi);
            pt.bounds = bounds.into_iter().collect();
            if pt.bounds.is_empty() {
                preds.remove(pi);
            }
        }
        wc.predicates = preds.into_iter().collect();
    }
    let bridges = cands
        .into_iter()
        .filter(|b| keys.contains(&b.key) && !covered.contains_key(&b.key))
        .collect();
    Settled {
        bridges,
        keys,
        ranked_floors,
    }
}

/// The bridge `b` of `trait_`: a ranked impl at every rank, delegating every item to the real
/// trait. Emitted inside `ranked_traits`, next to the ranked trait.
pub(super) fn emit_bridge(trait_: &ItemTrait, rank_loc: usize, b: &BridgeReq) -> TokenStream {
    let rank = name!("Rank");
    let ranked = name!("{}Ranked", &trait_.ident);
    let ranked_args = trait_.generics.ty_generics().insert(rank_loc, pq!(#rank));
    let real = original_trait_path(trait_);
    let ty = &b.ty;
    let (trait_lts, trait_rest) = split_lifetimes(&trait_.generics.params);
    let (own_lts, own_rest) = split_lifetimes(&b.params);
    // A where clause only when not global: with no parameter at all, a false global bound is the
    // `trivial_bounds` error, and the body states the obligation anyway.
    let generic = !b.params.is_empty() || !trait_.generics.params.is_empty();
    let trait_where: Vec<&WherePredicate> =
        crate::names::where_predicates(&trait_.generics).collect();
    let mut items = TokenStream::new();
    for item in &trait_.items {
        match item {
            TraitItem::Fn(tf) => {
                let mut sig = tf.sig.clone();
                desugar_impl_trait_inputs(&mut sig);
                for (ix, input) in sig.inputs.iter_mut().enumerate() {
                    input.reduce_pat(ix);
                }
                let margs = type_const_idents(&tf.sig.generics);
                let turbofish = !margs.is_empty() && !sig_has_impl_trait_input(&tf.sig);
                let call = quote! {
                    <Self as #real>::#{&sig.ident}
                    #(if turbofish) { ::<#(#margs),*> }
                    (#(for input in &sig.inputs), { #{input.variable()} })
                };
                let cfgs = crate::extract_cfg_attrs(&tf.attrs);
                items.extend(quote! {
                    #(for a in &cfgs) { #a }
                    #[inline]
                    #sig {
                        #(if sig.unsafety.is_some()) { unsafe { #call } }
                        #(else) { #call }
                    }
                });
            }
            TraitItem::Type(tt) => {
                let ident = &tt.ident;
                let generics = &tt.generics;
                let targs = generics.ty_generics();
                let cfgs = crate::extract_cfg_attrs(&tt.attrs);
                items.extend(quote! {
                    #(for a in &cfgs) { #a }
                    type #ident #generics = <Self as #real>::#ident #targs #{&generics.where_clause};
                });
            }
            TraitItem::Const(tc) => {
                let ident = &tc.ident;
                let cty = &tc.ty;
                let cfgs = crate::extract_cfg_attrs(&tc.attrs);
                items.extend(quote! {
                    #(for a in &cfgs) { #a }
                    const #ident: #cty = <Self as #real>::#ident;
                });
            }
            _ => {}
        }
    }
    quote! {
        #(for a in &b.cfgs) { #a }
        #[allow(unused_mut, unused_variables, clippy::all)]
        impl<
            #(for p in &trait_lts) { #{param_decl(p, DeclBounds::Keep)}, }
            #(for p in &own_lts) { #p, }
            #rank,
            #(for p in &trait_rest) { #{param_decl(p, DeclBounds::Keep)}, }
            #(for p in &own_rest) { #p, }
        > #ranked #ranked_args for #ty
        #(if generic) {
            where
                #ty: #real,
                #(for w in &trait_where) { #w, }
        }
        {
            #items
        }
    }
}

/// The plan entries reached from the first entry, itself excluded, in first-reached order.
pub(super) fn reached(plan: &Plan) -> Vec<usize> {
    let mut seen = vec![false; plan.entries.len()];
    let mut out = Vec::new();
    let mut stack = vec![0usize];
    seen[0] = true;
    while let Some(ix) = stack.pop() {
        if let Kind::Node { children, .. } = &plan.entries[ix].kind {
            for &c in children.iter().rev() {
                if !seen[c] {
                    seen[c] = true;
                    out.push(c);
                    stack.push(c);
                }
            }
        }
    }
    out
}

/// Whether the frame of `impl_` may register the re-entry fn of plan entry `ix`. The registration
/// names `ty: Tr` on the real trait, so `impl_`'s own side bounds must prove it. That covers the
/// entry's own chain (`reachable_side_bounds_ok`), and every entry its ranked copies demand, since
/// that walk stops at a bare parameter. A bridged type passes when it has no parameter, or when
/// `impl_` states its premise as written. A node is checked the same way. A bare parameter of
/// `impl_` never passes: its real bound is stripped there.
pub(super) fn registration_ok(impl_: &ItemImpl, plan: &Plan, ix: usize, table: &Table) -> bool {
    let own_side = own_side_keys(impl_, table);
    let params = crate::names::type_param_idents(&impl_.generics);
    let mut memo: HashMap<usize, bool> = HashMap::new();
    fn go(
        impl_: &ItemImpl,
        plan: &Plan,
        ix: usize,
        table: &Table,
        own_side: &HashSet<String>,
        params: &HashSet<Ident>,
        memo: &mut HashMap<usize, bool>,
    ) -> bool {
        if let Some(&v) = memo.get(&ix) {
            return v;
        }
        memo.insert(ix, true); // a cycle back to an entry being checked holds by that entry
        let e = &plan.entries[ix];
        let ok = match &e.kind {
            Kind::Param => false,
            Kind::Bridge => {
                let ty = &e.ty;
                !mentions(ty, params) || {
                    let tr = &e.trait_ident;
                    let targs = &e.targs;
                    let bound: TraitBound = pq!(#tr #(if !targs.is_empty()) { <#(#targs),*> });
                    own_side.contains(&side_bound_key(ty, &bound, &impl_.self_ty))
                }
            }
            Kind::Node { children, .. } => {
                reachable_side_bounds_ok(impl_, &e.ty, &e.trait_ident, &e.targs, table)
                    && children
                        .iter()
                        .all(|&c| go(impl_, plan, c, table, own_side, params, memo))
            }
        };
        memo.insert(ix, ok);
        ok
    }
    go(impl_, plan, ix, table, &own_side, &params, &mut memo)
}

/// Whether an impl taken over (`adopted`, self types bare) implements the outer shape of `ty` for
/// `bound`. This is `peel`'s test for keeping a wrapper whole. The bound must name a routed trait
/// bare, with plain arguments only. Some impl of that trait must match `ty` (self type and trait
/// arguments) as `reachable_side_bounds_ok` matches it.
pub(crate) fn shape_matches(adopted: &[ItemImpl], ty: &Type, bound: &TypeParamBound) -> bool {
    !shape_matching_impls(adopted, ty, bound).is_empty()
}

/// What the module's own impl of a wrapper kept whole demands of the wrapper's parts
/// (`kept_whole_demands`).
pub(crate) struct WholeDemands {
    /// Of the parts that name no member: premises for the impl naming the wrapper.
    pub(crate) premises: Vec<(Type, TraitBound)>,
    /// Of the parts that name a member: the routed bounds the impl puts on them, which are the
    /// wrapper's edges to its members. `None` when they cannot all be read. Then every member
    /// inside the wrapper is taken to be an edge.
    pub(crate) members: Option<Vec<(Type, TraitBound)>>,
}

/// What the module's own impl of a wrapper kept whole demands of the wrapper's parts.
///
/// Of a part that names no member, a premise for the impl naming the wrapper. `(B<U>, Vec<U>):
/// Loop`, with `impl<X: Loop, Y: Loop> Loop for (X, Y)` taken over, gives `Vec<U>: Loop`. A wrapper
/// kept whole has its impl in the module, so its demands are known. The frame naming the wrapper
/// registers a bridged part only where it states that part's premise (`registration_ok`). Each
/// premise follows from the kept bound through that impl, so it narrows nothing. Premises are read
/// only from the impl's routed bounds on its own type parameters that the match fixes. A bound with
/// a binder or a non-type argument is skipped.
///
/// Of a part that names a member, the edge to it: `B: Loop` for the pair above. An impl that puts
/// no bound on the part (`impl<X, Y> Loop for (X, Y)`) demands nothing of it, so the member is no
/// edge, and its premises do not reach the impl naming the wrapper. A bound the impl puts on a
/// member itself (`where B: Loop`) is an edge too. A routed bound on such a part that cannot be
/// said in the terms of the wrapper (a binder, `Self`, a projection, a parameter the match leaves
/// open, a trait named by a path) leaves the edges unread (`members` is `None`).
///
/// Only read when exactly one impl taken over matches. Otherwise nothing is known.
pub(crate) fn kept_whole_demands(
    adopted: &[ItemImpl],
    ty: &Type,
    bound: &TypeParamBound,
    routed: &HashSet<Ident>,
    heads: &HashSet<Ident>,
) -> WholeDemands {
    let matched = shape_matching_impls(adopted, ty, bound);
    let [(im, subst)] = matched.as_slice() else {
        return WholeDemands {
            premises: Vec::new(),
            members: None,
        };
    };
    let params = crate::names::type_param_idents(&im.generics);
    let open: HashSet<Ident> = params
        .iter()
        .filter(|p| !subst.contains_key(&p.to_string()))
        .cloned()
        .collect();
    // The parameters that stand for a part naming a member.
    let member_params: HashSet<Ident> = params
        .iter()
        .filter(|p| {
            let part = crate::unify::substitute(&pq!(#p), subst);
            crate::names::names_bare(&part, heads)
        })
        .cloned()
        .collect();
    // `tb` in bare spelling, with the match applied to its arguments. `None` for a non-type
    // argument, or one naming a parameter the match leaves open.
    let in_wrapper_terms = |tb: &TraitBound| -> Option<TraitBound> {
        let mut tb = tb.clone();
        crate::names::strip_leading_self(&mut tb.path);
        if let PathArguments::AngleBracketed(ab) =
            &mut tb.path.segments.last_mut().unwrap().arguments
        {
            for arg in ab.args.iter_mut() {
                let GenericArgument::Type(t) = arg else {
                    return None;
                };
                if mentions(t, &open) {
                    return None;
                }
                *t = crate::unify::substitute(t, subst);
            }
        }
        Some(tb)
    };
    let mut premises: Vec<(Type, TraitBound)> = Vec::new();
    let mut members: Option<Vec<(Type, TraitBound)>> = Some(Vec::new());
    let mut read = |bounded: &Type, b: &TypeParamBound, binder: bool| {
        let TypeParamBound::Trait(tb) = b else {
            return;
        };
        let routed_bare = crate::names::is_routed_bound(b, routed);
        let member_part = mentions_self(bounded)
            || mentions(bounded, &member_params)
            || crate::names::names_bare(&crate::unify::substitute(bounded, subst), heads);
        if !member_part {
            if binder
                || tb.lifetimes.is_some()
                || !routed_bare
                || !is_bare_param(bounded, &params)
                || mentions(bounded, &open)
            {
                return;
            }
            if let Some(tb) = in_wrapper_terms(tb) {
                premises.push((crate::unify::substitute(bounded, subst), tb));
            }
            return;
        }
        // A part naming a member. A trait the cycle does not rank (`X: Clone`) is no edge.
        let names_routed = tb
            .path
            .segments
            .last()
            .is_some_and(|s| routed.contains(&s.ident));
        if !matches!(tb.modifier, TraitBoundModifier::None) || !names_routed {
            return;
        }
        let edge = (routed_bare
            && !binder
            && tb.lifetimes.is_none()
            && !mentions_self(bounded)
            && !mentions(bounded, &open)
            && !projects(bounded, &params))
        .then(|| {
            Some((
                crate::unify::substitute(bounded, subst),
                in_wrapper_terms(tb)?,
            ))
        })
        .flatten();
        match (edge, &mut members) {
            (Some(edge), Some(list)) => list.push(edge),
            _ => members = None,
        }
    };
    for tp in im.generics.type_params() {
        let param: Type = pq!(#{&tp.ident});
        for b in &tp.bounds {
            read(&param, b, false);
        }
    }
    for pt in crate::names::type_predicates(&im.generics) {
        for b in &pt.bounds {
            read(&pt.bounded_ty, b, pt.lifetimes.is_some());
        }
    }
    WholeDemands { premises, members }
}

/// Whether `ty` holds a projection (`X::Out`, `<X as Tr>::Out`) that one of `params` could be
/// under. The match replaces a parameter only where it is the whole type.
fn projects(ty: &Type, params: &HashSet<Ident>) -> bool {
    struct V<'a>(&'a HashSet<Ident>, bool);
    impl<'ast> syn::visit::Visit<'ast> for V<'_> {
        fn visit_type_path(&mut self, tp: &'ast TypePath) {
            if tp.qself.is_some()
                || (tp.path.segments.len() > 1
                    && tp.path.leading_colon.is_none()
                    && self.0.contains(&tp.path.segments[0].ident))
            {
                self.1 = true;
            }
            syn::visit::visit_type_path(self, tp);
        }
    }
    let mut v = V(params, false);
    syn::visit::Visit::visit_type(&mut v, ty);
    v.1
}

/// The impls taken over that implement the outer shape of `ty` for `bound`, each with its match.
fn shape_matching_impls<'a>(
    adopted: &'a [ItemImpl],
    ty: &Type,
    bound: &TypeParamBound,
) -> Vec<(&'a ItemImpl, Subst)> {
    let TypeParamBound::Trait(tb) = bound else {
        return Vec::new();
    };
    if tb.lifetimes.is_some() || tb.path.leading_colon.is_some() || tb.path.segments.len() != 1 {
        return Vec::new();
    }
    let seg = &tb.path.segments[0];
    let plain = match &seg.arguments {
        PathArguments::None => true,
        PathArguments::AngleBracketed(ab) => ab.args.iter().all(|a| {
            matches!(
                a,
                GenericArgument::Type(_) | GenericArgument::Lifetime(_) | GenericArgument::Const(_)
            )
        }),
        PathArguments::Parenthesized(_) => false,
    };
    if !plain {
        return Vec::new();
    }
    let targs = nonlifetime_path_args(&seg.arguments);
    adopted
        .iter()
        .filter_map(|im| {
            let (_, path, _) = im.trait_.as_ref()?;
            let mut path = path.clone();
            crate::names::strip_leading_self(&mut path);
            if path.segments.len() != 1 || path.segments[0].ident != seg.ident {
                return None;
            }
            let vars = crate::names::type_param_idents(&im.generics);
            let im_targs = nonlifetime_path_args(&path.segments[0].arguments);
            crate::unify::unify_obligation(&vars, &im.self_ty, &im_targs, ty, &targs)
                .map(|s| (im, s))
        })
        .collect()
}
