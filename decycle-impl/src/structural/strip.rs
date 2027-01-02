//! Which bounds of a cycle's impls the strip removes, and what a bound on a wrapper is replaced
//! with.
//!
//! A cyclic bound names a cycle member under the cycle's trait (`Item: Tr<A>`). The strip removes
//! it from the generated impls, and the member's natural impl proves it instead. Two kinds of
//! bound need more care:
//!
//! - **A bound more general than the member's impls** (`A: Tr<V>` with only
//!   `impl<T> Tr<Vec<T>> for A`). The natural impl proves it only for some `V`, so the strip keeps
//!   it as a premise (`outruns_headers`). It is still an edge of the cycle graph.
//! - **A bound on a wrapper the module implements** (`Pair<Item, Sep>: Tr<A>`, with
//!   `impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P>` in the module). It is replaced by what that
//!   impl demands of the wrapper's arguments (`unfold_wrapped_bounds`): `Item: Tr<A>`, a bound on
//!   a member, and `Sep: Tr<A>`, a premise. This runs before premise sharing, so the premise
//!   reaches every impl of the cycle that needs it. The impl may demand a member under another
//!   trait of the cycle (`(Term, Leaf): Size<T>` with `impl<T, X: Other<T>, Y> Size<T> for (X, Y)`
//!   becomes `Term: Other<T>`), as the cycle's graph follows it (`EdgeWalk`).

use super::*;
use crate::names::strip_parens;
use crate::unify::{spelling, Matcher, Names, Params, Reading};
use std::cell::RefCell;
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{PredicateType, TraitBound, TypeParamBound, TypePath};

/// Does `bounded: tb` name a member of `scc` under `tb`'s trait? `bounded` has `Self` resolved.
pub(crate) fn is_cyclic_bound(
    bounded: &Type,
    tb: &TraitBound,
    scc: &Scc,
    adt_names: &HashSet<String>,
) -> bool {
    trait_key(&tb.path).is_some_and(|key| {
        local_refs(bounded, adt_names)
            .iter()
            .any(|r| scc.contains(r, &key))
    })
}

/// Does the strip remove `bounded: tb`, a bound of `receiver` (`Self` resolved)? It removes a
/// cyclic bound unless the bound is more general than the member's impls (`outruns_headers`).
pub(crate) fn is_stripped_bound(
    receiver: &ItemImpl,
    bounded: &Type,
    tb: &TraitBound,
    scc: &Scc,
    model: &Model,
    adt_names: &HashSet<String>,
) -> bool {
    is_cyclic_bound(bounded, tb, scc, adt_names) && !outruns_headers(receiver, bounded, tb, model)
}

/// Is `bounded: tb`, a bound of `receiver` on a member (`Self` resolved), more general than every
/// impl of the member that could prove it?
///
/// The natural impl of `A` proves `A: Tr<V>` only where an impl header of `A` covers it, and
/// `impl<T> Tr<Vec<T>> for A` covers `A: Tr<Vec<T>>` but not `A: Tr<V>` for every `V`. Such a bound
/// is kept as a premise: a body that needs it gets it from the `where` clause, and the impl holds
/// just where plain Rust would have it. The headers are matched both ways: the bound is kept when
/// no header covers it and it covers at least one header. When neither way matches (the matcher
/// cannot tell, say through a projection), the bound is stripped as before.
pub(crate) fn outruns_headers(
    receiver: &ItemImpl,
    bounded: &Type,
    tb: &TraitBound,
    model: &Model,
) -> bool {
    let (Some(head), Some(key), Some(seg)) = (
        crate::names::local_type_head_ident(strip_parens(bounded)),
        trait_key(&tb.path),
        tb.path.segments.last(),
    ) else {
        return false;
    };
    if tb.lifetimes.is_some() {
        return false;
    }
    let receiver_params = Params::of(receiver);
    let mut covers_one = false;
    for ib in model
        .impls
        .iter()
        .filter(|ib| ib.self_ident == head && ib.trait_key == key)
    {
        let Some(header_seg) = ib
            .item
            .trait_
            .as_ref()
            .and_then(|(_, path, _)| path.segments.last())
        else {
            return false;
        };
        let header_params = Params::of(&ib.item);
        let mut forward = Matcher::new(&header_params, &receiver_params, Reading::Premises);
        if forward.ty(&ib.item.self_ty, bounded)
            && forward.args(&header_seg.arguments, &seg.arguments)
        {
            return false;
        }
        let mut backward = Matcher::new(&receiver_params, &header_params, Reading::Premises);
        covers_one |= backward.ty(bounded, &ib.item.self_ty)
            && backward.args(&seg.arguments, &header_seg.arguments);
    }
    covers_one
}

/// Replace, in each impl of a cycle, a cyclic bound on a wrapper the module implements with what
/// that impl demands of the wrapper's arguments. Returns whether any impl changed.
///
/// `Pair<Item, Sep>: Tr<A>` with `impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P>` in the module
/// becomes `Item: Tr<A>` and `Sep: Tr<A>`. The first is a bound on a member, which the strip
/// handles like one written by hand. The second is a premise. Without it the body could not prove
/// `Pair<Item, Sep>: Tr<A>` for every `A`, once the wrapped bound is gone. A demand on another
/// wrapper the module implements is replaced in turn (`&'r Item` through `impl<X: Tr<A>> Tr<A>
/// for &X`), up to `WRAPPER_DEPTH` wrappers deep.
///
/// A demand that is no cycle edge but names a member is left out, as the whole wrapped bound was
/// before (`Stmt: Clone`, or `crate::m::Item: Tr<A>` spelled by path). So is one that names a type
/// alias or a `use .. as` rename of the module, which might stand for a member. Kept, such a
/// premise would be shared to the other members, and a member whose natural impl demands itself
/// overflows (E0275). The body still proves it through the member's impls.
///
/// A demand on a part whose impl of the trait is not in sight is left out too
/// (`Unfold::premise_in_sight`): `crate::other::Sep: Tr` with `impl Tr for other::Sep where
/// m::Item: m::Tr` outside the module would overflow the same way. The body proves it through
/// that impl, as it did when the strip dropped the whole bound. Write it by hand if the impl
/// holds only for some arguments (`Sep: Tr<A>` with only `impl Tr<u8> for Sep` outside).
///
/// A bound that names no member under its own trait is replaced too when what it demands,
/// followed through the module's impls, reaches the cycle (`Unfold::unfold_reaching`). With
/// `impl<T, X: Other<T>, Y> Size<T> for (X, Y)`, `(Term, Leaf): Size<T>` names no member under
/// `Size`, but demands `Term: Other<T>`, and `(Term, Other)` is in the cycle. Kept, the bound
/// would be shared with `Term` as a premise, and `Term`'s natural impl would demand itself
/// (E0275). `decycle_traits` are the module's `#[decycle]` traits, as `EdgeWalk` reads them.
///
/// A bound is left as it is when the module's impl of the wrapper is not in sight (`Box<Item>`,
/// an impl outside the module), or when it demands something that cannot be said in the
/// receiving impl's terms. The strip then removes it and checks that the wrapper forwards the
/// trait (`emit_forwarding_assertion`).
pub(crate) fn unfold_wrapped_bounds(
    items: &mut [Item],
    sccs: &[Scc],
    model: &Model,
    decycle_traits: &HashSet<String>,
) -> bool {
    let adt_names: HashSet<String> = model.adts.keys().cloned().collect();
    let hidden = hidden_type_names(items);
    let reach = TraitReach::new(model, decycle_traits);
    let opaque = model.traits_with_cyclic_supertraits(decycle_traits);
    let followed: HashSet<String> = decycle_traits.difference(&opaque).cloned().collect();
    let nodes: HashSet<Pair> = model
        .impls
        .iter()
        .map(|ib| (ib.self_ident.to_string(), ib.trait_key.clone()))
        .collect();
    let mut changed = false;
    for scc in sccs {
        let members = scc.types();
        let mut guarded = members.clone();
        guarded.extend(hidden.iter().cloned());
        let known = Known::default();
        for item in items.iter_mut() {
            let Item::Impl(im) = item else {
                continue;
            };
            let in_scc = impl_trait_key(im)
                .zip(impl_self_ident(im))
                .is_some_and(|(key, ty)| scc.contains(&ty.to_string(), &key));
            if !in_scc {
                continue;
            }
            let cx = Unfold {
                model,
                receiver: im,
                params: crate::premise_flow::impl_param_idents(im),
                scc,
                members: &members,
                guarded: &guarded,
                adt_names: &adt_names,
                followed: &followed,
                nodes: &nodes,
                reach: &reach,
                known: &known,
                generics: im.generics.params.to_token_stream().to_string(),
                checking: RefCell::new(HashSet::new()),
            };
            if let Some((predicates, demands)) = cx.rewrite() {
                let mut wc_predicates = Punctuated::new();
                for pred in predicates {
                    if !(demands.contains(&spelling(&pred)) && join_inline(&mut im.generics, &pred))
                    {
                        wc_predicates.push(pred);
                    }
                }
                if wc_predicates.is_empty() {
                    im.generics.where_clause = None;
                } else if let Some(wc) = &mut im.generics.where_clause {
                    wc.predicates = wc_predicates;
                }
                changed = true;
            }
        }
    }
    changed
}

/// The names of the module's type aliases and `use .. as` renames. The engine does not see
/// through them, so any of them might stand for a member.
fn hidden_type_names(items: &[Item]) -> HashSet<String> {
    let mut out = HashSet::new();
    for item in items {
        match item {
            Item::Type(t) => {
                out.insert(t.ident.to_string());
            }
            Item::Use(u) => {
                for leaf in crate::names::use_leaves(&u.tree) {
                    if let crate::names::UseLeaf::Rename { local, .. } = leaf {
                        if local != "_" {
                            out.insert(local.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// What `unfold_wrapped_bounds` reads one impl against.
struct Unfold<'a> {
    model: &'a Model,
    receiver: &'a ItemImpl,
    /// The receiver's parameter names.
    params: HashSet<String>,
    scc: &'a Scc,
    members: &'a HashSet<String>,
    /// The members, the module's type aliases and its `use .. as` renames.
    guarded: &'a HashSet<String>,
    adt_names: &'a HashSet<String>,
    /// The traits whose bounds are read through the module's impls when no member is inside them
    /// under that trait (`unfold_reaching`).
    followed: &'a HashSet<String>,
    /// The `(type, trait)` pairs the module implements: the nodes of the cycle's graph.
    nodes: &'a HashSet<Pair>,
    reach: &'a TraitReach<'a>,
    known: &'a Known,
    /// The receiver's generic parameters, spelled. The answers depend on the receiver only
    /// through them, so the impls of a cycle with the same parameters share `known`.
    generics: String,
    /// The demands `premise_in_sight` is reading.
    checking: RefCell<HashSet<String>>,
}

/// What `Unfold` has read already in one cycle, by the receiver's parameters and the spelling of
/// a bound. A bound on nested wrappers that each ask several traits of their parts reaches the
/// same part under the same trait along many ways, and the members of a cycle often read the
/// same wrappers: without this, the walk is exponential in the depth.
#[derive(Default)]
struct Known {
    /// `unfold`'s answers, also by depth.
    unfolded: RefCell<HashMap<ReadKey, Option<Unfolded>>>,
    /// `premise_in_sight`'s answers.
    in_sight: RefCell<HashMap<(String, String), bool>>,
}

impl Unfold<'_> {
    /// The receiver's `where` clause with each cyclic bound on a wrapper the module implements
    /// replaced, and the spellings of the demands put in. `None` if nothing is replaced.
    fn rewrite(&self) -> Option<(Vec<WherePredicate>, HashSet<String>)> {
        let wc = self.receiver.generics.where_clause.as_ref()?;
        // What the impl states already, one bound each, so a demand is not stated twice.
        let mut have: HashSet<String> = HashSet::new();
        for tp in self.receiver.generics.type_params() {
            for b in &tp.bounds {
                have.insert(spelling(&quote!(#{&tp.ident}: #b)));
            }
        }
        for pred in &wc.predicates {
            have.extend(singles(pred).iter().map(spelling));
        }
        let mut out = Vec::new();
        let mut added = HashSet::new();
        let mut replaced = false;
        for pred in &wc.predicates {
            let WherePredicate::Type(pt) = pred else {
                out.push(pred.clone());
                continue;
            };
            let bounded = subst_self(&pt.bounded_ty, &self.receiver.self_ty);
            let mut kept = Punctuated::new();
            let mut demands = Vec::new();
            for b in &pt.bounds {
                if let syn::TypeParamBound::Trait(tb) = b {
                    let mut one = pt.clone();
                    one.bounded_ty = bounded.clone();
                    one.bounds = std::iter::once(b.clone()).collect();
                    let unfolded = if is_cyclic_bound(&bounded, tb, self.scc, self.adt_names) {
                        (!is_member_path(&bounded, self.members))
                            .then(|| self.unfold(&one, tb, 0))
                            .flatten()
                            .map(|u| u.list)
                    } else {
                        self.unfold_reaching(&one, tb, 0)
                    };
                    if let Some(d) = unfolded {
                        demands.extend(d);
                        replaced = true;
                        continue;
                    }
                }
                kept.push(b.clone());
            }
            if !kept.is_empty() {
                let mut rest = pt.clone();
                rest.bounds = kept;
                out.push(WherePredicate::Type(rest));
            }
            for q in demands {
                let q = WherePredicate::Type(q);
                if have.insert(spelling(&q)) {
                    added.insert(spelling(&q));
                    out.push(q);
                }
            }
        }
        replaced.then_some((out, added))
    }

    /// What the module's impl of the wrapper in `pt` (one bound, `tb`) demands, each demand on a
    /// wrapper around a member, or one that reaches the cycle (`unfold_reaching`), replaced in
    /// turn, without repeats. `None` if that impl is not in sight.
    fn unfold(&self, pt: &PredicateType, tb: &TraitBound, depth: usize) -> Option<Unfolded> {
        let key = (self.generics.clone(), spelling(pt), depth);
        if let Some(known) = self.known.unfolded.borrow().get(&key) {
            return known.clone();
        }
        let out = self.unfold_once(pt, tb, depth);
        self.known.unfolded.borrow_mut().insert(key, out.clone());
        out
    }

    fn unfold_once(&self, pt: &PredicateType, tb: &TraitBound, depth: usize) -> Option<Unfolded> {
        let demands = self.model.all_wrapper_demands(self.receiver, pt, tb)?;
        let mut out = Demands::default();
        for q in demands {
            let Some(TypeParamBound::Trait(qb)) = q.bounds.first() else {
                continue;
            };
            if is_cyclic_bound(&q.bounded_ty, qb, self.scc, self.adt_names) {
                if !is_member_path(&q.bounded_ty, self.members) && depth + 1 < WRAPPER_DEPTH {
                    if let Some(inner) = self.unfold(&q, qb, depth + 1) {
                        out.reaches |= inner.reaches;
                        out.extend(inner.list);
                        continue;
                    }
                }
                out.reaches = true;
                out.push(q);
            } else if let Some(inner) = (depth + 1 < WRAPPER_DEPTH)
                .then(|| self.unfold_reaching(&q, qb, depth + 1))
                .flatten()
            {
                out.reaches = true;
                out.extend(inner);
            } else if self.names_guarded(&q) {
                // Left out. A member under a trait that may lead to the cycle's (`TrAlias`, or
                // the trait spelled by path) reaches the cycle, as `EdgeWalk` reads it.
                out.reaches |=
                    self.names_in(&q, self.members) && self.reach.of(&qb.path) != Reach::Closed;
            } else if self.premise_in_sight(&q, qb) {
                out.push(q);
            }
        }
        Some(Unfolded {
            list: out.list,
            reaches: out.reaches,
        })
    }

    /// May `q`, a demand on a part outside the cycle, be a premise of the receiver, and so of the
    /// impls that reach it? Only if proving it cannot lead back into the cycle.
    ///
    /// - A demand on a parameter of the receiver, or on a projection through one, is the caller's
    ///   to prove, as it was through the wrapped bound.
    /// - Under a standard trait that cannot lead to a `#[decycle]` trait (`TraitReach`,
    ///   `Sep: Clone`), it may be.
    /// - Under a `#[decycle]` trait, or another trait of the module that cannot lead to one, the
    ///   module must implement it for the part, and what that impl demands must not name a member
    ///   and must be in sight in turn. An impl outside the module may demand a member
    ///   (`impl Tr for other::Sep where m::Item: m::Tr`): shared with `Item`, the premise would
    ///   make `Item`'s natural impl demand itself.
    fn premise_in_sight(&self, q: &PredicateType, qb: &TraitBound) -> bool {
        let key = spelling(q);
        let known_key = (self.generics.clone(), key.clone());
        if let Some(known) = self.known.in_sight.borrow().get(&known_key) {
            return *known;
        }
        if self.checking.borrow().len() >= WRAPPER_DEPTH {
            return false;
        }
        if !self.checking.borrow_mut().insert(key.clone()) {
            // Parts outside the cycle whose impls demand each other.
            return true;
        }
        let answer = self.premise_in_sight_once(q, qb);
        let mut checking = self.checking.borrow_mut();
        checking.remove(&key);
        // A `true` read while another demand was open may rest on that one.
        if !answer || checking.is_empty() {
            self.known.in_sight.borrow_mut().insert(known_key, answer);
        }
        answer
    }

    fn premise_in_sight_once(&self, q: &PredicateType, qb: &TraitBound) -> bool {
        if self.is_callers(&q.bounded_ty) {
            return true;
        }
        let key = match self.reach.of(&qb.path) {
            Reach::Routed(key) => key,
            Reach::Closed => match self.reach.module_trait(&qb.path) {
                Some(name) => name,
                None => return true,
            },
            Reach::Leads(_) | Reach::Unknown => return false,
        };
        let qb = crate::structural::bare_trait_bound(qb);
        let mut bare = q.clone();
        bare.bounds = std::iter::once(TypeParamBound::Trait(qb.clone())).collect();
        if let Some(demands) = self.model.all_wrapper_demands(self.receiver, &bare, &qb) {
            return demands.iter().all(|d| self.part_in_sight(d));
        }
        // An impl narrower than the demand (`impl Tr<u8> for Sep` for `Sep: Tr<A>`): what it
        // demands of its own parameters is for the caller to prove.
        let receiver_params = Params::of(self.receiver);
        let mut found = false;
        for w in &self.model.module_impls {
            let Some(header) = w
                .trait_
                .as_ref()
                .and_then(|(_, path, _)| path.segments.last())
                .filter(|seg| seg.ident == key)
            else {
                continue;
            };
            let header_params = Params::of(w);
            let mut backward = Matcher::new(&receiver_params, &header_params, Reading::Premises);
            let covered = qb.path.segments.last().is_some_and(|seg| {
                backward.ty(&bare.bounded_ty, &w.self_ty)
                    && backward.args(&seg.arguments, &header.arguments)
            });
            if !covered {
                continue;
            }
            found = true;
            for d in impl_trait_demands(w) {
                let names = Names::of_predicate(&WherePredicate::Type(d.clone()));
                if !header_params.mentioned_by(&names) && !self.part_in_sight(&d) {
                    return false;
                }
            }
        }
        found
    }

    /// `premise_in_sight` for what the impl of a part demands: not a member, by any name.
    fn part_in_sight(&self, d: &PredicateType) -> bool {
        let Some(TypeParamBound::Trait(db)) = d.bounds.first() else {
            return true;
        };
        !is_cyclic_bound(&d.bounded_ty, db, self.scc, self.adt_names)
            && !self.names_guarded(d)
            && self.premise_in_sight(d, db)
    }

    /// Is `ty` the caller's to choose: a parameter of the receiver, or a projection through one
    /// (`H::Open`, `<H as Delims>::Open`)?
    fn is_callers(&self, ty: &Type) -> bool {
        match strip_parens(ty) {
            Type::Path(TypePath { qself: Some(q), .. }) => self.is_callers(&q.ty),
            Type::Path(TypePath { qself: None, path }) => path
                .segments
                .first()
                .is_some_and(|s| self.params.contains(&s.ident.to_string())),
            _ => false,
        }
    }

    /// `unfold` for a bound that names no member under its own trait, when what it demands
    /// reaches the cycle: some demand, unfolded in turn, is a bound on a member under the
    /// member's trait. `(Term, Leaf): Size<T>` through `impl<T, X: Other<T>, Y> Size<T> for
    /// (X, Y)` gives `Term: Other<T>`, and so does `(Tag<Term>, Leaf): Size<T>` when `Tag`'s impl
    /// of the pair's demand asks `X: Other<T>`. `None` otherwise.
    ///
    /// The bound is read as `EdgeWalk` reads it: only under a `#[decycle]` trait without a
    /// `#[decycle]` supertrait, and only on a type with a local type inside. A local type with no
    /// other local type inside (`Leaf: Other<T>`) is left to the graph when the module implements
    /// the trait for it: that pair is a node outside the cycle, so what it demands does not lead
    /// back.
    fn unfold_reaching(
        &self,
        pt: &PredicateType,
        tb: &TraitBound,
        depth: usize,
    ) -> Option<Vec<PredicateType>> {
        // The impl's own bound is read under a bare trait only: a path is the opt-out. A demand
        // spelled by path is read as the `#[decycle]` trait it names, as `EdgeWalk` reads it.
        let key = match self.reach.of(&tb.path) {
            Reach::Routed(key) if depth > 0 || trait_key(&tb.path).is_some() => key,
            _ => return None,
        };
        if !self.followed.contains(&key) {
            return None;
        }
        let tb = &crate::structural::bare_trait_bound(tb);
        let mut pt = pt.clone();
        pt.bounds = std::iter::once(TypeParamBound::Trait(tb.clone())).collect();
        let pt = &pt;
        let refs = local_refs(&pt.bounded_ty, self.adt_names);
        let head = crate::names::local_type_head_ident(strip_parens(&pt.bounded_ty));
        let node = match refs.as_slice() {
            [only] => {
                head.is_some_and(|head| head == *only) && self.nodes.contains(&(only.clone(), key))
            }
            _ => false,
        };
        if refs.is_empty() || node {
            return None;
        }
        let out = self.unfold(pt, tb, depth)?;
        out.reaches.then_some(out.list)
    }

    /// Does `q` name a member, a type alias or a `use .. as` rename, by the last segment of a path?
    /// A projection's associated type (`<H as Delims>::Item`, `H::Item`) is not a name of its own.
    fn names_guarded(&self, q: &PredicateType) -> bool {
        self.names_in(q, self.guarded)
    }

    /// `names_guarded` against `guarded`.
    fn names_in(&self, q: &PredicateType, guarded: &HashSet<String>) -> bool {
        struct Find<'a> {
            guarded: &'a HashSet<String>,
            params: &'a HashSet<String>,
            found: bool,
        }
        impl Visit<'_> for Find<'_> {
            fn visit_type_path(&mut self, tp: &TypePath) {
                let segments = &tp.path.segments;
                match &tp.qself {
                    Some(q) => self.visit_type(&q.ty),
                    None => {
                        let projection = segments.len() > 1
                            && self.params.contains(&segments[0].ident.to_string());
                        self.found |= !projection
                            && segments
                                .last()
                                .is_some_and(|s| self.guarded.contains(&s.ident.to_string()));
                    }
                }
                for seg in segments {
                    self.visit_path_arguments(&seg.arguments);
                }
            }
        }
        let mut find = Find {
            guarded,
            params: &self.params,
            found: false,
        };
        find.visit_predicate_type(q);
        find.found
    }
}

/// What `Unfold::unfold` gives: the demands, and whether they reach the cycle.
#[derive(Clone)]
struct Unfolded {
    list: Vec<PredicateType>,
    /// Whether a demand is a bound on a member under its trait of the cycle, or names a member
    /// under a trait that may lead to one (`Reach`) and was left out.
    reaches: bool,
}

/// Demands in the order they come, without repeats.
#[derive(Default)]
struct Demands {
    list: Vec<PredicateType>,
    seen: HashSet<String>,
    reaches: bool,
}

impl Demands {
    fn push(&mut self, q: PredicateType) {
        if self.seen.insert(spelling(&q)) {
            self.list.push(q);
        }
    }

    fn extend(&mut self, qs: impl IntoIterator<Item = PredicateType>) {
        for q in qs {
            self.push(q);
        }
    }
}

/// The trait bounds of `im`, inline and in its `where` clause, one per predicate, `Self` resolved
/// to the self type. `?Sized` is left out.
fn impl_trait_demands(im: &ItemImpl) -> Vec<PredicateType> {
    let mut out = Vec::new();
    let mut add = |bounded: Type, lifetimes: Option<syn::BoundLifetimes>, b: &TypeParamBound| {
        let plain = |tb: &TraitBound| matches!(tb.modifier, syn::TraitBoundModifier::None);
        if matches!(b, TypeParamBound::Trait(tb) if plain(tb)) {
            out.push(PredicateType {
                lifetimes,
                bounded_ty: bounded,
                colon_token: Default::default(),
                bounds: std::iter::once(b.clone()).collect(),
            });
        }
    };
    for tp in im.generics.type_params() {
        let ident = &tp.ident;
        for b in &tp.bounds {
            add(parse_quote!(#ident), None, b);
        }
    }
    for pt in crate::names::type_predicates(&im.generics) {
        let bounded = subst_self(&pt.bounded_ty, &im.self_ty);
        for b in &pt.bounds {
            add(bounded.clone(), pt.lifetimes.clone(), b);
        }
    }
    out
}

/// Add `pred` to the inline bounds of the type parameter it bounds, if that parameter has inline
/// bounds, as premise sharing does: a parameter bounded in both places trips
/// `clippy::multiple_bound_locations`. Returns whether it was added.
fn join_inline(generics: &mut syn::Generics, pred: &WherePredicate) -> bool {
    let WherePredicate::Type(pt) = pred else {
        return false;
    };
    let Type::Path(TypePath { qself: None, path }) = &pt.bounded_ty else {
        return false;
    };
    let Some(ident) = path.get_ident().filter(|_| pt.lifetimes.is_none()) else {
        return false;
    };
    generics.type_params_mut().any(|tp| {
        let join = tp.ident == *ident && !tp.bounds.is_empty();
        if join {
            tp.bounds.extend(pt.bounds.iter().cloned());
        }
        join
    })
}

/// `pred` as one predicate per trait bound. Other predicates are returned whole.
fn singles(pred: &WherePredicate) -> Vec<WherePredicate> {
    match pred {
        WherePredicate::Type(pt) if pt.bounds.len() > 1 => pt
            .bounds
            .iter()
            .map(|b| {
                let mut one = pt.clone();
                one.bounds = std::iter::once(b.clone()).collect();
                WherePredicate::Type(one)
            })
            .collect(),
        other => vec![other.clone()],
    }
}
