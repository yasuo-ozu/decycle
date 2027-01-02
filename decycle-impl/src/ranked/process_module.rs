use crate::generics_fmt::type_const_idents;
use crate::helper::{ranked_target, type_head_ident, Target};
use crate::names::{use_leaves, UseLeaf};
use proc_macro2::Span;
use proc_macro2::TokenStream;
use proc_macro_error::*;
use std::collections::{HashMap, HashSet};
use syn::spanned::Spanned;
use syn::*;
use template_quote::quote;

/// Reject a path with two or more leading `super`s. `finalize` re-emits items inside nested
/// modules, which changes what `super::super` points at. A single `super::` is fine.
fn check_no_deep_super_paths(contents: &[Item]) {
    use syn::visit::Visit;
    struct Visitor;
    impl<'ast> Visit<'ast> for Visitor {
        fn visit_path(&mut self, path: &'ast Path) {
            if path.leading_colon.is_none() {
                let super_count = path
                    .segments
                    .iter()
                    .take_while(|seg| seg.ident == "super")
                    .count();
                if super_count >= 2 {
                    abort!(
                        path,
                        "paths with multiple super segments are not supported inside #[decycle] modules; use crate::-rooted paths"
                    );
                }
            }
            syn::visit::visit_path(self, path);
        }
    }
    let mut visitor = Visitor;
    for item in contents {
        visitor.visit_item(item);
    }
}

/// `(original, alias)` for each `use path::T as R;` in a `#[decycle] use` item. A plain
/// `use path::T;` needs no entry.
fn collect_trait_renames(item: &ItemUse) -> Vec<(Ident, Ident)> {
    use_leaves(&item.tree)
        .into_iter()
        .filter_map(|leaf| match leaf {
            UseLeaf::Rename { original, local } => Some((original.clone(), local.clone())),
            _ => None,
        })
        .collect()
}

pub(crate) fn is_local_impl_bound_target(ty: &Type, impl_type_params: &HashSet<Ident>) -> bool {
    let Type::Path(TypePath { qself: None, path }) = ty else {
        return false;
    };
    if path.segments.len() != 1 {
        return false;
    }
    let ident = &path.segments[0].ident;
    ident == "Self" || impl_type_params.contains(ident)
}

/// Does `im` implement a routed trait, spelled bare or with `self::`?
fn impls_routed_trait(im: &ItemImpl, all_traits: &HashSet<Ident>) -> bool {
    im.trait_
        .as_ref()
        .and_then(|(_, trait_path, _)| crate::names::bare_ident(trait_path))
        .is_some_and(|ident| all_traits.contains(ident))
}

/// Rewrite `impl Tr for self::Term` to `impl Tr for Term`, the spelling cycle members match by.
/// Skipped if the bare name is one of the impl's type parameters, which would shadow it.
fn bare_self_type(im: &mut ItemImpl) {
    let Type::Path(TypePath { qself: None, path }) = &mut *im.self_ty else {
        return;
    };
    let mut bare = path.clone();
    crate::names::strip_leading_self(&mut bare);
    let shadowed = bare.segments.len() == 1
        && im
            .generics
            .type_params()
            .any(|t| t.ident == bare.segments[0].ident);
    if !shadowed {
        *path = bare;
    }
}

/// Is `ty` a qualified path (`crate::m::Term`, `super::Term`, `::dep::Term`), not a bare name or
/// `self::` name? Such a self type is the opt-out.
fn self_ty_spelled_by_path(ty: &Type) -> bool {
    let Type::Path(TypePath { qself: None, path }) = ty else {
        return false;
    };
    crate::names::bare_ident(path).is_none()
}

fn has_assoc_constraints(path: &Path) -> bool {
    let Some(last_segment) = path.segments.last() else {
        return false;
    };
    let PathArguments::AngleBracketed(args) = &last_segment.arguments else {
        return false;
    };
    args.args.iter().any(|arg| {
        matches!(
            arg,
            GenericArgument::AssocType(_)
                | GenericArgument::AssocConst(_)
                | GenericArgument::Constraint(_)
        )
    })
}

/// Help text naming exactly what `is_local_impl_bound_target` accepts: `Self` or one of this
/// impl's type parameters. A module-local struct is not accepted.
fn local_types_help_message(impl_type_params: &HashSet<Ident>) -> String {
    if impl_type_params.is_empty() {
        return "use `Self` or one of this `impl`'s own type parameters".to_owned();
    }
    let mut params: Vec<&Ident> = impl_type_params.iter().collect();
    params.sort_by_key(|ident| ident.to_string());
    let types = params
        .iter()
        .map(|ident| format!("`{ident}`"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("use `Self` or one of this `impl`'s own type parameters, such as {types}")
}

fn validate_impl_where_bounds(
    item_impl: &ItemImpl,
    all_traits: &HashSet<Ident>,
    cycle_self_heads: &HashSet<Ident>,
) {
    let impl_type_params = crate::names::type_param_idents(&item_impl.generics);

    let Some(where_clause) = &item_impl.generics.where_clause else {
        return;
    };

    for pred in &where_clause.predicates {
        let WherePredicate::Type(PredicateType {
            bounded_ty, bounds, ..
        }) = pred
        else {
            continue;
        };
        if is_local_impl_bound_target(bounded_ty, &impl_type_params) {
            continue;
        }
        for bound in bounds {
            let TypeParamBound::Trait(TraitBound { path, .. }) = bound else {
                continue;
            };
            let mut path = path.clone();
            let was_self_qualified = path.segments.len() > 1;
            crate::names::strip_leading_self(&mut path);
            // Only a single segment (after stripping `self::`) names a #[decycle] trait. A
            // qualified path (`super::Foo`, `crate::m::Foo`, `::Foo`) is the documented way to
            // bound a foreign type by the original, unranked trait. It is not flagged.
            if path.leading_colon.is_some() || path.segments.len() != 1 {
                continue;
            }
            let last_segment = &path.segments[0];
            if all_traits.contains(&last_segment.ident) {
                // `X: Tr` is rank-lowered to `X: TrRanked<Rank>`. That resolves only if `X`'s head
                // has a ranked impl here: a cycle self type such as `Right` or `Wrap<&A>`. Such a
                // target is fully handled even with associated-type bindings: `Span = X` carries
                // over as `Stmt<S>: TrRanked<Rank, Span = X>`.
                //
                // Precondition (not enforced): an impl generic that appears in no field or self
                // type must be pinned by a binding on a non-member target, e.g. through a
                // supertrait alias that is not a decycle trait. The floor drops cycle premises,
                // so a param pinned only through them hits E0207 at rank `()`.
                //
                // The head is matched by its bare (or `self::`) name. `crate::other::Stmt` is a
                // different item from the local `Stmt`.
                let head_ok = ranked_target(bounded_ty, cycle_self_heads, &impl_type_params)
                    == Some(Target::Member);
                // Checked before the next abort, so a bound with associated-type constraints
                // gets the more specific message.
                if has_assoc_constraints(&path) && !head_ok {
                    let help_message = local_types_help_message(&impl_type_params);
                    abort!(
                        path,
                        "associated-type constraints in #[decycle] impl where-clauses are only supported on `Self` or the impl's own type parameters";
                        help = bounded_ty.span() => "{}", help_message
                    );
                }
                // A bare bound on a non-member head is a premise on the original trait, not an
                // edge. It is kept unlowered, so it needs no abort.
                //
                // A `self::` bound is always treated as cyclic and rank-lowered. On a head with
                // no ranked impl that cannot be proved, so reject it here with a clear message.
                if !head_ok && was_self_qualified {
                    abort!(
                        bounded_ty,
                        "decycle: this cyclic bound's target is not a type the ranked engine can rank-lower — its head is a container or non-cycle type (e.g. `Box<Stmt>`), so the ranked chain has no floor impl to descend through";
                        help = "use `#[decycle(structural)]` (it forwards a wrapped bound via a blanket `impl<T: Tr> Tr for Box<T>`), spell the trait bare to state the bound as a premise on the original trait, or bound a bare cycle type instead"
                    );
                }
            }
        }
    }
}

/// Is `pred` a ranked-engine edge? That is a bound naming a routed trait (bare or `self::`) on a
/// target the rank chain descends.
///
/// `routed_traits` holds all routed traits, since a cross-trait edge is stripped like an own-trait
/// one. `participants` are the heads of the impls the engine takes over. A bare bound on any other
/// target (`u8: Tr`, `crate::other::Leaf: Tr`, or `crate::p1::B: Tr` for an imported member `B`)
/// is a premise, not an edge, and must be shared. Otherwise a sibling cannot prove what the rank
/// chain needs, and recursion past the floor panics.
///
/// This is `finalize`'s test (`helper::ranked_target`), so an edge here is an edge there.
fn is_ranked_edge(
    im: &ItemImpl,
    pred: &WherePredicate,
    routed_traits: &HashSet<Ident>,
    participants: &HashSet<Ident>,
) -> bool {
    is_bare_trait_pred(pred, routed_traits)
        && targets_participant(
            pred,
            participants,
            &crate::names::type_param_idents(&im.generics),
        )
}

/// Does the predicate have a bound naming any routed trait, bare or with `self::`? Any routed
/// trait counts, not just the group's own: a cross-trait `X: Tr2` is stripped the same way.
fn is_bare_trait_pred(pred: &WherePredicate, routed_traits: &HashSet<Ident>) -> bool {
    let WherePredicate::Type(pt) = pred else {
        return false;
    };
    pt.bounds
        .iter()
        .any(|b| crate::names::is_routed_bound(b, routed_traits))
}

/// Does the ranked chain descend the predicate's bounded type? True for `Self`, an impl type
/// parameter, a participant head named bare, or a wrapper naming a participant by its bare name.
/// This is the test of `finalize::remove_cyclic_bounds`.
fn targets_participant(
    pred: &WherePredicate,
    heads: &HashSet<Ident>,
    params: &HashSet<Ident>,
) -> bool {
    let WherePredicate::Type(pt) = pred else {
        return false;
    };
    ranked_target(&pt.bounded_ty, heads, params).is_some()
}

/// How many bounds deep `ranked_cycle_edges` follows the bounds a reached impl puts on its own
/// parameters.
const PARAMETER_DEPTH: usize = 8;

/// The cyclic bounds of `im`: each edge naming a routed trait on an adopted head, with the impls
/// that may discharge it. `Self` is `im`'s self type. A bound on one of `im`'s type parameters
/// names no particular impl, so it is not included.
///
/// A bound on one of the reached impl's own type parameters is followed, in `im`'s terms. With
/// `impl<T, X: Size<T>> Size<T> for Keep<X>`, the bound `Keep<Term>: Size<T>` also reaches `Term`
/// (`Term: Size<T>`), so `Term`'s premises reach `im` as they do in plain Rust. Each such bound is
/// only an edge here, for sharing premises along: it is never added to `im` (a bound on a member
/// on the public trait would be the cycle again). A bound that names `im`'s own parameter, `Self`,
/// or no type the module implements is not followed. The walk stops after `PARAMETER_DEPTH`
/// bounds, as the premises stop after `2n + 2` (`premise_flow`).
fn ranked_cycle_edges(
    im: &ItemImpl,
    impls: &[&ItemImpl],
    all_traits: &HashSet<Ident>,
    adopted_heads: &HashSet<Ident>,
    is_edge: &dyn Fn(&ItemImpl, &WherePredicate) -> bool,
) -> Vec<crate::premise_flow::CycleEdge> {
    let type_params = crate::names::type_param_idents(&im.generics);
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for pred in im
        .generics
        .where_clause
        .iter()
        .flat_map(|wc| &wc.predicates)
    {
        let WherePredicate::Type(pt) = pred else {
            continue;
        };
        if !is_edge(im, pred) {
            continue;
        }
        let target = match &pt.bounded_ty {
            Type::Path(TypePath { qself: None, path }) if path.is_ident("Self") => {
                (*im.self_ty).clone()
            }
            other => other.clone(),
        };
        if ranked_target(&target, adopted_heads, &type_params) != Some(Target::Member) {
            continue;
        }
        let mut resolved = pt.clone();
        resolved.bounded_ty = target.clone();
        for bound in &pt.bounds {
            let TypeParamBound::Trait(tb) = bound else {
                continue;
            };
            if !crate::names::bare_ident(&tb.path).is_some_and(|t| all_traits.contains(t)) {
                continue;
            }
            out.push(crate::premise_flow::CycleEdge::new(
                target.clone(),
                pt,
                tb,
                impls,
            ));
            let walk = ParameterWalk {
                im,
                impls,
                all_traits,
                adopted_heads,
                type_params: &type_params,
                is_edge,
            };
            walk.follow(&resolved, tb, 0, &mut seen, &mut out);
        }
    }
    out
}

/// What `ranked_cycle_edges` follows the reached impls' parameter bounds against.
struct ParameterWalk<'a> {
    im: &'a ItemImpl,
    impls: &'a [&'a ItemImpl],
    all_traits: &'a HashSet<Ident>,
    adopted_heads: &'a HashSet<Ident>,
    type_params: &'a HashSet<Ident>,
    is_edge: &'a dyn Fn(&ItemImpl, &WherePredicate) -> bool,
}

impl ParameterWalk<'_> {
    /// Add to `out` an edge for each bound that the impls reached by `tb` on `pt` put on their own
    /// parameters, in `im`'s terms, and follow those in turn. A bound on a wrapper without a member
    /// head (a tuple) is no edge, since no impl is found by its head, but it is followed through
    /// the impl matching it. `seen` holds the bounds already followed.
    fn follow(
        &self,
        pt: &PredicateType,
        tb: &TraitBound,
        depth: usize,
        seen: &mut HashSet<String>,
        out: &mut Vec<crate::premise_flow::CycleEdge>,
    ) {
        if depth >= PARAMETER_DEPTH {
            return;
        }
        for q in crate::premise_flow::parameter_demands(self.im, pt, tb, self.impls) {
            if !(self.is_edge)(self.im, &WherePredicate::Type(q.clone())) {
                continue;
            }
            let member = match ranked_target(&q.bounded_ty, self.adopted_heads, self.type_params) {
                Some(Target::Member) => true,
                Some(Target::Wrapper) => false,
                _ => continue,
            };
            for bound in &q.bounds {
                let TypeParamBound::Trait(qtb) = bound else {
                    continue;
                };
                if !crate::names::bare_ident(&qtb.path).is_some_and(|t| self.all_traits.contains(t))
                {
                    continue;
                }
                let key = format!("{}|{}", quote!(#{&q.bounded_ty}), quote!(#qtb));
                if !seen.insert(key) {
                    continue;
                }
                if member {
                    out.push(crate::premise_flow::CycleEdge::new(
                        q.bounded_ty.clone(),
                        &q,
                        qtb,
                        self.impls,
                    ));
                }
                self.follow(&q, qtb, depth + 1, seen, out);
            }
        }
    }
}

/// In the bounded types of `im`'s where-predicates, spell each bare name in `renamed` as
/// `self::Name`, unless one of `im`'s generic parameters shadows it.
fn spell_renamed_relative(im: &mut ItemImpl, renamed: &HashSet<Ident>) {
    use syn::visit_mut::VisitMut;
    struct Spell<'a> {
        renamed: &'a HashSet<Ident>,
    }
    impl VisitMut for Spell<'_> {
        fn visit_type_path_mut(&mut self, tp: &mut TypePath) {
            if tp.qself.is_none()
                && tp.path.leading_colon.is_none()
                && tp.path.segments.len() == 1
                && self.renamed.contains(&tp.path.segments[0].ident)
            {
                let span = tp.path.segments[0].ident.span();
                tp.path
                    .segments
                    .insert(0, PathSegment::from(Ident::new("self", span)));
            }
            syn::visit_mut::visit_type_path_mut(self, tp);
        }
    }
    let shadowed: HashSet<Ident> = type_const_idents(&im.generics).into_iter().collect();
    let renamed: HashSet<Ident> = renamed.difference(&shadowed).cloned().collect();
    if let Some(wc) = &mut im.generics.where_clause {
        for pred in wc.predicates.iter_mut() {
            if let WherePredicate::Type(pt) = pred {
                Spell { renamed: &renamed }.visit_type_mut(&mut pt.bounded_ty);
            }
        }
    }
}

/// For each impl of one routed trait, the siblings whose premises it may inherit in the by-name
/// pass of `crate::premise_flow`.
///
/// `members` are the adopted impls of `trait_ident`. `sources[i]` lists the members reachable
/// from member `i` over the trait's cyclic-bound edges. In one cycle every member reaches every
/// other. An impl with no path to a sibling inherits nothing from it.
///
/// An edge is a bound naming `trait_ident` (bare or `self::`) whose target's head is another
/// member's head, read by `helper::ranked_target` as everywhere else. Nodes are keyed by head
/// ident, as elsewhere in the engine, so `impl Tr for A<u8>` and `impl Tr for A<i32>` share a
/// node. A target that is `Self` or an impl type parameter adds no edge.
fn sharing_sources(members: &[&ItemImpl], trait_ident: &Ident) -> Vec<Vec<usize>> {
    // A self type with no head (`&A`, `(A, B)`) gets a key no bound can name.
    let keys: Vec<String> = members
        .iter()
        .enumerate()
        .map(|(i, im)| {
            crate::names::local_type_head_ident(&im.self_ty)
                .map(|id| id.to_string())
                .unwrap_or_else(|| format!("#unheaded_{i}"))
        })
        .collect();
    let member_heads: HashSet<&String> = keys.iter().collect();
    let head_idents: HashSet<Ident> = members
        .iter()
        .filter_map(|im| crate::names::local_type_head_ident(&im.self_ty))
        .collect();
    let mut edges: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for (i, im) in members.iter().enumerate() {
        let impl_type_params = crate::names::type_param_idents(&im.generics);
        for pt in crate::names::type_predicates(&im.generics) {
            let names_this_trait = pt.bounds.iter().any(|b| {
                matches!(b, TypeParamBound::Trait(TraitBound { path, .. })
                    if crate::names::bare_ident(path) == Some(trait_ident))
            });
            if !names_this_trait {
                continue;
            }
            // Peeling already ran, so the bound's head names the member it obligates. Only a bare
            // (or `self::`) name counts: `crate::other::B: Tr` is not the local member `B`.
            if ranked_target(&pt.bounded_ty, &head_idents, &impl_type_params)
                != Some(Target::Member)
            {
                continue;
            }
            let Some(head) = crate::names::local_type_head_ident(&pt.bounded_ty) else {
                continue;
            };
            let edge = (keys[i].clone(), head.to_string());
            if seen.insert(edge.clone()) {
                edges.push(edge);
            }
        }
    }
    let mut names: Vec<String> = member_heads.iter().map(|s| s.to_string()).collect();
    names.sort();
    let position = |name: &String| {
        names
            .binary_search(name)
            .expect("every key and every edge endpoint is a node")
    };
    use safegraph::graph::Graph as _;
    let mut graph = safegraph::VecGraph::default();
    graph.scope_mut(|mut ctx| {
        let index: HashMap<&String, _> = names
            .iter()
            .map(|name| {
                let ix = ctx
                    .insert_node(name.clone())
                    .expect("insertion into a VecGraph cannot fail");
                (name, ix)
            })
            .collect();
        for (from, to) in &edges {
            ctx.insert_edge((), [index[from], index[to]])
                .expect("both endpoints are nodes");
        }
    });
    let reach = crate::graph::reachable(&graph);
    (0..members.len())
        .map(|i| {
            let reachable = &reach[position(&keys[i])];
            (0..members.len())
                .filter(|j| *j != i && reachable.contains(&position(&keys[*j])))
                .collect()
        })
        .collect()
}

/// The error for `recurse_level = 0`, which every ranked entry point gives, the attribute too.
const RECURSE_LEVEL_ZERO: &str = "recurse_level must be at least 1: at level 0 the delegating \
     impl would dispatch straight to the rank floor";

/// The output for `recurse_level = 0`: the error, and `module` as given, its markers taken, so that
/// code that uses its items gets no follow-on errors. Given level 0, the engine would compile, and
/// panic at the floor on the first call.
fn recurse_level_zero(module: ItemMod, decycle: &Path) -> TokenStream {
    let err = syn::Error::new(Span::call_site(), RECURSE_LEVEL_ZERO).to_compile_error();
    let module = crate::markers::without_markers(module, decycle);
    quote! { #err #module }
}

/// Apply the ranked `#[decycle]` transformation to `module`, programmatically.
///
/// `decycle` is the path to the decycle crate; its first segment is used to recognise
/// `#[<crate>::decycle]` on inner items. `recurse_level` sets the compile-time depth, and must be
/// at least 1: with 0 the result is a compile error, with the module as given (its markers taken).
/// `support_infinite_cycle` picks the runtime re-entry registry (unbounded depth) over a fixed
/// floor. For macro authors; most users should use the attribute.
pub fn process_module(
    module: ItemMod,
    decycle: &Path,
    recurse_level: usize,
    support_infinite_cycle: bool,
) -> TokenStream {
    process_module_inner(module, None, decycle, recurse_level, support_infinite_cycle)
}

/// `process_module` for `#[decycle(module = path)]`.
///
/// `module_path` must be absolute (`crate::..`, `$crate::..` or `::..`), have no generic
/// arguments, and end in the module's name; otherwise this aborts. The cycle is solved on the
/// module as written. Then each re-emitted item (including opt-out impls) has its bare or
/// `self::` names of module types and traits spelled `<module_path>::X`, so an `#[announce]` on
/// it sees only absolute paths. A check that `module_path` names this module is emitted into it.
/// A bound `<module_path>::C: Tr` that must overflow, because `C`'s impl leads back to it, is
/// reported at the bound.
pub fn process_module_at(
    module: ItemMod,
    module_path: &Path,
    decycle: &Path,
    recurse_level: usize,
    support_infinite_cycle: bool,
) -> TokenStream {
    process_module_inner(
        module,
        Some(module_path),
        decycle,
        recurse_level,
        support_infinite_cycle,
    )
}

/// [`process_module`], with the cycle taken from `graph` instead of from the module's spelling.
///
/// `graph` comes from [`crate::analysis::analyze_items`], usually over this module's items. The
/// impl of each `in_module = true` node is rewritten before the engine runs. An impl is found by
/// its whole header: its generic parameters, self type and trait equal the node's, token for token.
/// Its trait is spelled bare, and so are its self type and each node type in their arguments, when
/// they are written `self::X` (below). Its where clause is replaced by the node's where clause (its
/// premises) and one bound for each node the impl's node has an edge to. For an `in_module = false`
/// node, the bound is copied as the graph holds it, under its `for<..>` binder if it has one. For
/// an `in_module = true` node, it is that impl's self type and trait, as written: `analyze_items`
/// makes such an edge only for a bound spelled as them. Either way the trait is spelled bare, and
/// so is each node type written `self::X`, wherever it is in the bound (`[Box<self::Value<S>>; 2]`
/// is written `[Box<Value<S>>; 2]`): no argument is put in or taken out. A `Self` in a bound or in
/// the trait's arguments is written as the impl's self type. When that type leaves a lifetime out
/// (`Sub<'_>`, `Leaf<&u8>`), which a where clause cannot, the lifetime is named in the header
/// first (`impl<'__decycle_self_0> Tr for Sub<'__decycle_self_0>`). Each bound is located at the
/// impl's `where` (its self type when it has none), so a diagnostic about it points into that
/// impl. The impl's own where clause is not read. A node with `in_module = false` is never matched
/// to an impl, even when it has the header of one. An impl of the module for a type that is not a
/// path (`(X, Y)`, `&'x X`) is no node, but when its trait is a node's, that trait is spelled bare
/// too, so the engine reads the wrapper as it reads one in a plain module. Other items stay as
/// written.
///
/// A node type is spelled bare only when it is written bare or `self::X`. Any other path is left as
/// written, in the header and in the bounds: `crate::ast::Expr` stays so even in `mod ast`, and
/// `crate::other::Leaf` stays so even when the module has a `Leaf` of its own. Where a path leads
/// cannot be seen from inside the module, so it is not guessed. The engine reads such a type as no
/// cycle member, so its impl is emitted as written. That is right off a cycle, and for a wrapper on
/// one (`impl<T: Tr> Tr for ::std::boxed::Box<T>`). An impl on a cycle of the graph whose self type
/// is spelled by a path is a compile error at that self type, which says to spell the module's own
/// types bare or `self::X`: the engine would leave it out of the cycle, and rustc would overflow
/// (`E0275`).
///
/// Limits:
/// - two node types spelled bare with one last segment (`Stmt` and `self::Stmt`) are a compile
///   error, and so is a bare spelling that would name a type parameter of the impl it is written
///   into;
/// - each node's trait, and the trait of each bound written, must be routed in the module by its
///   last segment, with `#[decycle] trait` or `#[decycle] use`, and that name must be the trait. A
///   trait spelled bare or `self::Tr` is spelled by that name already. Any other path must be
///   routed by a `#[decycle] use` of the same path, or by a `#[decycle] use` under another name,
///   such as a trampoline announced with `macro_name`
///   (`#[decycle] use ::syan::__tramp_Parse as Parse;`), which is taken for any trait of that
///   name, spelled by its own path or by a re-export, unless the module declares a trait of that
///   name itself. A `use` without `#[decycle]` that binds the name to another path
///   (`use crate::a::Tr;` for the trait `crate::b::Tr`) is a compile error, since the name then
///   means that other trait; a glob `use` is not seen. A path to the module's own trait through the
///   crate (`crate::ast::Tr` in `mod ast`) is not taken for it: spell it `Tr` or `self::Tr`.
///   Otherwise the result is a compile error that says so. Two node traits with one last segment
///   are a compile error too;
/// - premises are copied as written. A premise that names a routed trait bare, on a type the
///   engine takes part in the cycle, is read by the engine as a cycle bound;
/// - a bound on a type parameter is copied as written too, inline or in the where clause. When it
///   spells a node's trait by path (`impl<T: crate::m::Tr> crate::m::Tr for Wrap<T>`), the engine
///   reads it as an opt-out, and this engine fails with `E0275`. Spell such a bound bare
///   (`impl<T: Tr> crate::m::Tr for Wrap<T>`);
/// - the engine reads the cycle from the node types a bound names. A bound on a projection that
///   names none (`<Alias as Proj>::Y: Tr`, with `Y = Stmt`) is no cycle bound to it, even when a
///   custom `peel` gives `Stmt` for it, and the cycle fails with `E0275`. One whose own type names
///   a node type (`<Wrap<Stmt> as Proj>::Y: Tr`) works;
/// - impls with one whole header (one per `#[cfg]`, say) take the `in_module = true` nodes of that
///   header in order, as `analyze_items` makes them, or all take its one node. Two or more such
///   nodes and another number of such impls are a compile error, and so is an `in_module = true`
///   node whose header no impl has (one changed after the graph was built, say);
/// - a hand-built graph with a node with an empty self type or trait, a node with
///   `in_module = true` whose self type is not a path, or a node written as a bound that does not
///   parse as a where predicate (a `Type::Verbatim` of other tokens, say) is a compile error. An
///   edge to an `in_module = true` node writes that impl's self type and trait as they are, so add
///   one by hand only for a bound spelled as them;
/// - there is no `module = path` form.
///
/// Each of these compile errors comes with the module as given, its `#[decycle]` markers taken, so
/// the code that uses its items gets no follow-on errors. The impls of the nodes keep only their
/// premises in their where clauses there, so the cycle the engine did not take over does not
/// overflow (`E0275`) on top.
pub fn process_module_with_graph(
    module: ItemMod,
    graph: &crate::analysis::Graph,
    decycle: &Path,
    recurse_level: usize,
    support_infinite_cycle: bool,
) -> TokenStream {
    if recurse_level == 0 {
        return recurse_level_zero(module, decycle);
    }
    match crate::analysis::rebuild(module, graph, decycle) {
        Ok(module) => process_module(module, decycle, recurse_level, support_infinite_cycle),
        Err(out) => out,
    }
}

fn process_module_inner(
    mut module: ItemMod,
    module_path: Option<&Path>,
    decycle: &Path,
    recurse_level: usize,
    support_infinite_cycle: bool,
) -> TokenStream {
    if recurse_level == 0 {
        return recurse_level_zero(module, decycle);
    }
    // Read a type passed as a `$t:ty` fragment as the same tokens written out, in every pass.
    for item in module.content.iter_mut().flat_map(|(_, items)| items) {
        if let Item::Impl(im) = item {
            crate::names::ungroup_impl_header(im);
        }
    }
    // Under `module = path`, the cycle is solved on the module as written, and re-emitted items
    // are qualified only on output.
    let scope = module_path.map(|path| crate::module_path::ModuleScope::new(path, &module));
    let qualify = |item: &Item| match &scope {
        Some(scope) => scope.qualify_item(item),
        None => item.clone(),
    };
    let path_check = scope.as_ref().map(|scope| scope.path_check());
    // Value-level generic growth: no engine can break it. Checked here, before the markers it
    // needs are stripped. Reported after `set_dummy` installs the stripped module; otherwise the
    // fallback adds a spurious "cannot find attribute `decycle`".
    let growth = crate::growth::check_value_generic_growth(&module, decycle);
    // A bound on a cycle member's associated type: no engine can break it either. Read before the
    // markers are taken, and reported after the dummy is installed, as growth is.
    let projections = crate::member_projection::check(&module, decycle);
    let contents = &mut module
        .content
        .as_mut()
        .unwrap_or_else(|| abort!(&module.semi, "needs content"))
        .1;
    // Used to match `#[<crate>::decycle]` on inner items.
    let decycle_crate = &decycle.segments.first().unwrap().ident;
    let (mut traits, mut working_list, mut renames) = (Vec::new(), Vec::new(), Vec::new());
    for marked in crate::markers::take_marked(contents, decycle_crate) {
        match marked {
            crate::markers::Marked::Trait(item_trait) => traits.push(item_trait.clone()),
            crate::markers::Marked::Use(item_use, names) => {
                working_list.extend(names.iter().map(crate::ident_to_path));
                renames.extend(collect_trait_renames(item_use));
            }
        }
    }
    let all_traits: HashSet<Ident> = working_list
        .iter()
        .filter_map(|path| path.segments.last().map(|seg| seg.ident.clone()))
        .chain(traits.iter().map(|ItemTrait { ident, .. }| ident.clone()))
        .collect();
    proc_macro_error::set_dummy(quote! {
        #{&module.vis} #{&module.unsafety} mod #{&module.ident} {
            #(for content in contents.iter()) { #{qualify(content)} }
            #path_check
        }
    });
    // The fallback when an opt-out bound closes a cycle (`crate::ranked::opt_out`). It drops the
    // routed traits' global bounds, so the impls do not overflow and the reported errors stand
    // alone. Only `module = path` reports this, and only when no module attribute can remove the
    // module (an off `#[cfg]` must still compile).
    let check_opt_outs =
        scope.is_some() && module.attrs.iter().all(crate::ranked::opt_out::is_inert);
    let quiet_dummy = check_opt_outs.then(|| {
        quote! {
            #{&module.vis} #{&module.unsafety} mod #{&module.ident} {
                #(for content in contents.iter()) {
                    #{crate::ranked::opt_out::quiet(qualify(content), &all_traits)}
                }
                #path_check
            }
        }
    });
    if let Err(e) = growth {
        abort!(e.span(), "{}", e);
    }
    if !projections.rejected.is_empty() {
        // The fallback has neither the rejected bounds nor the cyclic ones, so its impls do not
        // lead back to each other, and the errors stand alone.
        proc_macro_error::set_dummy(quote! {
            #{&module.vis} #{&module.unsafety} mod #{&module.ident} {
                #(for content in projections.quiet(contents)) { #{qualify(&content)} }
                #path_check
            }
        });
        for r in &projections.rejected {
            emit_error!(r.at, "{}", r.message; help = "{}", r.help);
        }
        abort_if_dirty();
    }
    for item in contents.iter() {
        match item {
            Item::Mod(item_mod) => {
                crate::markers::check_submodule(item_mod, decycle_crate);
            }
            // A `macro_rules!` definition adds no item the rewrite must see. It is re-emitted
            // before the helper modules, so its textual scope still covers them. Any other macro
            // call may expand to impls or traits decycle cannot see.
            Item::Macro(m) if m.mac.path.is_ident("macro_rules") => (),
            Item::Macro(_) => abort!(&item, "macro is not supported in #[decycle] module"),
            _ => (),
        }
    }
    check_no_deep_super_paths(contents);
    if traits.is_empty() && working_list.is_empty() {
        abort!(Span::call_site(), crate::NO_DECYCLE_TRAITS_MSG)
    }
    // Reject return-position `impl Trait` in a trait method. The re-entry fn-pointer type
    // `fn(..) -> impl Trait` cannot be named (E0562).
    for t in &traits {
        crate::finalize::check_no_impl_trait_output_in(t);
    }
    // Reject `async fn`. Its opaque future cannot pass through the rank rewrite, and rustc would
    // report a confusing E0308.
    for item in contents.iter() {
        if let Item::Impl(im) = item {
            for it in &im.items {
                if let ImplItem::Fn(f) = it {
                    if let Some(a) = &f.sig.asyncness {
                        abort!(
                            a,
                            "decycle: `async fn` in method `{}` of a #[decycle] cycle is not supported — its `impl Future` return can't be threaded through the rank rewrite", f.sig.ident;
                            help = "return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`) instead"
                        );
                    }
                }
            }
        }
    }
    // Reject `#[track_caller]` in an unbounded cycle. Re-entry calls a transmuted fn pointer,
    // which loses the caller location, so `Location::caller()` is wrong past the floor. A
    // silently wrong location is worse than a clear error.
    if support_infinite_cycle {
        for item in contents.iter() {
            if let Item::Impl(im) = item {
                for it in &im.items {
                    if let ImplItem::Fn(f) = it {
                        if let Some(a) = f.attrs.iter().find(|a| a.path().is_ident("track_caller"))
                        {
                            abort!(
                                a,
                                "decycle: `#[track_caller]` on method `{}` in an unbounded #[decycle] cycle is not supported — the re-entry fn-pointer indirection loses the caller location past the recursion floor", f.sig.ident;
                                help = "use `#[decycle(structural)]`, or set `support_infinite_cycle = false`"
                            );
                        }
                    }
                }
            }
        }
    }
    // Everything below matches cycle members by the bare self type.
    for item in contents.iter_mut() {
        if let Item::Impl(im) = item {
            if impls_routed_trait(im, &all_traits) {
                bare_self_type(im);
            }
        }
    }
    // The engine takes over impls of a bare routed trait for a bare self type. A qualified self
    // type (`impl Tr for crate::m::Term`) is the opt-out, like a qualified trait: the impl is
    // re-emitted as written.
    let adopts = |im: &ItemImpl| {
        impls_routed_trait(im, &all_traits) && !self_ty_spelled_by_path(&im.self_ty)
    };
    // Heads of the adopted impls' self types. Besides `Self` and impl type params, these are the
    // only heads a bare cyclic bound may target, since only they have ranked impls.
    let cycle_self_heads: HashSet<Ident> = contents
        .iter()
        .filter_map(|item| {
            let Item::Impl(im) = item else { return None };
            adopts(im).then(|| type_head_ident(&im.self_ty)).flatten()
        })
        .collect();
    // A type alias or `use .. as` rename may name a cycle member (`type L = B;`). In adopted
    // bounds it is spelled `self::L`, which `nesting` lifts. Then `peel` keeps no wrapper around
    // it and `finalize::wrapper` gives it no bridge, which would clash with the member's own
    // ranked impls (E0119).
    let renamed: HashSet<Ident> = contents
        .iter()
        .flat_map(|item| match item {
            Item::Type(t) => vec![t.ident.clone()],
            Item::Use(u) => use_leaves(&u.tree)
                .into_iter()
                .filter_map(|leaf| match leaf {
                    UseLeaf::Rename { local, .. } => Some(local.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        })
        .filter(|ident| !cycle_self_heads.contains(ident))
        .collect();
    if !renamed.is_empty() {
        for item in contents.iter_mut() {
            if let Item::Impl(im) = item {
                if adopts(im) {
                    spell_renamed_relative(im, &renamed);
                }
            }
        }
    }
    // Peel wrapped cyclic bounds (`Vec<Box<Stmt>>: Tr` to `Stmt: Tr`) before validating, so
    // validation rejects only heads that cannot be ranked. A wrapper that an adopted impl
    // implements is also kept whole.
    let adopted: Vec<ItemImpl> = contents
        .iter()
        .filter_map(|item| match item {
            Item::Impl(im) if adopts(im) => Some(im.clone()),
            _ => None,
        })
        .collect();
    let keep_whole = |ty: &Type, bound: &TypeParamBound| {
        crate::ranked::finalize::wrapper::shape_matches(&adopted, ty, bound)
    };
    let whole_demands = |ty: &Type, bound: &TypeParamBound| {
        crate::ranked::finalize::wrapper::kept_whole_demands(
            &adopted,
            ty,
            bound,
            &all_traits,
            &cycle_self_heads,
        )
    };
    for item in contents.iter_mut() {
        if let Item::Impl(im) = item {
            let impl_type_params = crate::names::type_param_idents(&im.generics);
            crate::ranked::peel::peel_cyclic_bounds(
                im,
                &all_traits,
                &cycle_self_heads,
                &|ty| is_local_impl_bound_target(ty, &impl_type_params),
                &keep_whole,
                &whole_demands,
            );
        }
    }
    for item in contents.iter() {
        if let Item::Impl(item_impl) = item {
            validate_impl_where_bounds(item_impl, &all_traits, &cycle_self_heads);
        }
    }
    // An opt-out bound naming an own type by path can close a cycle, which overflows in rustc on
    // the generated `…Ranked` traits. Report it at the bound, in the module's terms, with the
    // quiet fallback installed.
    if let (Some(scope), Some(quiet_dummy)) = (&scope, quiet_dummy) {
        let cycles =
            crate::ranked::opt_out::opt_out_cycles(contents, scope, &all_traits, recurse_level);
        if !cycles.is_empty() {
            proc_macro_error::set_dummy(quiet_dummy);
            for cycle in cycles {
                emit_error!(cycle.at, "{}", cycle.message; help = "{}", cycle.help);
            }
            abort_if_dirty();
        }
    }
    let (raw_contents, contents): (Vec<_>, Vec<_>) = contents
        .iter()
        .map(|content| {
            if let Item::Impl(
                item_impl @ ItemImpl {
                    trait_: Some(_), ..
                },
            ) = content
            {
                // A qualified trait path (`impl super::MyTrait for X`) is not flagged. It is the
                // documented way to implement the original, unranked trait for a foreign type.
                if adopts(item_impl) {
                    let mut normalized_impl = item_impl.clone();
                    let trait_path = &mut normalized_impl.trait_.as_mut().unwrap().1;
                    crate::names::strip_leading_self(trait_path);
                    return (None, Some(normalized_impl));
                }
            }
            (Some(content), None)
        })
        .fold(
            Default::default(),
            |(mut raw_contents, mut contents), (raw_content, content)| {
                raw_contents.extend(raw_content);
                contents.extend(content);
                (raw_contents, contents)
            },
        );
    let mut contents = contents;
    // Impls of one cyclic trait must prove each other's leaf premises, but only impls whose rank
    // chains reach each other. An acyclic impl, or a disjoint cycle, must not inherit them: `C<T>`
    // gaining `T: Clone` would reject valid code. Which impls reach which is computed here, on the
    // impls as written. The sharing runs after `defuse_nesting`.
    let by_name: Vec<(Vec<usize>, Vec<Vec<usize>>)> = {
        let impls: Vec<&ItemImpl> = contents.iter().collect();
        all_traits
            .iter()
            .filter_map(|trait_ident| {
                let is_member = |im: &ItemImpl| {
                    im.trait_.as_ref().is_some_and(|(_, path, _)| {
                        path.leading_colon.is_none()
                            && path.segments.len() == 1
                            && path.segments[0].ident == *trait_ident
                    })
                };
                let members: Vec<usize> =
                    (0..impls.len()).filter(|k| is_member(impls[*k])).collect();
                (members.len() >= 2).then(|| {
                    let group: Vec<&ItemImpl> = members.iter().map(|k| impls[*k]).collect();
                    let sources = sharing_sources(&group, trait_ident);
                    (members, sources)
                })
            })
            .collect()
    };
    // With `module = path`, a bound on one of the module's own types by a path (`crate::m::C: Tr`)
    // is the opt-out. It is a premise, but it is not shared: in a sibling it can lead back to that
    // sibling's own impl, and rustc overflows. The rename can lift such a path (`super::m::C`), so
    // these bounds are found here and read again at the same place after the rename.
    let opt_out_at: Vec<Vec<usize>> = contents
        .iter()
        .map(|im| {
            im.generics
                .where_clause
                .iter()
                .flat_map(|wc| &wc.predicates)
                .enumerate()
                .filter(|(_, pred)| {
                    is_bare_trait_pred(pred, &all_traits)
                        && matches!(pred, WherePredicate::Type(PredicateType {
                            bounded_ty: Type::Path(TypePath { qself: None, path }),
                            ..
                        }) if scope
                            .as_ref()
                            .is_some_and(|scope| scope.own_type_by_path(path).is_some()))
                })
                .map(|(k, _)| k)
                .collect()
        })
        .collect();

    // Only types this module defines. A foreign self type (`impl Tr for &str`) has one path only,
    // so it is not ambiguous and cannot be bound as `use self::…`.
    let local_types: HashSet<Ident> = raw_contents
        .iter()
        .filter_map(|item| match item {
            Item::Struct(it) => Some(it.ident.clone()),
            Item::Enum(it) => Some(it.ident.clone()),
            Item::Union(it) => Some(it.ident.clone()),
            Item::Type(it) => Some(it.ident.clone()),
            _ => None,
        })
        .collect();
    let local_cycle_heads: HashSet<Ident> = cycle_self_heads
        .intersection(&local_types)
        .cloned()
        .collect();
    // `finalize` re-emits the impls two modules deep. Fix the glob ambiguity and shifted relative
    // paths this causes.
    let alias_items = crate::ranked::nesting::defuse_nesting(
        &mut contents,
        &local_cycle_heads,
        &all_traits,
        &module.ident,
    );
    // Shared on the impls as `finalize` gets them, so a predicate is an edge or a premise exactly
    // as `finalize` reads it: both use `helper::ranked_target`, keyed on the heads of the impls
    // taken over (here the renamed ones, `__DecycleNat_Stmt_m`).
    let adopted_heads: HashSet<Ident> = contents
        .iter()
        .filter_map(|im| type_head_ident(&im.self_ty))
        .collect();
    let opt_out_types: HashSet<String> = contents
        .iter()
        .zip(&opt_out_at)
        .flat_map(|(im, at)| {
            let preds: Vec<&WherePredicate> = im
                .generics
                .where_clause
                .iter()
                .flat_map(|wc| &wc.predicates)
                .collect();
            at.iter().filter_map(move |k| match preds[*k] {
                WherePredicate::Type(pt) => Some(quote!(#{&pt.bounded_ty}).to_string()),
                _ => None,
            })
        })
        .collect();
    let is_edge = |im: &ItemImpl, pred: &WherePredicate| {
        is_ranked_edge(im, pred, &all_traits, &adopted_heads)
            || (is_bare_trait_pred(pred, &all_traits)
                && matches!(pred, WherePredicate::Type(pt)
                    if opt_out_types.contains(&quote!(#{&pt.bounded_ty}).to_string())))
    };
    // Premises also flow along every cyclic bound, across traits, with parameters mapped through
    // the bound. The by-name union is per trait, so without this a cross-trait cycle member would
    // miss premises, skip its re-entry registration, and panic past the floor. Edges are computed
    // before the by-name union adds to the impls.
    let edges: Vec<Vec<crate::premise_flow::CycleEdge>> = {
        let impls: Vec<&ItemImpl> = contents.iter().collect();
        impls
            .iter()
            .map(|im| ranked_cycle_edges(im, &impls, &all_traits, &adopted_heads, &is_edge))
            .collect()
    };
    let mut impls: Vec<&mut ItemImpl> = contents.iter_mut().collect();
    crate::premise_flow::share_premises(
        &mut impls,
        &edges,
        &is_edge,
        crate::premise_flow::Respell::TypeParams,
        &by_name,
    );

    let first_path = working_list.first().cloned();
    let mut args = crate::finalize::FinalizeArgs {
        working_list,
        traits,
        contents,
        recurse_level,
        support_infinite_cycle,
        renames,
        // Only a direct caller of `finalize` sets `also_rank` and `decycle_path`.
        also_rank: Vec::new(),
        decycle_path: None,
    };
    args.working_list.push(parse_quote!(#decycle::__finalize));
    quote! {
        #(for attr in &module.attrs) { #attr }
        #{&module.vis} #{&module.unsafety} #{&module.mod_token} #{&module.ident} {

            #(for alias_item in &alias_items) { #alias_item }

            #(for raw_content in raw_contents) { #{qualify(raw_content)} }

            #path_check

            #(if first_path.is_some()) {
                #{ args.cont_list().invoke(args.rest_tokens()) }
            }
            #(else) {
                #{ crate::finalize::finalize(args) }
            }
        }
    }
}
