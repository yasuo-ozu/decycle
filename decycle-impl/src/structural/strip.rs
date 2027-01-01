//! Which bounds of a cycle's impls the strip removes.
//!
//! A cyclic bound names a cycle member under the cycle's trait (`Item: Tr<A>`). The strip removes
//! it from the generated impls, and the member's natural impl proves it instead. A bound more
//! general than the member's impls (`A: Tr<V>` with only `impl<T> Tr<Vec<T>> for A`) needs more
//! care. The natural impl proves it only for some `V`, so the strip keeps it as a premise
//! (`outruns_headers`). It is still an edge of the cycle graph.

use super::*;
use crate::names::strip_parens;
use crate::unify::{Matcher, Params, Reading};
use syn::TraitBound;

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
