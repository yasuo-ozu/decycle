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
//!   reaches every impl of the cycle that needs it.

use super::*;
use crate::names::strip_parens;
use crate::unify::{spelling, Matcher, Params, Reading};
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
/// A bound is left as it is when the module's impl of the wrapper is not in sight (`Box<Item>`,
/// an impl outside the module), or when it demands something that cannot be said in the
/// receiving impl's terms. The strip then removes it and checks that the wrapper forwards the
/// trait (`emit_forwarding_assertion`).
pub(crate) fn unfold_wrapped_bounds(items: &mut [Item], sccs: &[Scc], model: &Model) -> bool {
    let module_impls: Vec<&ItemImpl> = model.module_impls.iter().collect();
    let adt_names: HashSet<String> = model.adts.keys().cloned().collect();
    let hidden = hidden_type_names(items);
    let mut changed = false;
    for scc in sccs {
        let members = scc.types();
        let mut guarded = members.clone();
        guarded.extend(hidden.iter().cloned());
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
                receiver: im,
                params: crate::premise_flow::impl_param_idents(im),
                module_impls: &module_impls,
                scc,
                members: &members,
                guarded: &guarded,
                adt_names: &adt_names,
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
    receiver: &'a ItemImpl,
    /// The receiver's parameter names.
    params: HashSet<String>,
    module_impls: &'a [&'a ItemImpl],
    scc: &'a Scc,
    members: &'a HashSet<String>,
    /// The members, the module's type aliases and its `use .. as` renames.
    guarded: &'a HashSet<String>,
    adt_names: &'a HashSet<String>,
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
                    if is_cyclic_bound(&bounded, tb, self.scc, self.adt_names)
                        && !is_member_path(&bounded, self.members)
                    {
                        let mut one = pt.clone();
                        one.bounded_ty = bounded.clone();
                        one.bounds = std::iter::once(b.clone()).collect();
                        if let Some(d) = self.unfold(&one, tb, 0) {
                            demands.extend(d);
                            replaced = true;
                            continue;
                        }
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
    /// wrapper replaced in turn. `None` if that impl is not in sight.
    fn unfold(
        &self,
        pt: &PredicateType,
        tb: &TraitBound,
        depth: usize,
    ) -> Option<Vec<PredicateType>> {
        let demands =
            crate::premise_flow::all_wrapper_demands(self.receiver, pt, tb, self.module_impls)?;
        let mut out = Vec::new();
        for q in demands {
            let Some(TypeParamBound::Trait(qb)) = q.bounds.first() else {
                continue;
            };
            if is_cyclic_bound(&q.bounded_ty, qb, self.scc, self.adt_names) {
                if !is_member_path(&q.bounded_ty, self.members) && depth + 1 < WRAPPER_DEPTH {
                    if let Some(inner) = self.unfold(&q, qb, depth + 1) {
                        out.extend(inner);
                        continue;
                    }
                }
                out.push(q);
            } else if !self.names_guarded(&q) {
                out.push(q);
            }
        }
        Some(out)
    }

    /// Does `q` name a member, a type alias or a `use .. as` rename, by the last segment of a path?
    /// A projection's associated type (`<H as Delims>::Item`, `H::Item`) is not a name of its own.
    fn names_guarded(&self, q: &PredicateType) -> bool {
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
            guarded: self.guarded,
            params: &self.params,
            found: false,
        };
        find.visit_predicate_type(q);
        find.found
    }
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
