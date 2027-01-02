//! Share the premises of a cycle's impls between them, for both engines (`share_premises`).
//!
//! Generated code reaches each impl a cyclic bound names through the public trait, and that impl
//! demands its own premises. Plain Rust proves them through the cyclic bound. The engines strip
//! (structural) or rank (ranked) that bound, so the impl must state the premises itself. The
//! engine says which impls form a cycle and which bounds are its edges (`is_edge`). Two passes:
//!
//! - **By name** (`share_side_predicates_scoped`): the impls of one trait take the union of each
//!   other's real predicates. A cycle's own edges are never shared: the engine ranks or strips
//!   them. An impl only inherits from its `sources`. An impl that shares no obligation path (a
//!   standalone impl, or a member of another cycle) gets nothing, so it gains no premise that
//!   would reject valid code. Two impls may use one name for different things, so a premise is
//!   copied only along bounds that map each parameter it names to itself (`SameNames`). This pass
//!   keeps what the other cannot say, such as a projection for the ranked engine.
//! - **Along the bounds** (`mapped_premises`): by name cannot reach an impl of another trait
//!   (`Expr: Eval` needing `Term: Size`), nor map a parameter named differently on each side. An
//!   impl `J` is reached by the bound `X: Tr<..>` of an impl `I` when `J`'s header matches the
//!   bound, with `J`'s parameters as the variables. The match is the mapping: `impl<U> Size<U> for
//!   Term` against `Term: Size<T>` maps `U` to `T`. `J`'s premises, mapped, become premises of
//!   `I`, and flow on transitively.
//!
//! This adds nothing an impl does not already require: proving `X: Tr<..>` selects `J` (by
//! coherence no other impl applies), and `J` demands those premises. A wrapped bound
//! (`Box<Term>: Size<T>`) reaches a member through the wrapper's impl. When that impl is in the
//! module, the structural engine follows only what it demands (`wrapper_demands`), so an impl that
//! needs nothing of its argument passes on nothing. In the ranked engine such a wrapper is itself a
//! member, reached by its bound. Its bounds on its own parameters name no particular impl, so the
//! engine adds them as further edges in the reaching impl's terms (`parameter_demands`):
//! `Keep<Term>: Size<T>` also reaches `Term`. A wrapper whose impl is outside the module is taken
//! to need every member inside it. A lifetime the bound binds (`for<'a> Term<'a>: Size<T>`) is
//! bound on the premise too.
//!
//! A premise that cannot be said in `I`'s terms is skipped, never copied as written: a parameter
//! of `J` the match leaves open, a name `I` shadows with a parameter, a projection `T::Out` whose
//! `T` maps to anything but a type parameter of `I`, a macro, or a `Self` that is not the whole
//! type. If `I` needed it, rustc reports the unproven bound at the user's cyclic bound. Each bound
//! is one premise (`T: Clone + 'u` is two), and inline parameter bounds count too. The ranked
//! engine takes fewer (`Respell::TypeParams`).
//!
//! A premise travels along at most `2n + 2` bounds (`n` impls): every simple path, plus the extra
//! laps a cycle needs when its mapping permutes parameters. The limit only matters for a growing
//! cycle (`Term: Size<Vec<T>>` back to `Expr: Eval<Vec<T>>`), which no engine can monomorphise.

use std::collections::{HashMap, HashSet, VecDeque};
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::visit_mut::VisitMut;
use syn::{
    BoundLifetimes, GenericArgument, GenericParam, ItemImpl, Lifetime, LifetimeParam, Path,
    PathArguments, PredicateLifetime, PredicateType, TraitBound, TraitBoundModifier, Type,
    TypeParamBound, TypePath, WherePredicate,
};
use template_quote::quote;

use crate::names::{bare_ident, local_type_head_ident, strip_parens};
use crate::unify::{parenthesize, spelling, Apply, Matcher, Names, Params, Reading, Subst, Value};

/// One cyclic bound of an impl: the bound `trait_path` on `target`, a cycle member's type. A
/// wrapped bound (`Box<Term<S>>: Size<T>`) is followed to the member inside it (`Term<S>`).
pub(crate) struct CycleEdge {
    /// The member's type as the bound spells it, with `Self` resolved.
    pub target: Type,
    /// The bound's trait, with its arguments (`Size<T>`).
    pub trait_path: Path,
    /// The lifetimes bound by the predicate (`for<'x> Term<'x>: ..`) or the bound
    /// (`Term: for<'x> ..`).
    pub binder: Vec<Lifetime>,
    /// Indices of the impls of the bound's trait for the member's type. Each one whose header
    /// matches the bound is reached.
    pub candidates: Vec<usize>,
}

impl CycleEdge {
    /// The edge of bound `tb` in predicate `pt` to `target` (`Self` resolved). The candidates are
    /// the `impls` of the bound's trait for the target's head, compared by bare name.
    pub(crate) fn new(
        target: Type,
        pt: &PredicateType,
        tb: &TraitBound,
        impls: &[&ItemImpl],
    ) -> Self {
        let trait_ident = bare_ident(&tb.path);
        let head = local_type_head_ident(&target);
        let candidates = impls
            .iter()
            .enumerate()
            .filter(|(_, j)| {
                trait_ident.is_some()
                    && j.trait_.as_ref().and_then(|(_, path, _)| bare_ident(path)) == trait_ident
                    && head.is_some()
                    && local_type_head_ident(&j.self_ty) == head
            })
            .map(|(k, _)| k)
            .collect();
        let binder = binder_lifetimes(pt.lifetimes.as_ref())
            .chain(binder_lifetimes(tb.lifetimes.as_ref()))
            .collect();
        CycleEdge {
            target,
            trait_path: tb.path.clone(),
            binder,
            candidates,
        }
    }
}

/// The lifetimes a `for<..>` binds.
fn binder_lifetimes(binder: Option<&BoundLifetimes>) -> impl Iterator<Item = Lifetime> + '_ {
    binder
        .into_iter()
        .flat_map(|b| &b.lifetimes)
        .filter_map(|p| match p {
            GenericParam::Lifetime(l) => Some(l.lifetime.clone()),
            _ => None,
        })
}

/// How the impl receiving a premise may spell it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Respell {
    /// Any spelling that means the same in its terms: lifetimes renamed, a binder renamed or
    /// added, `Self` spelled as the reached self type. Used by the structural engine.
    Any,
    /// Only as the ranked engine's re-entry registration check (`reachable_side_bounds_ok`) spells
    /// it. That check substitutes type parameters only (`Reading::Registration`) and compares by
    /// spelling, up to the names a `for<..>` binds, with `Self` read as the impl's self type. A
    /// premise it spells differently is not recognised, and the registration fails. So a premise
    /// with a trait bound is shared only when both spellings agree under any substitution: no
    /// lifetime but `'static` and those the premise's own `for<..>` binds, no const parameter, no
    /// projection on a parameter (`T::Out`), and no parameter in `Fn(..)` sugar, an
    /// associated-item constraint or a const argument. A premise with lifetime bounds only
    /// (`T: 'a`) is never compared, so it is shared.
    TypeParams,
}

/// Share the premises of `impls` in place, by both passes. Returns whether any impl changed.
///
/// `edges[i]` are the cyclic bounds of `impls[i]`. `is_edge` tells a cyclic bound from a premise.
/// Each `by_name` group holds the indices of one trait's impls (ascending) and each one's
/// `sources`. The premises along the bounds are computed on the impls as written, and added after
/// the by-name pass.
pub(crate) fn share_premises(
    impls: &mut [&mut ItemImpl],
    edges: &[Vec<CycleEdge>],
    is_edge: &dyn Fn(&ItemImpl, &WherePredicate) -> bool,
    respell: Respell,
    by_name: &[(Vec<usize>, Vec<Vec<usize>>)],
) -> bool {
    let (along_bounds, same_names) = {
        let written: Vec<&ItemImpl> = impls.iter().map(|im| &**im).collect();
        (
            mapped_premises(&written, edges, is_edge, respell),
            SameNames::new(&written, edges),
        )
    };
    let mut changed = false;
    for (members, sources) in by_name {
        let mut group: Vec<&mut ItemImpl> = impls
            .iter_mut()
            .enumerate()
            .filter(|(k, _)| members.contains(k))
            .map(|(_, im)| &mut **im)
            .collect();
        let carries =
            |i: usize, j: usize, p: &WherePredicate| same_names.carries(members[i], members[j], p);
        changed |= share_side_predicates_scoped(&mut group, is_edge, sources, &carries);
    }
    for (im, add) in impls.iter_mut().zip(along_bounds) {
        changed |= add_premises(im, add);
    }
    changed
}

/// The premises each impl receives along `edges`, in its own terms, minus those it already
/// states. A premise that would read as a cyclic bound in the receiving impl is not shared.
fn mapped_premises(
    impls: &[&ItemImpl],
    edges: &[Vec<CycleEdge>],
    is_edge: &dyn Fn(&ItemImpl, &WherePredicate) -> bool,
    respell: Respell,
) -> Vec<Vec<WherePredicate>> {
    debug_assert_eq!(impls.len(), edges.len());
    let params: Vec<Params> = impls.iter().map(|im| Params::of(im)).collect();
    // `reached_by[j]`: the impls whose bounds reach `impls[j]`, with the mapping and the binder.
    let mut reached_by: Vec<Vec<(usize, Subst, &[Lifetime])>> = vec![Vec::new(); impls.len()];
    for (i, im_edges) in edges.iter().enumerate() {
        for edge in im_edges {
            for &j in &edge.candidates {
                if let Some(subst) = match_header(impls[j], &params[j], edge, &params[i]) {
                    reached_by[j].push((i, subst, &edge.binder));
                }
            }
        }
    }
    let mut need: Vec<Premises> = impls
        .iter()
        .map(|im| {
            let mut own = Premises::default();
            for p in own_premises(im, is_edge) {
                own.insert(p);
            }
            own
        })
        .collect();
    let own_keys: Vec<HashSet<String>> = need.iter().map(|n| n.keys.clone()).collect();
    let max_hops = 2 * impls.len() + 2;
    let mut queue: VecDeque<(usize, WherePredicate, usize)> = VecDeque::new();
    for (j, own) in need.iter().enumerate() {
        for p in &own.list {
            queue.push_back((j, p.clone(), 0));
        }
    }
    while let Some((j, p, hops)) = queue.pop_front() {
        if hops >= max_hops {
            continue;
        }
        for (i, subst, binder) in &reached_by[j] {
            let Some(q) = translate(&p, &params[j], subst, binder, &params[*i]) else {
                continue;
            };
            if is_edge(impls[*i], &q)
                || (respell == Respell::TypeParams && !spelled_alike_by_ranked(&p, &q, &params[*i]))
            {
                continue;
            }
            if need[*i].insert(q.clone()) {
                queue.push_back((*i, q, hops + 1));
            }
        }
    }
    need.into_iter()
        .zip(own_keys)
        .map(|(n, own)| {
            n.list
                .into_iter()
                .filter(|p| !own.contains(&key(p)))
                .collect()
        })
        .collect()
}

/// Add `premises` to `im`, except those it already states. Returns whether anything was added.
/// A premise on a parameter with inline bounds joins them (`impl<T: Clone + Default>`): a
/// parameter bounded in both places trips `clippy::multiple_bound_locations` on the user's impl.
/// Anything else goes to the `where` clause.
fn add_premises(im: &mut ItemImpl, premises: Vec<WherePredicate>) -> bool {
    let mut have: HashSet<String> = inline_bound_predicates(im).iter().map(key).collect();
    for pred in im
        .generics
        .where_clause
        .iter()
        .flat_map(|wc| &wc.predicates)
    {
        have.insert(key(pred));
        for single in split(pred) {
            have.insert(key(&single));
        }
    }
    let add: Vec<WherePredicate> = premises
        .into_iter()
        .filter(|p| have.insert(key(p)))
        .collect();
    if add.is_empty() {
        return false;
    }
    for p in add {
        if !add_inline(&mut im.generics, &p) {
            im.generics
                .where_clause
                .get_or_insert_with(|| syn::parse_quote!(where))
                .predicates
                .push(p);
        }
    }
    true
}

/// Add `p` to the inline bounds of the parameter it bounds, if that parameter has inline bounds.
fn add_inline(generics: &mut syn::Generics, p: &WherePredicate) -> bool {
    match p {
        WherePredicate::Type(pt) if pt.lifetimes.is_none() => {
            let Type::Path(TypePath { qself: None, path }) = &pt.bounded_ty else {
                return false;
            };
            let Some(ident) = path.get_ident() else {
                return false;
            };
            generics.params.iter_mut().any(|param| match param {
                GenericParam::Type(tp) if tp.ident == *ident && !tp.bounds.is_empty() => {
                    tp.bounds.extend(pt.bounds.iter().cloned());
                    true
                }
                _ => false,
            })
        }
        WherePredicate::Lifetime(pl) => generics.params.iter_mut().any(|param| match param {
            GenericParam::Lifetime(lp) if lp.lifetime == pl.lifetime && !lp.bounds.is_empty() => {
                lp.bounds.extend(pl.bounds.iter().cloned());
                true
            }
            _ => false,
        }),
        _ => false,
    }
}

/// A set of premises in insertion order, keyed by spelling.
#[derive(Default)]
struct Premises {
    list: Vec<WherePredicate>,
    keys: HashSet<String>,
}

impl Premises {
    fn insert(&mut self, p: WherePredicate) -> bool {
        if self.keys.insert(key(&p)) {
            self.list.push(p);
            true
        } else {
            false
        }
    }
}

/// A premise's spelling, up to the names of the lifetimes its `for<..>` binders bind:
/// `for<'x> &'x T: Debug` and `for<'y> &'y T: Debug` are one premise.
fn key(p: &WherePredicate) -> String {
    #[derive(Default)]
    struct Order(Vec<String>);
    impl Visit<'_> for Order {
        fn visit_bound_lifetimes(&mut self, b: &BoundLifetimes) {
            for p in &b.lifetimes {
                if let GenericParam::Lifetime(l) = p {
                    let name = l.lifetime.to_string();
                    if !self.0.contains(&name) {
                        self.0.push(name);
                    }
                }
            }
            syn::visit::visit_bound_lifetimes(self, b);
        }
    }
    let mut order = Order::default();
    order.visit_where_predicate(p);
    if order.0.is_empty() {
        return spelling(p);
    }
    let renames: HashMap<String, Lifetime> = order
        .0
        .iter()
        .enumerate()
        .map(|(k, name)| {
            let canonical = format!("'__decycle_b{k}");
            (
                name.clone(),
                Lifetime::new(&canonical, proc_macro2::Span::call_site()),
            )
        })
        .collect();
    let mut p = p.clone();
    RenameLifetimes(&renames).visit_where_predicate_mut(&mut p);
    spelling(&p)
}

// ----- by name ------------------------------------------------------------------------------

/// The by-name pass over one trait's impls. Returns whether any impl changed.
///
/// A member's body reaches its siblings through the public trait, whose delegating impl carries
/// that member's own leaf bounds. A sibling with fewer leaf bounds cannot prove them from its own
/// `where` clause. Sharing the union closes that gap.
///
/// `sources[i]` are the indices of the impls `impls[i]` may inherit from: those it can reach.
/// `is_edge` marks the cycle's edges, which are never shared. A predicate is only added to an impl
/// that declares every generic parameter it names, so members with different parameters stay
/// well-formed. `carries(i, j, p)` says whether predicate `p` of `impls[j]` means the same in
/// `impls[i]` (`SameNames::carries`); one that does not is left to the pass along the bounds.
fn share_side_predicates_scoped(
    impls: &mut [&mut ItemImpl],
    is_edge: &dyn Fn(&ItemImpl, &WherePredicate) -> bool,
    sources: &[Vec<usize>],
    carries: &dyn Fn(usize, usize, &WherePredicate) -> bool,
) -> bool {
    debug_assert_eq!(impls.len(), sources.len());
    let mut changed = false;
    // Computed first: the loop below holds the mutable borrow.
    let param_sets: Vec<HashSet<String>> = impls.iter().map(|im| impl_param_idents(im)).collect();
    let shareable: Vec<Vec<WherePredicate>> = impls
        .iter()
        .map(|im| {
            im.generics
                .where_clause
                .iter()
                .flat_map(|wc| wc.predicates.iter())
                .filter(|p| !is_edge(im, p))
                // `Self` differs per impl: `Self: Debug` on `impl Tr for A` is about `A`, not `B`.
                .filter(|p| !Names::of_predicate(p).idents.contains("Self"))
                .cloned()
                .collect()
        })
        .collect();
    for (i, im) in impls.iter_mut().enumerate() {
        let mut union: Vec<WherePredicate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for j in sources[i].iter() {
            for p in &shareable[*j] {
                if carries(i, *j, p) && seen.insert(quote!(#p).to_string()) {
                    union.push(p.clone());
                }
            }
        }
        if union.is_empty() {
            continue;
        }
        // Parameters of this impl and its sources, to tell a parameter from a concrete type name.
        let group_params: HashSet<String> = sources[i]
            .iter()
            .flat_map(|j| param_sets[*j].iter())
            .chain(param_sets[i].iter())
            .cloned()
            .collect();
        let params = &param_sets[i];
        let lifetimes: HashSet<String> = im
            .generics
            .params
            .iter()
            .filter_map(|p| match p {
                syn::GenericParam::Lifetime(l) => Some(l.lifetime.ident.to_string()),
                _ => None,
            })
            .collect();
        let have: HashSet<String> = im
            .generics
            .where_clause
            .iter()
            .flat_map(|wc| wc.predicates.iter())
            .map(|p| quote!(#p).to_string())
            .collect();
        let mut add: Vec<WherePredicate> = Vec::new();
        for p in &union {
            if have.contains(&quote!(#p).to_string()) {
                continue;
            }
            // Every parameter the predicate names must be declared here too. Other idents (a
            // concrete type, a trait) do not matter.
            let idents = pred_idents(p);
            let missing = idents
                .iter()
                .any(|i| !params.contains(i) && group_params.contains(i));
            if missing {
                continue;
            }
            // A shared `for<'a>` binder may reuse a lifetime this impl declares (a `#[group]`
            // substruct's impl does). Rename the binder to avoid E0496; its name is not observable.
            add.push(freshen_binder_lifetimes(p.clone(), &lifetimes));
        }
        if add.is_empty() {
            continue;
        }
        let wc = im
            .generics
            .where_clause
            .get_or_insert_with(|| syn::parse_quote!(where));
        for p in add {
            wc.predicates.push(p);
        }
        changed = true;
    }
    changed
}

/// Which premises the by-name pass may copy as written.
///
/// Two impls may use one name for different things. In `impl<T> Tr for A<T> where B<u8>: Tr,
/// T: Clone` and `impl<T> Tr for B<(T, u16)> where A<u16>: Tr`, the second reaches `A<u16>`, so it
/// needs `u16: Clone` (which the pass along the bounds gives), not `T: Clone`. So a premise is
/// copied by name only to an impl whose bounds lead to the premise's impl along a path where each
/// bound maps every parameter the premise names to the parameter of the same name. There the
/// premise means the same.
struct SameNames {
    params: Vec<Params>,
    /// `hops[i]`: each impl a bound of `impls[i]` reaches, with the parameters of that impl the
    /// bound maps to the parameter of the same name of `impls[i]`.
    hops: Vec<Vec<(usize, HashSet<String>)>>,
}

impl SameNames {
    fn new(impls: &[&ItemImpl], edges: &[Vec<CycleEdge>]) -> Self {
        let params: Vec<Params> = impls.iter().map(|im| Params::of(im)).collect();
        let mut hops: Vec<Vec<(usize, HashSet<String>)>> = vec![Vec::new(); impls.len()];
        for (i, im_edges) in edges.iter().enumerate() {
            for edge in im_edges {
                for &j in &edge.candidates {
                    let same = match match_header(impls[j], &params[j], edge, &params[i]) {
                        Some(subst) => subst
                            .iter()
                            .filter(|(name, value)| maps_to_itself(name, value, &params[i]))
                            .map(|(name, _)| name.clone())
                            .collect(),
                        // A header the matcher cannot take apart (`B<fn(T)>`), spelled as the
                        // bound is: each parameter both impls declare stands for itself.
                        None if spelled_as_bound(impls[j], edge) => {
                            let (own, receiver) = (&params[j], &params[i]);
                            own.names
                                .intersection(&receiver.names)
                                .chain(own.lifetimes.intersection(&receiver.lifetimes))
                                .cloned()
                                .collect()
                        }
                        None => continue,
                    };
                    hops[i].push((j, same));
                }
            }
        }
        SameNames { params, hops }
    }

    /// Whether `p`, a premise of impl `j`, means the same in impl `i`, which may then take it as
    /// written. Some path of bounds must lead from `i` to `j` and map each parameter of `j` that
    /// `p` names to itself. A name `i` declares as a parameter and `j` does not is refused: in `i`
    /// it would mean that parameter.
    fn carries(&self, i: usize, j: usize, p: &WherePredicate) -> bool {
        let names = Names::of_predicate(p);
        let free = |l: &&String| !names.bound.contains(*l);
        let (own, receiver) = (&self.params[j], &self.params[i]);
        if names
            .idents
            .iter()
            .any(|n| receiver.names.contains(n) && !own.names.contains(n))
            || names
                .lifetimes
                .iter()
                .filter(free)
                .any(|l| receiver.lifetimes.contains(l) && !own.lifetimes.contains(l))
        {
            return false;
        }
        let need: HashSet<&String> = names
            .idents
            .iter()
            .filter(|n| own.names.contains(*n))
            .chain(
                names
                    .lifetimes
                    .iter()
                    .filter(free)
                    .filter(|l| own.lifetimes.contains(*l)),
            )
            .collect();
        let mut seen = vec![false; self.hops.len()];
        let mut todo = vec![i];
        seen[i] = true;
        while let Some(k) = todo.pop() {
            for (next, same) in &self.hops[k] {
                if !need.iter().all(|n| same.contains(*n)) {
                    continue;
                }
                if *next == j {
                    return true;
                }
                if !seen[*next] {
                    seen[*next] = true;
                    todo.push(*next);
                }
            }
        }
        false
    }
}

/// Whether `j`'s header is spelled as `edge` is: the arguments of its self type and of its trait.
fn spelled_as_bound(j: &ItemImpl, edge: &CycleEdge) -> bool {
    let trait_args = |path: &Path| path.segments.last().map(|s| spelling(&s.arguments));
    j.trait_.as_ref().is_some_and(|(_, path, _)| {
        trait_args(path).is_some() && trait_args(path) == trait_args(&edge.trait_path)
    }) && matches!(
        (last_args_of_type(&j.self_ty), last_args_of_type(&edge.target)),
        (Some(a), Some(b)) if spelling(a) == spelling(b)
    )
}

/// Whether a bound maps parameter `name` of the impl it reaches to the parameter of the same name
/// of the impl naming it (`receiver`).
fn maps_to_itself(name: &str, value: &Value, receiver: &Params) -> bool {
    match value {
        Value::Type(ty) => {
            matches!(strip_parens(ty), Type::Path(TypePath { qself: None, path })
                if path.is_ident(name))
                && receiver.names.contains(name)
        }
        Value::Const(syn::Expr::Path(ep)) => {
            ep.qself.is_none() && ep.path.is_ident(name) && receiver.names.contains(name)
        }
        Value::Const(_) => false,
        Value::Lifetime(l) => l.to_string() == name && receiver.lifetimes.contains(name),
    }
}

/// The generic parameter idents an impl declares.
pub(crate) fn impl_param_idents(item_impl: &ItemImpl) -> HashSet<String> {
    item_impl
        .generics
        .params
        .iter()
        .map(|p| match p {
            syn::GenericParam::Type(t) => t.ident.to_string(),
            syn::GenericParam::Const(c) => c.ident.to_string(),
            // Lifetimes count too: a predicate naming a sibling's lifetime (`&'a str: Clone`)
            // must not reach an impl with no `'a` (E0261).
            syn::GenericParam::Lifetime(l) => l.lifetime.ident.to_string(),
        })
        .collect()
}

/// Every ident in a predicate, and every lifetime but `'static` and `'_`.
fn pred_idents(pred: &WherePredicate) -> HashSet<String> {
    struct V(HashSet<String>);
    impl syn::visit::Visit<'_> for V {
        fn visit_ident(&mut self, i: &proc_macro2::Ident) {
            self.0.insert(i.to_string());
        }
        // `'static` and `'_` are always in scope, so the receiver need not declare them. Does
        // not recurse: the default would pass the bare ident to `visit_ident`.
        fn visit_lifetime(&mut self, lt: &syn::Lifetime) {
            if lt.ident != "static" && lt.ident != "_" {
                self.0.insert(lt.ident.to_string());
            }
        }
    }
    let mut v = V(HashSet::new());
    syn::visit::Visit::visit_where_predicate(&mut v, pred);
    v.0
}

/// Rename a predicate's `for<'a, …>` binder lifetimes that collide with `taken`.
fn freshen_binder_lifetimes(mut pred: WherePredicate, taken: &HashSet<String>) -> WherePredicate {
    let WherePredicate::Type(pt) = &mut pred else {
        return pred;
    };
    let mut rename: HashMap<String, syn::Lifetime> = HashMap::new();
    for p in pt
        .lifetimes
        .iter_mut()
        .flat_map(|bl| bl.lifetimes.iter_mut())
    {
        if let syn::GenericParam::Lifetime(l) = p {
            let old = l.lifetime.ident.to_string();
            if taken.contains(&old) {
                let fresh =
                    syn::Lifetime::new(&format!("'{}__decycle_hr", old), l.lifetime.ident.span());
                rename.insert(l.lifetime.to_string(), fresh.clone());
                l.lifetime = fresh;
            }
        }
    }
    // The binder is already renamed; rewrite only the type and the bounds.
    if !rename.is_empty() {
        let mut r = RenameLifetimes(&rename);
        r.visit_type_mut(&mut pt.bounded_ty);
        for b in pt.bounds.iter_mut() {
            r.visit_type_param_bound_mut(b);
        }
    }
    pred
}

// ----- premises -------------------------------------------------------------------------------

/// `im`'s inline parameter bounds as the `where`-predicates they are equivalent to, one bound each
/// (`impl<T: Clone + Debug>` → `T: Clone`, `T: Debug`).
fn inline_bound_predicates(im: &ItemImpl) -> Vec<WherePredicate> {
    let mut out = Vec::new();
    for p in &im.generics.params {
        match p {
            GenericParam::Type(t) => {
                let ident = &t.ident;
                for b in &t.bounds {
                    out.push(syn::parse_quote!(#ident: #b));
                }
            }
            GenericParam::Lifetime(l) => {
                let lt = &l.lifetime;
                for b in &l.bounds {
                    out.push(syn::parse_quote!(#lt: #b));
                }
            }
            GenericParam::Const(_) => {}
        }
    }
    out
}

/// A predicate as one predicate per bound: `T: Clone + 'u` → `T: Clone`, `T: 'u`.
fn split(pred: &WherePredicate) -> Vec<WherePredicate> {
    match pred {
        WherePredicate::Type(pt) => pt
            .bounds
            .iter()
            .map(|b| {
                let mut one = pt.clone();
                one.bounds = Punctuated::new();
                one.bounds.push(b.clone());
                WherePredicate::Type(one)
            })
            .collect(),
        WherePredicate::Lifetime(pl) => pl
            .bounds
            .iter()
            .map(|b| {
                let mut one: PredicateLifetime = pl.clone();
                one.bounds = Punctuated::new();
                one.bounds.push(b.clone());
                WherePredicate::Lifetime(one)
            })
            .collect(),
        other => vec![other.clone()],
    }
}

/// A relaxed bound (`T: ?Sized`) withdraws a requirement rather than stating one: no premise.
fn is_relaxed(pred: &WherePredicate) -> bool {
    matches!(pred, WherePredicate::Type(PredicateType { bounds, .. })
        if bounds.iter().all(|b| matches!(b, TypeParamBound::Trait(tb)
            if matches!(tb.modifier, TraitBoundModifier::Maybe(_)))))
}

/// `im`'s premises, one bound each, with `Self` spelled as its self type: inline parameter bounds
/// and `where` predicates, minus cyclic and relaxed bounds. A premise naming `Self` other than as
/// a whole type (`Self::Out`) is left out.
fn own_premises(
    im: &ItemImpl,
    is_edge: &dyn Fn(&ItemImpl, &WherePredicate) -> bool,
) -> Vec<WherePredicate> {
    let mut singles = inline_bound_predicates(im);
    for pred in im
        .generics
        .where_clause
        .iter()
        .flat_map(|wc| &wc.predicates)
    {
        singles.extend(split(pred));
    }
    singles
        .into_iter()
        .filter(|p| !is_relaxed(p) && !is_edge(im, p))
        .filter_map(|p| resolve_self(p, &im.self_ty))
        .collect()
}

/// `pred` with every `Self` that is a whole type replaced by `self_ty`; `None` if any other `Self`
/// remains.
fn resolve_self(mut pred: WherePredicate, self_ty: &Type) -> Option<WherePredicate> {
    SelfAs(self_ty).visit_where_predicate_mut(&mut pred);
    (!Names::of_predicate(&pred).idents.contains("Self")).then_some(pred)
}

/// Replaces every `Self` that is a whole type with the given self type, parenthesized where it
/// could not stand as written. The ranked registration check reads `Self` so too, so that it spells
/// a premise this pass resolves the same way.
pub(crate) struct SelfAs<'a>(pub(crate) &'a Type);

impl VisitMut for SelfAs<'_> {
    fn visit_type_mut(&mut self, ty: &mut Type) {
        if let Type::Path(TypePath { qself: None, path }) = ty {
            if path.is_ident("Self") {
                *ty = parenthesize(self.0.clone());
                return;
            }
        }
        syn::visit_mut::visit_type_mut(self, ty);
    }
}

/// Whether the ranked engine's registration check spells `q`, premise `p` of the reached impl
/// carried to an impl with parameters `params`, as `translate` does, under any substitution of
/// type parameters. See `Respell::TypeParams`.
///
/// The check compares a `for<..>` premise up to the names it binds, so `translate` may rename them
/// apart from the receiver's lifetimes. It maps no other lifetime. So every lifetime of `p` but
/// `'static` must be bound by `p` itself, and the binder of the bound `p` travels along must add
/// none to `q`. A lifetime of the receiver in `q` is then one a type parameter's value brought in
/// (`for<'x> &'x A: Debug` with `A = &'x str`, the binder renamed apart), which the check
/// substitutes alike.
fn spelled_alike_by_ranked(p: &WherePredicate, q: &WherePredicate, params: &Params) -> bool {
    let WherePredicate::Type(pt) = q else {
        return true;
    };
    if !pt
        .bounds
        .iter()
        .any(|b| matches!(b, TypeParamBound::Trait(_)))
    {
        return true;
    }
    let only_own_binders = |names: &Names, also: &HashSet<String>| {
        names
            .lifetimes
            .iter()
            .all(|l| l == "'static" || names.bound.contains(l) || also.contains(l))
    };
    let (reached, names) = (Names::of_predicate(p), Names::of_predicate(q));
    if !only_own_binders(&reached, &HashSet::new())
        || !only_own_binders(&names, &params.lifetimes)
        || names.bound.len() != reached.bound.len()
        || names.idents.iter().any(|i| params.consts.contains(i))
    {
        return false;
    }
    struct Projection<'a>(&'a Params, bool);
    impl Visit<'_> for Projection<'_> {
        fn visit_type_path(&mut self, tp: &TypePath) {
            if tp.qself.is_none()
                && tp.path.segments.len() > 1
                && self
                    .0
                    .names
                    .contains(&tp.path.segments[0].ident.to_string())
            {
                self.1 = true;
            }
            syn::visit::visit_type_path(self, tp);
        }
    }
    let mut projection = Projection(params, false);
    projection.visit_where_predicate(q);
    if projection.1 {
        return false;
    }
    let mentions = |f: &dyn Fn(&mut Names)| {
        let mut n = Names::default();
        f(&mut n);
        params.mentioned_by(&n)
    };
    pt.bounds.iter().all(|b| {
        let TypeParamBound::Trait(tb) = b else {
            return true;
        };
        tb.path.segments.iter().all(|seg| match &seg.arguments {
            PathArguments::None => true,
            PathArguments::Parenthesized(args) => {
                !mentions(&|n: &mut Names| n.visit_parenthesized_generic_arguments(args))
            }
            PathArguments::AngleBracketed(args) => args.args.iter().all(|a| match a {
                GenericArgument::Type(_) | GenericArgument::Lifetime(_) => true,
                other => !mentions(&|n: &mut Names| n.visit_generic_argument(other)),
            }),
        })
    })
}

// ----- matching an impl header against a bound ------------------------------------------------

/// Match `j`'s header against `edge`. Returns the mapping of `j`'s parameters (`vars`) that makes
/// its self type and trait those of the edge. `receiver` are the parameters of the edge's impl.
fn match_header(j: &ItemImpl, vars: &Params, edge: &CycleEdge, receiver: &Params) -> Option<Subst> {
    let mut m = Matcher::new(vars, receiver, Reading::Premises);
    let j_trait = &j.trait_.as_ref()?.1;
    (m.args(
        last_args_of_type(&j.self_ty)?,
        last_args_of_type(&edge.target)?,
    ) && m.args(
        &j_trait.segments.last()?.arguments,
        &edge.trait_path.segments.last()?.arguments,
    ))
    .then_some(m.subst)
}

fn last_args_of_type(ty: &Type) -> Option<&PathArguments> {
    match strip_parens(ty) {
        Type::Path(TypePath { qself: None, path }) => Some(&path.segments.last()?.arguments),
        _ => None,
    }
}

/// What the module's own impl of a wrapper demands, for the bound `tb` of `receiver`'s predicate
/// `pt` on the wrapper (`Self` resolved). These are the trait bounds of that impl, in `receiver`'s
/// terms. With `impl<T, X: Size<T>> Size<T> for Tag<X>` among `impls`, `Tag<Term>: Size<T>`
/// demands `Term: Size<T>`. With `impl<T, X> Size<T> for Tag<X>` it demands nothing, so `Term`'s
/// premises do not flow through it. A bound that cannot be said in `receiver`'s terms is left out.
/// `None` when no impl among `impls` matches the wrapper: its impl is not in sight.
pub(crate) fn wrapper_demands(
    receiver: &ItemImpl,
    pt: &PredicateType,
    tb: &TraitBound,
    impls: &[&ItemImpl],
) -> Option<Vec<PredicateType>> {
    demands(receiver, pt, tb, impls, false)
}

/// The bounds that the impls among `impls` matching `pt`'s type, for the bound `tb` of
/// `receiver`'s predicate `pt` (`Self` resolved), put on their own type parameters, in
/// `receiver`'s terms. With `impl<T, X: Size<T>> Size<T> for Keep<X>`, `Keep<Term>: Size<T>` gives
/// `Term: Size<T>`. Such a bound names no particular impl in its own impl. It reaches one only
/// through a bound that fixes the parameter, as `pt` does. A bound that cannot be said in
/// `receiver`'s terms is left out.
pub(crate) fn parameter_demands(
    receiver: &ItemImpl,
    pt: &PredicateType,
    tb: &TraitBound,
    impls: &[&ItemImpl],
) -> Vec<PredicateType> {
    demands(receiver, pt, tb, impls, true).unwrap_or_default()
}

/// `wrapper_demands`, or with `params_only` only the bounds on a bare type parameter of the
/// matching impl.
fn demands(
    receiver: &ItemImpl,
    pt: &PredicateType,
    tb: &TraitBound,
    impls: &[&ItemImpl],
    params_only: bool,
) -> Option<Vec<PredicateType>> {
    let trait_ident = bare_ident(&tb.path)?;
    let receiver_params = Params::of(receiver);
    let binder: Vec<Lifetime> = binder_lifetimes(pt.lifetimes.as_ref())
        .chain(binder_lifetimes(tb.lifetimes.as_ref()))
        .collect();
    let mut found = false;
    let mut demands = Vec::new();
    for w in impls {
        let Some((_, w_trait, _)) = &w.trait_ else {
            continue;
        };
        if bare_ident(w_trait) != Some(trait_ident) {
            continue;
        }
        let vars = Params::of(w);
        let mut m = Matcher::new(&vars, &receiver_params, Reading::Premises);
        let matched = match (w_trait.segments.last(), tb.path.segments.last()) {
            (Some(ws), Some(s)) => {
                m.ty(&w.self_ty, &pt.bounded_ty) && m.args(&ws.arguments, &s.arguments)
            }
            _ => false,
        };
        if !matched {
            continue;
        }
        found = true;
        let type_params = crate::names::type_param_idents(&w.generics);
        let mut singles = inline_bound_predicates(w);
        for pred in w.generics.where_clause.iter().flat_map(|wc| &wc.predicates) {
            singles.extend(split(pred));
        }
        for p in singles {
            let WherePredicate::Type(one) = &p else {
                continue;
            };
            if !matches!(one.bounds.first(), Some(TypeParamBound::Trait(b))
                if matches!(b.modifier, TraitBoundModifier::None))
            {
                continue;
            }
            if params_only
                && !matches!(&one.bounded_ty, Type::Path(TypePath { qself: None, path })
                    if path.get_ident().is_some_and(|i| type_params.contains(i)))
            {
                continue;
            }
            if let Some(WherePredicate::Type(q)) =
                translate(&p, &vars, &m.subst, &binder, &receiver_params)
            {
                demands.push(q);
            }
        }
    }
    found.then_some(demands)
}

// ----- translating a premise ------------------------------------------------------------------

/// `pred`, a premise of the reached impl (parameters `vars`), in the terms of the impl reaching it
/// (parameters `receiver`) through a bound with match `subst` and binder `binder`. `None` when it
/// cannot be said there.
fn translate(
    pred: &WherePredicate,
    vars: &Params,
    subst: &Subst,
    binder: &[Lifetime],
    receiver: &Params,
) -> Option<WherePredicate> {
    let names = Names::of_predicate(pred);
    if names.opaque || names.idents.contains("Self") {
        return None;
    }
    for ident in &names.idents {
        if vars.names.contains(ident) {
            // A parameter the match leaves open has no counterpart.
            if !subst.contains_key(ident) {
                return None;
            }
        } else if receiver.names.contains(ident) {
            // The receiver declares this name as a parameter, so it would mean that parameter.
            return None;
        }
    }
    for lt in &names.lifetimes {
        if names.bound.contains(lt) || lt == "'static" || lt == "'_" {
            continue;
        }
        if !(vars.lifetimes.contains(lt) && subst.contains_key(lt)) {
            return None;
        }
    }
    // The premise's own binders must avoid the receiver's lifetimes and those the substitution
    // brings in, the edge's binder included.
    let mut taken: HashSet<String> = receiver.lifetimes.clone();
    taken.extend(binder.iter().map(|l| l.to_string()));
    for name in names.idents.iter().chain(&names.lifetimes) {
        if let Some(v) = subst.get(name) {
            taken.extend(Names::of_value(v).lifetimes);
        }
    }
    let mut pred = pred.clone();
    let mut renames: HashMap<String, Lifetime> = HashMap::new();
    let mut avoid: HashSet<String> = taken.iter().chain(&names.lifetimes).cloned().collect();
    for b in &names.bound {
        if taken.contains(b) {
            let fresh = fresh_lifetime(b, &avoid);
            avoid.insert(fresh.to_string());
            renames.insert(b.clone(), fresh);
        }
    }
    if !renames.is_empty() {
        RenameLifetimes(&renames).visit_where_predicate_mut(&mut pred);
    }
    let mut apply = Apply::new(subst, vars, receiver, Reading::Premises);
    apply.visit_where_predicate_mut(&mut pred);
    if apply.failed {
        return None;
    }
    // A lifetime the edge's binder binds holds for every instantiation: bind it here too.
    let now = Names::of_predicate(&pred);
    let used: Vec<&Lifetime> = binder
        .iter()
        .filter(|l| now.lifetimes.contains(&l.to_string()) && !now.bound.contains(&l.to_string()))
        .collect();
    if !used.is_empty() {
        let WherePredicate::Type(pt) = &mut pred else {
            return None;
        };
        let bl = pt.lifetimes.get_or_insert_with(BoundLifetimes::default);
        for l in used {
            bl.lifetimes
                .push(GenericParam::Lifetime(LifetimeParam::new(l.clone())));
        }
    }
    Some(pred)
}

fn fresh_lifetime(base: &str, avoid: &HashSet<String>) -> Lifetime {
    let stem = base.trim_start_matches('\'');
    let mut name = format!("'{stem}__decycle_hr");
    let mut n = 1;
    while avoid.contains(&name) {
        name = format!("'{stem}__decycle_hr{n}");
        n += 1;
    }
    Lifetime::new(&name, proc_macro2::Span::call_site())
}

/// Renames every lifetime the map has a key for (keyed by its spelling, `'a`).
pub(crate) struct RenameLifetimes<'a>(pub(crate) &'a HashMap<String, Lifetime>);

impl VisitMut for RenameLifetimes<'_> {
    fn visit_lifetime_mut(&mut self, lt: &mut Lifetime) {
        if let Some(new) = self.0.get(&lt.to_string()) {
            *lt = new.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    /// Run the pass, with a bound `X: Tr<..>` as an edge to each impl of `Tr` whose self type has
    /// `X`'s head. Returns the premises each impl receives, without whitespace.
    fn run(impls: &[ItemImpl], respell: Respell) -> Vec<Vec<String>> {
        let refs: Vec<&ItemImpl> = impls.iter().collect();
        let head = |ty: &Type| crate::names::local_type_head_ident(strip_parens(ty));
        let trait_of = |im: &ItemImpl| {
            im.trait_
                .as_ref()
                .map(|(_, p, _)| p.segments.last().unwrap().ident.clone())
        };
        let traits: HashSet<_> = refs.iter().filter_map(|im| trait_of(im)).collect();
        let heads: HashSet<_> = refs.iter().filter_map(|im| head(&im.self_ty)).collect();
        let is_edge = |_: &ItemImpl, p: &WherePredicate| match p {
            WherePredicate::Type(pt) => {
                head(&pt.bounded_ty).is_some_and(|h| heads.contains(&h))
                    && pt.bounds.iter().any(|b| {
                        matches!(b, TypeParamBound::Trait(tb)
                        if traits.contains(&tb.path.segments.last().unwrap().ident))
                    })
            }
            _ => false,
        };
        let edges = edges_by_head(&refs);
        mapped_premises(&refs, &edges, &is_edge, respell)
            .iter()
            .map(|ps| {
                ps.iter()
                    .map(|p| spelling(p).chars().filter(|c| !c.is_whitespace()).collect())
                    .collect()
            })
            .collect()
    }

    /// A bound `X: Tr<..>` as an edge to each impl of `Tr` whose self type has `X`'s head.
    fn edges_by_head(refs: &[&ItemImpl]) -> Vec<Vec<CycleEdge>> {
        let head = |ty: &Type| crate::names::local_type_head_ident(strip_parens(ty));
        let trait_of = |im: &ItemImpl| {
            im.trait_
                .as_ref()
                .map(|(_, p, _)| p.segments.last().unwrap().ident.clone())
        };
        refs.iter()
            .map(|im| {
                let mut out = Vec::new();
                for pt in crate::names::type_predicates(&im.generics) {
                    for b in &pt.bounds {
                        let TypeParamBound::Trait(tb) = b else {
                            continue;
                        };
                        let tr = &tb.path.segments.last().unwrap().ident;
                        let candidates: Vec<usize> = refs
                            .iter()
                            .enumerate()
                            .filter(|(_, j)| {
                                trait_of(j).as_ref() == Some(tr)
                                    && head(&j.self_ty).is_some()
                                    && head(&j.self_ty) == head(&pt.bounded_ty)
                            })
                            .map(|(k, _)| k)
                            .collect();
                        if candidates.is_empty() {
                            continue;
                        }
                        let binder = pt
                            .lifetimes
                            .iter()
                            .flat_map(|b| &b.lifetimes)
                            .filter_map(|p| match p {
                                GenericParam::Lifetime(l) => Some(l.lifetime.clone()),
                                _ => None,
                            })
                            .collect();
                        out.push(CycleEdge {
                            target: pt.bounded_ty.clone(),
                            trait_path: tb.path.clone(),
                            binder,
                            candidates,
                        });
                    }
                }
                out
            })
            .collect()
    }

    #[test]
    fn a_premise_is_mapped_through_the_bound_not_by_name() {
        let got = run(
            &[
                parse_quote!(
                    impl<T> Eval<T> for Expr where Term: Size<T> {}
                ),
                parse_quote!(
                    impl<U> Size<U> for Term
                    where
                        Expr: Eval<U>,
                        U: Clone,
                    {
                    }
                ),
            ],
            Respell::Any,
        );
        assert_eq!(got, vec![vec!["T:Clone".to_string()], vec![]]);
    }

    #[test]
    fn a_premise_follows_the_instantiation_the_bound_names() {
        // `Expr` reaches `Term` at `u8` only, so `Term`'s `T: Clone` arrives as `u8: Clone`.
        let got = run(
            &[
                parse_quote!(
                    impl<T> Eval<T> for Expr
                    where
                        Term: Size<u8>,
                        T: Default,
                    {
                    }
                ),
                parse_quote!(
                    impl<T> Size<T> for Term
                    where
                        Expr: Eval<T>,
                        T: Clone,
                    {
                    }
                ),
            ],
            Respell::Any,
        );
        assert_eq!(got[0], vec!["u8:Clone", "u8:Default"]);
        assert!(got[1].contains(&"T:Default".to_string()), "{:?}", got[1]);
        assert!(!got[1].contains(&"T:Clone".to_string()), "{:?}", got[1]);
    }

    #[test]
    fn swapped_parameters_are_swapped_back() {
        let got = run(
            &[
                parse_quote!(
                    impl<T, U> Tr<T, U> for A where B: Tr<U, T> {}
                ),
                parse_quote!(
                    impl<T, U> Tr<T, U> for B
                    where
                        A: Tr<U, T>,
                        T: Clone,
                    {
                    }
                ),
            ],
            Respell::Any,
        );
        assert_eq!(got, vec![vec!["U:Clone".to_string()], vec![]]);
    }

    #[test]
    fn transitively_across_three_traits() {
        let got = run(
            &[
                parse_quote!(
                    impl<T> Eval<T> for A
                    where
                        B: Size<T>,
                        T: PartialEq,
                    {
                    }
                ),
                parse_quote!(
                    impl<U> Size<U> for B
                    where
                        C: Show<U>,
                        U: Default,
                    {
                    }
                ),
                parse_quote!(
                    impl<V> Show<V> for C
                    where
                        A: Eval<V>,
                        V: Clone,
                    {
                    }
                ),
            ],
            Respell::Any,
        );
        assert_eq!(got[0], vec!["T:Default", "T:Clone"]);
        assert_eq!(got[1], vec!["U:Clone", "U:PartialEq"]);
        assert_eq!(got[2], vec!["V:PartialEq", "V:Default"]);
    }

    #[test]
    fn a_parameter_with_no_counterpart_is_not_shared() {
        // `'u` is fixed by no argument of the bound; its co-bound `T: Clone` is shared on its own.
        let got = run(
            &[
                parse_quote!(
                    impl<T> Eval<T> for Expr where Term: Size<T> {}
                ),
                parse_quote!(
                    impl<'u, T> Size<T> for Term
                    where
                        Expr: Eval<T>,
                        T: Clone + 'u,
                    {
                    }
                ),
            ],
            Respell::Any,
        );
        assert_eq!(got, vec![vec!["T:Clone".to_string()], vec![]]);
    }

    #[test]
    fn a_name_the_receiver_shadows_is_not_shared() {
        // `Foo` is an item on `Term`'s side and a parameter on `Expr`'s.
        let got = run(
            &[
                parse_quote!(
                    impl<Foo> Eval<Foo> for Expr where Term: Size<Foo> {}
                ),
                parse_quote!(
                    impl<T> Size<T> for Term
                    where
                        Expr: Eval<T>,
                        T: From<Foo>,
                        T: Clone,
                    {
                    }
                ),
            ],
            Respell::Any,
        );
        assert_eq!(got, vec![vec!["Foo:Clone".to_string()], vec![]]);
    }

    #[test]
    fn a_header_that_does_not_match_is_not_reached() {
        let got = run(
            &[
                parse_quote!(
                    impl<T> Eval<T> for Expr where Term: Size<T> {}
                ),
                parse_quote!(impl Size<u8> for Term where Expr: Eval<u8>, u8: Clone {}),
            ],
            Respell::Any,
        );
        assert!(got[0].is_empty(), "{:?}", got[0]);
    }

    #[test]
    fn lifetimes_map_by_position_and_binders_stay_apart() {
        let got = run(
            &[
                parse_quote!(
                    impl<'s, 'x, T> Eval<'x, T> for Expr<'s> where Term<'s>: Size<'x, T> {}
                ),
                parse_quote!(
                    impl<'t, 'b, U> Size<'b, U> for Term<'t>
                    where
                        Expr<'t>: Eval<'b, U>,
                        U: 'b,
                        't: 'b,
                        for<'x> &'x U: Debug,
                    {
                    }
                ),
            ],
            Respell::Any,
        );
        assert_eq!(
            got[0],
            vec!["T:'x", "'s:'x", "for<'x__decycle_hr>&'x__decycle_hrT:Debug"]
        );
        assert!(got[1].is_empty(), "{:?}", got[1]);
    }

    #[test]
    fn the_ranked_spelling_shares_what_its_check_reads_alike() {
        // Only trait bounds the check spells alike are shared. Lifetime bounds always are. The
        // check reads a `for<..>` up to its names, so its binder may be renamed apart from `'x`.
        let got = run(
            &[
                parse_quote!(
                    impl<'s, 'x, T> Eval<'x, T> for Expr<'s> where Term<'s>: Size<'x, T> {}
                ),
                parse_quote!(
                    impl<'t, 'b, U> Size<'b, U> for Term<'t>
                    where
                        Expr<'t>: Eval<'b, U>,
                        U: 'b + Clone,
                        't: 'b,
                        for<'x> &'x U: Debug,
                        &'t U: Debug,
                        U: Fn(Vec<U>),
                        U::Out: Copy,
                    {
                    }
                ),
            ],
            Respell::TypeParams,
        );
        assert_eq!(
            got[0],
            vec![
                "T:'x",
                "T:Clone",
                "'s:'x",
                "for<'x__decycle_hr>&'x__decycle_hrT:Debug"
            ]
        );
    }

    #[test]
    fn the_ranked_spelling_shares_no_lifetime_a_binder_of_the_bound_brings() {
        // `'s` becomes the bound's `'a`, which the check does not map: `&'s U: Debug` is not
        // shared as `for<'a> &'a T: Debug`. The premise's own binder is.
        let got = run(
            &[
                parse_quote!(
                    impl<T> Eval<T> for Expr where for<'a> Term<'a>: Size<T> {}
                ),
                parse_quote!(
                    impl<'s, U> Size<U> for Term<'s>
                    where
                        Expr: Eval<U>,
                        &'s U: Debug,
                        for<'y> &'y U: Clone,
                    {
                    }
                ),
            ],
            Respell::TypeParams,
        );
        assert_eq!(got[0], vec!["for<'y>&'yT:Clone"]);
    }

    #[test]
    fn the_ranked_spelling_shares_a_lifetime_a_type_argument_brings() {
        // `A = &'x str` brings `Stmt`'s own `'x`, which the check substitutes alike. The premise's
        // binder is renamed apart from it.
        let got = run(
            &[
                parse_quote!(
                    impl<'x> Parse<&'x str> for Stmt where Group: Parse<&'x str> {}
                ),
                parse_quote!(
                    impl<A> Parse<A> for Group
                    where
                        Stmt: Parse<A>,
                        for<'x> &'x A: Debug,
                    {
                    }
                ),
            ],
            Respell::TypeParams,
        );
        assert_eq!(
            got[0],
            vec!["for<'x__decycle_hr>&'x__decycle_hr&'xstr:Debug"]
        );
    }

    #[test]
    fn a_projection_is_shared_only_through_a_type_parameter() {
        // `T::Out` reaches `Expr` as `U::Out` through `U`. Through `Leaf` (`Leaf::Out` is
        // ambiguous) or `Vec<U>` it cannot be said, so it is skipped. `T: Kind` is shared each time.
        let reached_at = |bound: syn::WherePredicate| {
            let expr: ItemImpl = parse_quote!(impl<U> Eval<U> for Expr where #bound {});
            let term: ItemImpl = parse_quote!(
                impl<T: Kind> Size<T> for Term where T::Out: Clone {}
            );
            run(&[expr, term], Respell::Any).remove(0)
        };
        assert_eq!(
            reached_at(parse_quote!(Term: Size<U>)),
            vec!["U:Kind", "U::Out:Clone"]
        );
        assert_eq!(
            reached_at(parse_quote!(Term: Size<Leaf>)),
            vec!["Leaf:Kind"]
        );
        assert_eq!(
            reached_at(parse_quote!(Term: Size<Vec<U>>)),
            vec!["Vec<U>:Kind"]
        );
    }

    #[test]
    fn a_lifetime_the_bound_binds_is_bound_on_the_premise() {
        let got = run(
            &[
                parse_quote!(
                    impl<T> Eval<T> for Expr where for<'a> Term<'a>: Size<T> {}
                ),
                parse_quote!(
                    impl<'s, T> Size<T> for Term<'s>
                    where
                        Expr: Eval<T>,
                        T: 's,
                    {
                    }
                ),
            ],
            Respell::Any,
        );
        assert_eq!(got[0], vec!["for<'a>T:'a"]);
    }

    #[test]
    fn inline_bounds_and_co_bounds_are_premises() {
        let got = run(
            &[
                parse_quote!(
                    impl<T> Eval<T> for Expr where Term: Size<T> {}
                ),
                parse_quote!(
                    impl<U: Clone> Size<U> for Term where Expr: Eval<U> + Debug {}
                ),
            ],
            Respell::Any,
        );
        assert_eq!(got[0], vec!["T:Clone", "Expr:Debug"]);
    }

    #[test]
    fn self_is_shared_as_the_reached_self_type() {
        let impls: [ItemImpl; 2] = [
            parse_quote!(
                impl<S, T> Eval<T> for Expr<S> where Term<S>: Size<T> {}
            ),
            parse_quote!(
                impl<R, U> Size<U> for Term<R>
                where
                    Expr<R>: Eval<U>,
                    Self: Debug,
                    R: Copy,
                {
                }
            ),
        ];
        // The ranked check reads `Self` as the impl's self type too.
        for respell in [Respell::Any, Respell::TypeParams] {
            assert_eq!(run(&impls, respell)[0], vec!["Term<S>:Debug", "S:Copy"]);
        }
    }

    #[test]
    fn const_parameters_map_too() {
        let got = run(
            &[
                parse_quote!(
                    impl<const N: usize> Eval<N> for Expr
                    where
                        Term: Size<N>,
                        Lit: Size<3>,
                    {
                    }
                ),
                parse_quote!(
                    impl<const M: usize> Size<M> for Term
                    where
                        Expr: Eval<M>,
                        [u8; M]: Default,
                    {
                    }
                ),
                parse_quote!(
                    impl<const M: usize> Size<M> for Lit where [u16; M]: Default {}
                ),
            ],
            Respell::Any,
        );
        assert_eq!(got[0], vec!["[u8;N]:Default", "[u16;3]:Default"]);
    }

    #[test]
    fn a_premise_on_an_inline_bounded_parameter_joins_its_bounds() {
        let mut im: ItemImpl = parse_quote!(
            impl<'a: 'static, 'b, T: Clone, U> Tr<'b, T, U> for A<'a> where U: Copy {}
        );
        let add = vec![
            parse_quote!(T: Default),
            parse_quote!(U: Debug),
            parse_quote!(T: Clone),
            parse_quote!('a: 'b),
            parse_quote!(for<'x> &'x T: Debug),
        ];
        assert!(add_premises(&mut im, add));
        let got: String = spelling(&im).split_whitespace().collect();
        assert_eq!(
            got,
            "impl<'a:'static+'b,'b,T:Clone+Default,U>Tr<'b,T,U>forA<'a>\
             whereU:Copy,U:Debug,for<'x>&'xT:Debug{}"
        );
        assert!(!add_premises(&mut im, vec![parse_quote!(T: Default)]));
    }

    #[test]
    fn a_growing_cycle_stops() {
        let got = run(
            &[
                parse_quote!(
                    impl<T> Eval<T> for Expr where Term: Size<Vec<T>> {}
                ),
                parse_quote!(
                    impl<T> Size<T> for Term
                    where
                        Expr: Eval<T>,
                        T: Clone,
                    {
                    }
                ),
            ],
            Respell::Any,
        );
        // Every lap wraps one more `Vec`; the walk gives up after `2n + 2` bounds.
        assert!(got[0].len() <= 6, "{:?}", got[0]);
        assert_eq!(got[0][0], "Vec<T>:Clone");
    }

    /// Whether the by-name pass may copy premise `p` of `impls[j]` into `impls[i]`.
    fn carries(impls: &[ItemImpl], i: usize, j: usize, p: WherePredicate) -> bool {
        let refs: Vec<&ItemImpl> = impls.iter().collect();
        SameNames::new(&refs, &edges_by_head(&refs)).carries(i, j, &p)
    }

    #[test]
    fn a_premise_is_copied_by_name_only_where_the_bounds_map_its_parameters_to_themselves() {
        let impls: Vec<ItemImpl> = vec![
            parse_quote!(
                impl<T> Tr for A<T>
                where
                    B<u8>: Tr,
                    T: Clone,
                {
                }
            ),
            parse_quote!(impl Tr for B<u8> {}),
            parse_quote!(
                impl<T> Tr for B<(T, u16)> where A<u16>: Tr {}
            ),
            parse_quote!(
                impl<T> Tr for C<T> where D<T>: Tr {}
            ),
            parse_quote!(
                impl<T> Tr for D<T> where E<T>: Tr {}
            ),
            parse_quote!(
                impl<T, U> Tr for E<T>
                where
                    C<T>: Tr,
                    T: Clone,
                    U: Copy,
                {
                }
            ),
        ];
        // `A<u16>` maps `A`'s `T` to `u16`.
        assert!(!carries(&impls, 2, 0, parse_quote!(T: Clone)));
        // `D<T>` then `E<T>`: `T` stays `T` along the way.
        assert!(carries(&impls, 3, 5, parse_quote!(T: Clone)));
        assert!(carries(&impls, 3, 5, parse_quote!(for<'a> &'a T: Clone)));
        // A premise naming no parameter means the same everywhere.
        assert!(carries(&impls, 3, 5, parse_quote!(u8: Clone)));
        // No bound leads from `E` back to `A`.
        assert!(!carries(&impls, 0, 5, parse_quote!(T: Clone)));
        // `U` is `E`'s parameter; `C` does not declare it.
        assert!(!carries(&impls, 3, 5, parse_quote!(U: Copy)));
    }

    #[test]
    fn a_name_the_receiver_declares_but_the_source_does_not_is_not_copied() {
        let impls: Vec<ItemImpl> = vec![
            parse_quote!(
                impl<T, Leaf> Tr for A<T, Leaf> where B<T>: Tr {}
            ),
            parse_quote!(
                impl<T> Tr for B<T>
                where
                    A<T, u8>: Tr,
                    Leaf: Clone,
                {
                }
            ),
        ];
        assert!(!carries(&impls, 0, 1, parse_quote!(Leaf: Clone)));
    }

    #[test]
    fn a_header_spelled_as_the_bound_maps_its_parameters_to_themselves() {
        let impls: Vec<ItemImpl> = vec![
            parse_quote!(
                impl<T> Tr for A<fn(T)> where B<fn(T)>: Tr {}
            ),
            parse_quote!(
                impl<T> Tr for B<fn(T)>
                where
                    A<fn(T)>: Tr,
                    T: Clone,
                {
                }
            ),
        ];
        assert!(carries(&impls, 0, 1, parse_quote!(T: Clone)));
    }
}
