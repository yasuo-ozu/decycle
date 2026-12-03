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
        // Already fine: `Self` or an impl type parameter.
        if is_local_target(&pt.bounded_ty) {
            push(pred.clone(), &mut out);
            continue;
        }
        // Already fine: a head that is a cycle member, by its bare or `self::` spelling only.
        if crate::names::local_type_head_ident(&pt.bounded_ty)
            .is_some_and(|h| cycle_self_heads.contains(&h))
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
        // Each member is an edge. The rest of the wrapper gets no bound.
        for target in targets {
            push(syn::parse_quote!(#binder #target: #(#cyclic)+*), &mut out);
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
