//! Peel container wrappers off a cyclic where-bound, so the ranked engine has a head it can rank.
//!
//! The ranked engine rewrites a cyclic bound `X: Tr` to `X: TrRanked<Rank>`, which resolves only
//! when `X`'s head type has a ranked impl in this module. A bound on a wrapped type
//! (`Vec<Box<Stmt<S>>>: Tr`, common when generated from a struct field) has head `Vec`, which has
//! none. But the cycle member is right there in the type arguments. For the cycle,
//! `Vec<Box<Stmt<S>>>: Tr` and `Stmt<S>: Tr` are the same obligation, since the container's own
//! impl supplies the rest. So this pass rewrites the first into the second. Then
//! `validate_impl_where_bounds` can insist that every remaining cyclic bound has a rankable head.
//!
//! A peel re-targets the bound at the members inside it and claims nothing about the rest of the
//! wrapper. Its other type arguments get no bound: the wrapper's impl decides what it needs of
//! them, and decycle cannot see that impl. `impl<X: Tr> Tr for (X, u8)` needs nothing of `u8`, and
//! `impl<T> Tr for PhantomData<T>` nothing at all. So `(B, u8): Tr` peels to `B: Tr` alone.
//!
//! Bounds that are not cyclic, and cyclic bounds that already have a rankable head (or target
//! `Self` or an impl type parameter), are left as written. Only a member head's spelling is made
//! bare (`self::Term` → `Term`): the impls are re-emitted two modules deeper, where only the bare
//! name still names the member.
//!
//! **A wrapper the module implements is also kept whole.** When an impl taken over implements a
//! wrapper's outer shape (`impl<X: Tr, Y: Tr> Tr for (X, Y)`), a call through the wrapper resolves
//! through that impl's ranked copies. Only a bound on the whole wrapper fixes its rank. So the
//! outermost such wrapper is kept next to the members: `(B, crate::other::Leaf): Tr` stays,
//! besides `B: Tr`, as an edge. Its impl is in sight, so what it demands of the non-member parts
//! is known and added as premises (`crate::other::Leaf: Tr` for the pair above). They follow from
//! the bound through that impl, and the frame needs them to register bridges. `wrapper` decides
//! whether the chain can be ranked; if not, it drops the bound again.
//!
//! A member inside such a wrapper is an edge only as far as the wrapper's impl demands it. With
//! `impl<X, Y> Tr for (X, Y)`, `(B, u8): Tr` needs nothing of `B`: it stays whole with no edge to
//! `B`, and `B`'s premises do not reach the impl naming the pair. With `impl<X: Tr, Y> Tr for
//! (X, Y)`, the edge is `B: Tr`. A demand on a part that is itself a wrapper is peeled the same
//! way. When the impl's demands cannot be read, every member inside the wrapper is an edge.
//!
//! A member the impl's bodies call themselves is an edge too, whatever the wrapper's impl demands:
//! `B.step(n)` beside `(Leaf, B): Tr` needs `B: Tr`, as it does without decycle. Without the edge
//! the ranked copy of the body cannot tell the rank of the call (`E0283`). Only a call that plainly
//! names the member counts (`directly_called`).
//!
//! **A named wrapper the module implements is a member.** `Pair<Item, crate::other::Sep>: Tr<A>`,
//! beside `impl<A, X: Tr<A>, Y: Tr<A>> Tr<A> for Pair<X, Y>`, has a member head, so it is left as
//! written. Its impl's demands on the parts outside the cycle become premises all the same
//! (`crate::other::Sep: Tr<A>`, see `Cx::head_premises`). A part naming a member is followed into
//! through its own impl, here and inside a wrapper kept whole, outside a `for<..>` binder.

use std::collections::HashSet;
use syn::punctuated::Punctuated;
use syn::{
    Expr, GenericArgument, Ident, ItemImpl, PathArguments, Token, TraitBound, Type, TypeParamBound,
    TypePath, WherePredicate,
};
use template_quote::quote;

use crate::ranked::finalize::wrapper::WholeDemands;

/// What the impl of a wrapper kept whole demands of its parts.
pub(crate) type WholeDemandsOf<'a> = dyn Fn(&Type, &TypeParamBound) -> WholeDemands + 'a;

/// How many wrappers deep a kept wrapper's demands are followed. Past that, every member inside
/// is an edge.
const WRAPPER_DEPTH: usize = 8;

/// Rewrite every peelable cyclic bound of `item_impl` in place.
///
/// `keep_whole(ty, bound)` says whether an impl taken over implements the shape of `ty` (a wrapper
/// around a member, in bare spelling) for `bound`. The outermost such wrapper is kept whole next
/// to the members. `whole_demands(ty, bound)` gives what that impl demands of the wrapper's parts:
/// of the non-member parts, premises beside it; of the member parts, the edges to the members.
pub(crate) fn peel_cyclic_bounds(
    item_impl: &mut ItemImpl,
    all_traits: &HashSet<Ident>,
    cycle_self_heads: &HashSet<Ident>,
    is_local_target: &dyn Fn(&Type) -> bool,
    keep_whole: &dyn Fn(&Type, &TypeParamBound) -> bool,
    whole_demands: &WholeDemandsOf<'_>,
) {
    let cx = Cx {
        heads: cycle_self_heads,
        keep_whole,
        whole_demands,
        is_local_target,
    };
    let params = crate::names::type_param_idents(&item_impl.generics);
    // A type parameter that shadows a member's name would read as the member below.
    let shadows_member = params.iter().any(|p| cycle_self_heads.contains(p));
    let called = directly_called(item_impl, all_traits, cycle_self_heads);
    let Some(where_clause) = &mut item_impl.generics.where_clause else {
        return;
    };
    let mut out: Punctuated<WherePredicate, Token![,]> = Punctuated::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push = |p: WherePredicate, out: &mut Punctuated<WherePredicate, Token![,]>| {
        if seen.insert(quote!(#p).to_string()) {
            out.push(p);
        }
    };

    for pred in where_clause.predicates.iter() {
        let WherePredicate::Type(pt) = pred else {
            push(pred.clone(), &mut out);
            continue;
        };
        // Already fine: `Self` or an impl type parameter.
        if is_local_target(&pt.bounded_ty) {
            push(pred.clone(), &mut out);
            continue;
        }
        // Already fine: a head that is a cycle member, by its bare or `self::` spelling only.
        if crate::helper::ranked_target(&pt.bounded_ty, cycle_self_heads, &params)
            == Some(crate::helper::Target::Member)
        {
            // Emit the bare spelling, as for the peeled targets below. `nesting` would lift a
            // `self::` path to an alias, and `finalize` would no longer see the member's head.
            // Unless the bare name is the impl's own type parameter, which shadows the member.
            let mut bare = pt.bounded_ty.clone();
            if let Type::Path(TypePath { qself: None, path }) = &mut bare {
                crate::names::strip_leading_self(path);
            }
            let mut pred = pred.clone();
            if let WherePredicate::Type(pt) = &mut pred {
                if !is_local_target(&bare) {
                    pt.bounded_ty = bare;
                }
            }
            push(pred, &mut out);
            // A member may be a wrapper (`Pair<Item, crate::other::Sep>: Tr<A>`, with the module's
            // `impl<A, X: Tr<A>, Y: Tr<A>> Tr<A> for Pair<X, Y>`). What its impl needs of the
            // parts outside the cycle becomes premises, as for a wrapper kept whole below.
            if !shadows_member {
                for p in cx.head_premises(pt, &params, all_traits) {
                    push(p, &mut out);
                }
            }
            continue;
        }
        let (mut cyclic, other): (Vec<TypeParamBound>, Vec<TypeParamBound>) = pt
            .bounds
            .iter()
            .cloned()
            .partition(|b| crate::names::is_routed_bound(b, all_traits));
        // `self::Tr` and `Tr` mean the same edge; emit the canonical bare spelling.
        for b in cyclic.iter_mut() {
            if let TypeParamBound::Trait(TraitBound { path, .. }) = b {
                crate::names::strip_leading_self(path);
            }
        }
        if cyclic.is_empty() {
            push(pred.clone(), &mut out);
            continue;
        }
        let targets = cycle_types_within(&pt.bounded_ty, cycle_self_heads);
        if targets.is_empty() {
            // Nothing to peel to. Left as written so `validate_impl_where_bounds` reports the
            // bound the user wrote.
            push(pred.clone(), &mut out);
            continue;
        }
        // The predicate's `for<'a>` binder comes along: a peeled target may use a bound lifetime
        // (`for<'a> Wrapper<Sub<'a>>: Tr` ⇒ `for<'a> Sub<'a>: Tr`), else undeclared (E0261).
        let binder = &pt.lifetimes;
        // Each member is an edge, unless it is inside a wrapper kept whole, whose impl says which
        // of its members are. The rest of the wrapper gets no bound.
        let mut edges = Edges::default();
        // The wrappers kept whole, each after the premises its impl demands of the other parts.
        let mut whole: Vec<WherePredicate> = Vec::new();
        for b in &cyclic {
            if shadows_member {
                targets.iter().for_each(|t| edges.add(t, b));
                continue;
            }
            let (wrappers, loose) = cx.split(&pt.bounded_ty, b);
            loose.iter().for_each(|t| edges.add(t, b));
            for w in wrappers {
                let demands = whole_demands(&w, b);
                // What the impls of the members inside need of their own parts (`Sep` in
                // `(Pair<Item, Sep>, u8)`), as for a bound on a member head above.
                let mut inner = Vec::new();
                if binder.is_none() {
                    let mut seen = HashSet::from([format!("{}|{}", quote!(#w), quote!(#b))]);
                    cx.follow_members(&w, demands.members.clone(), 0, &mut seen, &mut inner);
                }
                cx.demanded_edges(&w, b, demands.members, 0, &mut edges);
                // A member the bodies call themselves needs the edge anyway.
                for t in cycle_types_within(&w, cycle_self_heads) {
                    if crate::names::local_type_head_ident(&t).is_some_and(|h| called.contains(&h))
                    {
                        edges.add(&t, b);
                    }
                }
                for (part, tb) in demands.premises {
                    whole.push(syn::parse_quote!(#binder #part: #tb));
                }
                for (part, tb) in inner {
                    if cx.gives_premise(&part, &params) {
                        whole.push(syn::parse_quote!(#part: #tb));
                    }
                }
                whole.push(syn::parse_quote!(#binder #w: #b));
            }
        }
        for (target, bounds) in edges.0 {
            push(syn::parse_quote!(#binder #target: #(#bounds)+*), &mut out);
        }
        // Keep the outermost wrapper an impl taken over implements, for each bound.
        for p in whole {
            push(p, &mut out);
        }
        // An unrelated bound (`T: Tr + Clone`) stays on the original type. Peeling it would move
        // a constraint onto a different type.
        if !other.is_empty() {
            let bounded = &pt.bounded_ty;
            push(syn::parse_quote!(#binder #bounded: #(#other)+*), &mut out);
        }
    }
    where_clause.predicates = out;
}

/// The heads of the members that `im`'s bodies plainly call a method on: a method call whose
/// receiver is the member's value (`B.step(n)`, `B(x).f()`, `B { .. }.f()`, `(&B).f()`), a
/// qualified call on it (`<B as Tr>::f(..)`), or a call of a `#[decycle]` trait's method whose first
/// argument is one (`Tr::f(&B, ..)`). A call on a local or a field of that type is not seen.
fn directly_called(
    im: &ItemImpl,
    all_traits: &HashSet<Ident>,
    heads: &HashSet<Ident>,
) -> HashSet<Ident> {
    struct Calls<'a> {
        all_traits: &'a HashSet<Ident>,
        heads: &'a HashSet<Ident>,
        found: HashSet<Ident>,
    }
    impl Calls<'_> {
        /// The member `e` plainly is a value of.
        fn member_value(&self, e: &Expr) -> Option<Ident> {
            match e {
                Expr::Paren(p) => self.member_value(&p.expr),
                Expr::Group(g) => self.member_value(&g.expr),
                Expr::Reference(r) => self.member_value(&r.expr),
                Expr::Path(p) if p.qself.is_none() => self.member(&p.path),
                Expr::Struct(s) if s.qself.is_none() => self.member(&s.path),
                Expr::Call(c) => match &*c.func {
                    Expr::Path(p) if p.qself.is_none() => self.member(&p.path),
                    _ => None,
                },
                _ => None,
            }
        }
        fn member(&self, path: &syn::Path) -> Option<Ident> {
            crate::names::bare_ident(path)
                .filter(|i| self.heads.contains(*i))
                .cloned()
        }
    }
    impl<'ast> syn::visit::Visit<'ast> for Calls<'_> {
        fn visit_expr_method_call(&mut self, mc: &'ast syn::ExprMethodCall) {
            if let Some(head) = self.member_value(&mc.receiver) {
                self.found.insert(head);
            }
            syn::visit::visit_expr_method_call(self, mc);
        }
        fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
            if let Expr::Path(p) = &*c.func {
                let mut trait_path = p.path.clone();
                if let Some(q) = &p.qself {
                    trait_path.segments =
                        p.path.segments.iter().take(q.position).cloned().collect();
                } else if trait_path.segments.len() > 1 {
                    trait_path.segments.pop();
                }
                crate::names::strip_leading_self(&mut trait_path);
                let cyclic = trait_path.leading_colon.is_none()
                    && trait_path.segments.len() == 1
                    && self.all_traits.contains(&trait_path.segments[0].ident);
                let on = match &p.qself {
                    Some(q) => crate::names::local_type_head_ident(&q.ty)
                        .filter(|h| self.heads.contains(h)),
                    None => c.args.first().and_then(|a| self.member_value(a)),
                };
                if let Some(head) = on.filter(|_| cyclic) {
                    self.found.insert(head);
                }
            }
            syn::visit::visit_expr_call(self, c);
        }
    }
    let mut calls = Calls {
        all_traits,
        heads,
        found: HashSet::new(),
    };
    for item in &im.items {
        if let syn::ImplItem::Fn(f) = item {
            syn::visit::Visit::visit_block(&mut calls, &f.block);
        }
    }
    calls.found
}

/// The member edges of one predicate: each target in first-appearance order, with its bounds.
#[derive(Default)]
struct Edges(Vec<(Type, Vec<TypeParamBound>)>);

impl Edges {
    fn add(&mut self, target: &Type, bound: &TypeParamBound) {
        let (t, b) = (quote!(#target).to_string(), quote!(#bound).to_string());
        match self
            .0
            .iter_mut()
            .find(|(have, _)| quote!(#have).to_string() == t)
        {
            Some((_, bounds)) => {
                if !bounds.iter().any(|have| quote!(#have).to_string() == b) {
                    bounds.push(bound.clone());
                }
            }
            None => self.0.push((target.clone(), vec![bound.clone()])),
        }
    }
}

/// What the peel reads a wrapper against.
struct Cx<'a> {
    heads: &'a HashSet<Ident>,
    keep_whole: &'a dyn Fn(&Type, &TypeParamBound) -> bool,
    whole_demands: &'a WholeDemandsOf<'a>,
    is_local_target: &'a dyn Fn(&Type) -> bool,
}

impl Cx<'_> {
    /// The premises for `pt`, a bound whose head is a member, on what the member's impl needs of
    /// the parts of its type outside the cycle. With `impl<A, X: Tr<A>, Y: Tr<A>> Tr<A> for
    /// Pair<X, Y>` taken over, `Pair<Item, crate::other::Sep>: Tr<A>` gives
    /// `crate::other::Sep: Tr<A>`. They follow from the bound through that impl, so they narrow
    /// nothing, and the frame needs them to register the bridges of those parts.
    ///
    /// A part that names a member, and that the impl bounds, is followed into: its own impl's
    /// premises are added too (`Pair<Group<Open, Item, Close>, Leaf>` gives `Leaf`, `Open` and
    /// `Close`). Not under a `for<..>` binder: the engine registers no chain under one, so a premise
    /// that made such a chain compile would panic past the floor. Only the member's own parts get
    /// premises there.
    ///
    /// No premise names a member (`kept_whole_demands` leaves those parts out), and none is given
    /// when the type might name one that the peel does not see: through a type alias or a
    /// `use .. as` rename (spelled `self::L` by now), another relative path, or `Self`. Nor does a
    /// part that `gives_premise` refuses.
    fn head_premises(
        &self,
        pt: &syn::PredicateType,
        params: &HashSet<Ident>,
        all_traits: &HashSet<Ident>,
    ) -> Vec<WherePredicate> {
        let Some(ty) = bare_wrapper(&pt.bounded_ty, self.heads) else {
            return Vec::new();
        };
        let binder = &pt.lifetimes;
        let mut found: Vec<(Type, TraitBound)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for b in pt.bounds.iter() {
            if !crate::names::is_routed_bound(b, all_traits) {
                continue;
            }
            let mut b = b.clone();
            if let TypeParamBound::Trait(TraitBound { path, .. }) = &mut b {
                crate::names::strip_leading_self(path);
            }
            self.parts_premises(&ty, &b, binder.is_none(), 0, &mut seen, &mut found);
        }
        found
            .into_iter()
            .filter(|(part, _)| self.gives_premise(part, params))
            .map(|(part, tb)| syn::parse_quote!(#binder #part: #tb))
            .collect()
    }

    /// Add to `out` what the impl of `ty` (a member, or a wrapper kept whole) demands of its parts
    /// outside the cycle under `bound`, and, when `follow`, what the impls of its parts naming a
    /// member demand of theirs (`follow_members`). `seen` holds the `ty: bound` already read.
    fn parts_premises(
        &self,
        ty: &Type,
        bound: &TypeParamBound,
        follow: bool,
        depth: usize,
        seen: &mut HashSet<String>,
        out: &mut Vec<(Type, TraitBound)>,
    ) {
        if !seen.insert(format!("{}|{}", quote!(#ty), quote!(#bound))) {
            return;
        }
        let demands = (self.whole_demands)(ty, bound);
        out.extend(demands.premises);
        if follow {
            self.follow_members(ty, demands.members, depth, seen, out);
        }
    }

    /// Add to `out` the premises of the parts of `ty` that name a member, under the bounds `ty`'s
    /// impl puts on them (`members`): a member is read like `ty`, and a wrapper without a member
    /// head through the wrappers kept whole inside it. Only a part of `ty` itself is followed. A
    /// bound the impl puts on another member (`where B: Tr`) is that member's own edge, along which
    /// premise sharing carries its premises.
    fn follow_members(
        &self,
        ty: &Type,
        members: Option<Vec<(Type, TraitBound)>>,
        depth: usize,
        seen: &mut HashSet<String>,
        out: &mut Vec<(Type, TraitBound)>,
    ) {
        if depth >= WRAPPER_DEPTH {
            return;
        }
        let within = |part: &Type| {
            let part = quote!(#part).to_string();
            crate::names::type_has(ty, &|t| quote!(#t).to_string() == part)
        };
        for (part, tb) in members.into_iter().flatten() {
            if !within(&part) {
                continue;
            }
            let b = TypeParamBound::Trait(tb);
            if crate::names::local_type_head_ident(&part).is_some_and(|h| self.heads.contains(&h)) {
                self.parts_premises(&part, &b, true, depth + 1, seen, out);
                continue;
            }
            let (wrappers, _) = self.split(&part, &b);
            for w in wrappers {
                self.parts_premises(&w, &b, true, depth + 1, seen, out);
            }
        }
    }

    /// Whether a part the impl of a member demands something of may get that as a premise. Not a
    /// part that is `Self` or one of the impl's type parameters: a routed bound on it is an edge,
    /// which the ranked chain descends, not a premise. Nor a part that is a projection
    /// (`<H as Delims>::Open`, or `H::Open` for one of `params`): no ranked impl can be written for
    /// it, so the chain through it fails whatever the impl states.
    fn gives_premise(&self, part: &Type, params: &HashSet<Ident>) -> bool {
        !(self.is_local_target)(part) && !has_projection(part, params)
    }

    /// The wrappers inside `ty` kept whole under `bound` (`kept_wrappers`), and the members
    /// outside them, in bare spelling.
    fn split(&self, ty: &Type, bound: &TypeParamBound) -> (Vec<Type>, Vec<Type>) {
        let mut kept = Vec::new();
        kept_wrappers(ty, self.heads, &|w| (self.keep_whole)(w, bound), &mut kept);
        let mut loose = cycle_types_within(ty, self.heads);
        for inside in kept.iter().flat_map(|w| cycle_types_within(w, self.heads)) {
            let inside = quote!(#inside).to_string();
            if let Some(k) = loose.iter().position(|t| quote!(#t).to_string() == inside) {
                loose.remove(k);
            }
        }
        (kept, loose)
    }

    /// Add the edges of `w`, kept whole under `bound`, to the members inside it: those its impl
    /// demands (`members`), or all of them when that is not known.
    fn demanded_edges(
        &self,
        w: &Type,
        bound: &TypeParamBound,
        members: Option<Vec<(Type, TraitBound)>>,
        depth: usize,
        edges: &mut Edges,
    ) {
        let Some(members) = members.filter(|_| depth < WRAPPER_DEPTH) else {
            for t in cycle_types_within(w, self.heads) {
                edges.add(&t, bound);
            }
            return;
        };
        for (part, tb) in members {
            let b = TypeParamBound::Trait(tb);
            // A member's head: the edge itself.
            if crate::names::local_type_head_ident(&part).is_some_and(|h| self.heads.contains(&h)) {
                let mut part = part;
                if let Type::Path(TypePath { qself: None, path }) = &mut part {
                    crate::names::strip_leading_self(path);
                }
                edges.add(&part, &b);
                continue;
            }
            let (wrappers, loose) = self.split(&part, &b);
            loose.iter().for_each(|t| edges.add(t, &b));
            for inner in wrappers {
                let demands = (self.whole_demands)(&inner, &b);
                self.demanded_edges(&inner, &b, demands.members, depth + 1, edges);
            }
        }
    }
}

/// The outermost wrappers inside `ty` (itself included) that contain a member, are not one, and
/// satisfy `keep`, each in bare spelling (`self::B` → `B`). Walks type arguments, tuple elements,
/// referents, and array or slice elements. A wrapper that cannot be spelled the same two modules
/// deeper (it mentions `Self`, or a relative path other than a member's `self::`) is not kept.
fn kept_wrappers(
    ty: &Type,
    heads: &HashSet<Ident>,
    keep: &dyn Fn(&Type) -> bool,
    out: &mut Vec<Type>,
) {
    if cycle_types_within(ty, heads).is_empty() {
        return;
    }
    if matches!(ty, Type::Path(TypePath { qself: None, path })
        if crate::names::path_names_local_ident(path, heads))
    {
        return;
    }
    if let Some(bare) = bare_wrapper(ty, heads) {
        if keep(&bare) {
            out.push(bare);
            return;
        }
    }
    match ty {
        Type::Path(TypePath { qself: None, path }) => {
            for seg in &path.segments {
                if let PathArguments::AngleBracketed(args) = &seg.arguments {
                    for arg in &args.args {
                        if let GenericArgument::Type(t) = arg {
                            kept_wrappers(t, heads, keep, out);
                        }
                    }
                }
            }
        }
        Type::Tuple(t) => t
            .elems
            .iter()
            .for_each(|e| kept_wrappers(e, heads, keep, out)),
        Type::Reference(r) => kept_wrappers(&r.elem, heads, keep, out),
        Type::Ptr(p) => kept_wrappers(&p.elem, heads, keep, out),
        Type::Array(a) => kept_wrappers(&a.elem, heads, keep, out),
        Type::Slice(s) => kept_wrappers(&s.elem, heads, keep, out),
        Type::Paren(p) => kept_wrappers(&p.elem, heads, keep, out),
        Type::Group(g) => kept_wrappers(&g.elem, heads, keep, out),
        _ => {}
    }
}

/// Whether `ty` holds a projection: a qualified path (`<H as Delims>::Open`) or a path under one of
/// `params` (`H::Open`).
fn has_projection(ty: &Type, params: &HashSet<Ident>) -> bool {
    crate::names::type_has(ty, &|t| {
        matches!(t, Type::Path(TypePath { qself, path }) if qself.is_some()
            || (path.leading_colon.is_none()
                && path.segments.len() > 1
                && params.contains(&path.segments[0].ident)))
    })
}

/// `ty` with every member's `self::` dropped, or `None` when it mentions `Self` or another
/// relative path (`super::x`, `self::x` for a non-member), which `nesting` would re-spell.
fn bare_wrapper(ty: &Type, heads: &HashSet<Ident>) -> Option<Type> {
    struct Bare<'a> {
        heads: &'a HashSet<Ident>,
        ok: bool,
    }
    impl syn::visit_mut::VisitMut for Bare<'_> {
        fn visit_path_mut(&mut self, path: &mut syn::Path) {
            if crate::names::path_names_local_ident(path, self.heads) {
                crate::names::strip_leading_self(path);
            } else if path.leading_colon.is_none()
                && path
                    .segments
                    .first()
                    .is_some_and(|s| s.ident == "self" || s.ident == "super" || s.ident == "Self")
            {
                self.ok = false;
            }
            syn::visit_mut::visit_path_mut(self, path);
        }
    }
    let mut t = ty.clone();
    let mut v = Bare { heads, ok: true };
    syn::visit_mut::VisitMut::visit_type_mut(&mut v, &mut t);
    v.ok.then_some(t)
}

/// Every cycle member type anywhere inside `ty`, outermost first. A member found twice is listed
/// twice; the peel's `push` keeps the first predicate.
///
/// A member is recognised only by a bare or `self::` ident. `crate::other::Stmt` is a different
/// item from the local `Stmt`, so it is not peeled to. Its generic arguments are still visited:
/// `crate::other::Wrap<Stmt>` reaches the local `Stmt`.
fn cycle_types_within(ty: &Type, cycle_self_heads: &HashSet<Ident>) -> Vec<Type> {
    bare_spelled(crate::names::bare_named_in(ty, &|i| {
        cycle_self_heads.contains(i)
    }))
    .collect()
}

/// The members found, in bare spelling. A peeled target is re-emitted two modules deeper, where a
/// `self::` path would resolve against the wrong module.
fn bare_spelled(found: Vec<&TypePath>) -> impl Iterator<Item = Type> + '_ {
    found.into_iter().map(|tp| {
        let mut tp = tp.clone();
        crate::names::strip_leading_self(&mut tp.path);
        Type::Path(tp)
    })
}
