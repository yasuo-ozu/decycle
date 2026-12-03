//! Peel container wrappers off a cyclic where-bound so the ranked engine has a head it can descend.
//!
//! The ranked engine rewrites a cyclic bound `X: Tr` to `X: TrRanked<Rank>`, which resolves only when
//! `X`'s **head** type has a ranked impl in this module. A bound written on a wrapped type —
//! `Vec<Box<Stmt<S>>>: Tr`, the natural shape when the obligation is generated from a struct field —
//! has head `Vec`, which has no ranked impl, so the rewrite produces nothing rustc can solve.
//!
//! The information needed to fix it is already present, though: the cycle member is right there
//! inside the type arguments. `Vec<Box<Stmt<S>>>: Tr` and `Stmt<S>: Tr` are the same obligation as far
//! as the cycle is concerned — the container's own impl supplies the rest — so this pass rewrites the
//! former into the latter. Only then is `validate_impl_where_bounds` able to insist that every
//! surviving cyclic bound has a rankable head, because by that point the ones that *could* be made
//! rankable already are.
//!
//! A peel re-targets the bound at the cycle members inside it and claims nothing about the rest of
//! the wrapper. In particular its other type arguments get no bound: which of them the wrapper's
//! impl constrains, and by what, is up to that impl, which decycle cannot see (it lives in `std`,
//! another crate, or wherever the user wrote it). `impl<X: Tr> Tr for (X, u8)` needs nothing of
//! `u8`, `impl<K, V: Tr> Tr for Map<K, V>` nothing of `K`, `impl<T> Tr for PhantomData<T>` nothing
//! at all — so `(B, u8): Tr` peels to `B: Tr` alone, never to `B: Tr` and `u8: Tr`. Reading the
//! other arguments as premises on the trait (a wrapper implements the trait when all its type
//! arguments do) rejected those wrappers, and narrowed
//! `impl<T> Tr for A<T> where (B, PhantomData<T>): Tr` to the `T`s with `PhantomData<T>: Tr`.
//!
//! Bounds that are not cyclic, and cyclic bounds that already name a rankable head (or target `Self`
//! or one of the impl's own type parameters), are left as written — but for the spelling of a cycle
//! member's head, which is made bare (`self::Term` → `Term`): the impls are re-emitted two modules
//! deeper, where only the bare spelling still names the member.

use std::collections::HashSet;
use syn::punctuated::Punctuated;
use syn::{Ident, ItemImpl, Token, TraitBound, Type, TypeParamBound, TypePath, WherePredicate};
use template_quote::quote;

/// Rewrite every peelable cyclic bound of `item_impl` in place.
pub(crate) fn peel_cyclic_bounds(
    item_impl: &mut ItemImpl,
    all_traits: &HashSet<Ident>,
    cycle_self_heads: &HashSet<Ident>,
    is_local_target: &dyn Fn(&Type) -> bool,
) {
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
        // Already fine: `Self` / an impl type-param (the engine handles those directly).
        if is_local_target(&pt.bounded_ty) {
            push(pred.clone(), &mut out);
            continue;
        }
        // Already fine too: a head that is itself a cycle member — recognised by the BARE (or
        // `self::`-qualified) spelling only, exactly like `cycle_types_within` below. Keying on the
        // last segment made `crate::other::Stmt` pass for the local member `Stmt`.
        if crate::names::local_type_head_ident(&pt.bounded_ty)
            .is_some_and(|h| cycle_self_heads.contains(&h))
        {
            // `self::Term` and `Term` are the same member; emit the bare spelling, as the peeled
            // targets below are. A `self::` path is depth-fragile, so `nesting` would otherwise
            // lift it to an alias, and `finalize` would no longer see the member's head. (Unless
            // the bare name is the impl's own type parameter, which then shadows the member.)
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
            // Nothing to peel to. Left as written so `validate_impl_where_bounds` can report it
            // against the bound the caller actually wrote.
            push(pred.clone(), &mut out);
            continue;
        }
        // The predicate's own `for<'a, …>` binder comes along: a peeled target can mention a bound
        // lifetime (`for<'a> Wrapper<Sub<'a>>: Tr` ⇒ `for<'a> Sub<'a>: Tr`), which would otherwise be
        // undeclared (E0261).
        let binder = &pt.lifetimes;
        // Each member is an edge. The rest of the wrapper gets no bound: see the module docs.
        for target in targets {
            push(syn::parse_quote!(#binder #target: #(#cyclic)+*), &mut out);
        }
        // An unrelated extra bound (`T: Tr + Clone`) stays on the ORIGINAL type — peeling it too
        // would silently move a constraint onto a different type.
        if !other.is_empty() {
            let bounded = &pt.bounded_ty;
            push(syn::parse_quote!(#binder #bounded: #(#other)+*), &mut out);
        }
    }
    where_clause.predicates = out;
}

/// Every cycle-member type appearing anywhere inside `ty`, outermost first (a member found twice is
/// listed twice; the peel's `push` keeps the first predicate).
///
/// A member is recognised only by a **bare** (or `self::`-qualified) ident — the same rule
/// [`crate::names::is_routed_bound`] applies to the trait side. A multi-segment path is an outer
/// type in its entirety, even when its last segment matches a member's name: `crate::other::Stmt`
/// is a different item from the local `Stmt`, and peeling it emitted rank-lowering obligations
/// against a foreign type, which surfaced as a per-rank wall of `TrRanked<((((..` errors (or the
/// "not a type the ranked engine can rank-lower" abort) instead of leaving the bound alone.
///
/// Recursion is unaffected: an outer path's generic arguments are still visited, so a genuine
/// member nested inside a foreign wrapper (`crate::other::Wrap<Stmt>`) is still found.
fn cycle_types_within(ty: &Type, cycle_self_heads: &HashSet<Ident>) -> Vec<Type> {
    bare_spelled(crate::names::bare_named_in(ty, &|i| {
        cycle_self_heads.contains(i)
    }))
    .collect()
}

/// The members found, in the canonical BARE spelling, exactly as the trait side is normalised
/// above: a peeled target is re-emitted two modules deeper, where a `self::`-qualified path would
/// resolve against the wrong module.
fn bare_spelled(found: Vec<&TypePath>) -> impl Iterator<Item = Type> + '_ {
    found.into_iter().map(|tp| {
        let mut tp = tp.clone();
        crate::names::strip_leading_self(&mut tp.path);
        Type::Path(tp)
    })
}
