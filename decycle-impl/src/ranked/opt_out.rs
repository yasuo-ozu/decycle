//! Report an opt-out bound that is on a cycle, in the user's terms, before rustc overflows on it.
//!
//! A bound that names one of the module's own types by a path (`where crate::m::C: Loop`) is the
//! opt-out. The peel may also keep such a premise for a part of `(B, crate::m::C): Loop` when the
//! module implements the pair. The engine leaves it as written, a plain premise on the original
//! trait. When `C`'s impl leads back to the impl carrying the bound, rustc overflows (E0275) on an
//! obligation of the generated `…Ranked` trait, which names nothing the user wrote. This pass
//! predicts that overflow and reports it at the bound instead.
//!
//! # When it reports
//!
//! Only with `module = path`, which proves `crate::m::C` is this module's `C`. And only when the
//! overflow is certain, because an error here must never reject a program that compiles. So the
//! pass reads a small graph per `#[decycle]` trait:
//!
//! - **nodes** are the concrete impls the engine takes over: no generic parameters, a self type
//!   that is a struct, enum or union declared in the module and named without arguments, and the
//!   only impl of the trait for that type. An impl with any attribute but a lint or a doc comment
//!   is no node, since it may change once it expands.
//! - **edges** are a node's `where` bounds naming the same trait, bare, on another node. A bare
//!   type (`B: Loop`) is a cycle edge, which the engine ranks. A path to an own type
//!   (`crate::m::C: Loop`) is an opt-out edge, left as written.
//!
//! A bound on anything else (a generic impl, a type with arguments, another trait, an
//! associated-type constraint, a `for<'a>` binder) is no edge. Whether such a chain leads back can
//! depend on the instantiation, so the pass leaves it to rustc.
//!
//! Every predicate on a concrete chain is global, and rustc proves a global predicate where it is
//! written, from no assumptions. So an opt-out edge from `A` to `C` overflows exactly when proving
//! `C: Loop` reaches `A`'s impl again. On the rank chain this is reachability with a depth. The
//! original trait enters `C`'s chain at the top rank, `recurse_level`. Each cycle edge descends
//! one rank, and the floor (rank 0) has none. An opt-out edge is kept at every rank and re-enters
//! its target at the top. A chain with more cycle edges than `recurse_level` reaches the floor
//! first. Then the program compiles, so nothing is reported (a call that reaches the floor still
//! fails at run time). The search runs over `(node, rank)` pairs to tell these apart.
//!
//! The module's own attributes must be inert too: a module under an off `#[cfg]` compiles
//! whatever it contains.
//!
//! # What the user then sees
//!
//! One error per such bound, at the type as written, naming the cycle by the module's types
//! (`A` → `C` → `A`), with the bare spelling as the fix. The module is then emitted without the
//! engine. Its impls would overflow on their own cycles, so `quiet` drops the global bounds of the
//! `#[decycle]` traits on the module's types: the impls hold unconditionally, the bodies still
//! type-check, and the new errors stand alone. The ranked engine emits the same fallback after any
//! other error of its own, and the structural engine after its supertrait error.

use crate::module_path::ModuleScope;
use crate::names::bare_ident;
use crate::unify::{Names, Params};
use std::collections::{BTreeMap, HashMap, HashSet};
use syn::visit::Visit;
use syn::{
    Attribute, Ident, Item, ItemImpl, Path, PathArguments, TraitBound, TraitBoundModifier, Type,
    TypeParamBound, TypePath, WherePredicate,
};

/// An opt-out bound on a cycle, as `opt_out_cycles` reports it.
pub(crate) struct OptOutCycle {
    /// The type the bound names, as written (`crate::m::C`): the span of the error.
    pub(crate) at: Type,
    pub(crate) message: String,
    pub(crate) help: String,
}

/// Every opt-out bound of `contents` that is certain to overflow, in source order.
///
/// `contents` are the module's items after peeling, so a premise the peel keeps for a wrapper part
/// is a predicate of its own. `routed` are the `#[decycle]` traits, and `recurse_level` the top
/// rank.
pub(crate) fn opt_out_cycles(
    contents: &[Item],
    scope: &ModuleScope,
    routed: &HashSet<Ident>,
    recurse_level: usize,
) -> Vec<OptOutCycle> {
    let impls: Vec<&ItemImpl> = contents
        .iter()
        .filter_map(|item| match item {
            Item::Impl(im) => Some(im),
            _ => None,
        })
        .collect();
    // (trait, self type) of each impl the engine takes over, with whether it is a concrete node.
    // A pair with more than one impl (possible only with `#[cfg]`) is no node.
    let mut candidates: BTreeMap<(String, String), Vec<(bool, &ItemImpl)>> = BTreeMap::new();
    for im in &impls {
        let Some(trait_name) = adopted_trait(im, routed) else {
            continue;
        };
        let Some(head) = crate::names::local_type_head_ident(&im.self_ty) else {
            continue;
        };
        let concrete = is_concrete(im, &head, scope);
        candidates
            .entry((trait_name, crate::helper::unraw(&head)))
            .or_default()
            .push((concrete, im));
    }
    let mut graphs: BTreeMap<String, Graph> = BTreeMap::new();
    for ((trait_name, head), entries) in &candidates {
        if let [(true, im)] = entries.as_slice() {
            graphs
                .entry(trait_name.clone())
                .or_default()
                .nodes
                .insert(head.clone(), im);
        }
    }

    let mut out = Vec::new();
    for im in impls {
        let Some(trait_name) = adopted_trait(im, routed) else {
            continue;
        };
        let Some(head) = crate::names::local_type_head_ident(&im.self_ty) else {
            continue;
        };
        let head = crate::helper::unraw(&head);
        let Some(graph) = graphs.get(&trait_name) else {
            continue;
        };
        if !graph.nodes.contains_key(&head) {
            continue;
        }
        for (target, ty, path) in graph.opt_out_edges(im, &trait_name, scope) {
            let Some(chain) = graph.chain_back(&target, &head, &trait_name, scope, recurse_level)
            else {
                continue;
            };
            out.push(report(ty, path, &head, &target, &trait_name, &chain));
        }
    }
    out
}

/// One trait's concrete nodes, by self type name.
#[derive(Default)]
struct Graph<'a> {
    nodes: BTreeMap<String, &'a ItemImpl>,
}

/// Which edge a bound is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// `B: Loop`: the engine ranks it, one rank down; the floor has none.
    Cycle,
    /// `crate::m::C: Loop`: left as written at every rank; it enters `C`'s chain at the top rank.
    OptOut,
}

impl<'a> Graph<'a> {
    /// The bounds of `im` (a node) naming `trait_name` on another node: the kind, the target's
    /// name, and the bounded type and its path as written.
    fn edges<'i>(
        &self,
        im: &'i ItemImpl,
        trait_name: &str,
        scope: &ModuleScope,
    ) -> Vec<(Edge, String, &'i Type, &'i Path)> {
        let mut out = Vec::new();
        for pt in crate::names::type_predicates(&im.generics) {
            if pt.lifetimes.is_some() || !pt.bounds.iter().any(|b| names_trait(b, trait_name)) {
                continue;
            }
            let Type::Path(TypePath { qself: None, path }) = &pt.bounded_ty else {
                continue;
            };
            let (kind, target) = match bare_name(path) {
                Some(name) => (Edge::Cycle, name),
                None => match scope.own_type_by_path(path) {
                    Some(name) => (Edge::OptOut, name),
                    None => continue,
                },
            };
            if self.nodes.contains_key(&target) {
                out.push((kind, target, &pt.bounded_ty, path));
            }
        }
        out
    }

    fn opt_out_edges<'i>(
        &self,
        im: &'i ItemImpl,
        trait_name: &str,
        scope: &ModuleScope,
    ) -> Vec<(String, &'i Type, &'i Path)> {
        self.edges(im, trait_name, scope)
            .into_iter()
            .filter(|(kind, ..)| *kind == Edge::OptOut)
            .map(|(_, target, ty, path)| (target, ty, path))
            .collect()
    }

    /// The shortest chain of types from `from` (entered through the original trait at the top
    /// rank) to `to`'s impl at any rank: `[from, .., to]`, or `None` when it is never reached.
    ///
    /// Searched over `(node, ranks left)`. The top rank is capped at the number of nodes: no chain
    /// needs a longer run of cycle edges, so the answer is the same and the search stays small.
    fn chain_back(
        &self,
        from: &str,
        to: &str,
        trait_name: &str,
        scope: &ModuleScope,
        recurse_level: usize,
    ) -> Option<Vec<String>> {
        use safegraph::algo::shortest_path::dijkstra;
        use safegraph::graph::Graph as _;
        let top = recurse_level.min(self.nodes.len());
        let states: Vec<(String, usize)> = self
            .nodes
            .keys()
            .flat_map(|name| (0..=top).map(move |rank| (name.clone(), rank)))
            .collect();
        let mut graph = safegraph::VecGraph::default();
        graph.scope_mut(|mut ctx| {
            let index: HashMap<(String, usize), _> = states
                .into_iter()
                .map(|state| {
                    let ix = ctx
                        .insert_node(state.clone())
                        .expect("insertion into a VecGraph cannot fail");
                    (state, ix)
                })
                .collect();
            for (name, im) in &self.nodes {
                for (kind, target, ..) in self.edges(im, trait_name, scope) {
                    for rank in 0..=top {
                        let next = match kind {
                            Edge::Cycle if rank == 0 => continue,
                            Edge::Cycle => rank - 1,
                            Edge::OptOut => top,
                        };
                        let ends = [index[&(name.clone(), rank)], index[&(target.clone(), next)]];
                        ctx.insert_edge((), ends).expect("both endpoints are nodes");
                    }
                }
            }
        });
        graph.scope(|ctx| {
            let ix_of = |name: &str, rank: usize| {
                ctx.node_indices()
                    .map(|ix| ix.to_ix())
                    .find(|ix| *ctx.node(*ix) == (name.to_owned(), rank))
            };
            let start = ix_of(from, top)?;
            let reached = dijkstra(ctx, start, None, |_| 1usize);
            let (_, goal) = (0..=top)
                .filter_map(|rank| ix_of(to, rank))
                .filter_map(|ix| reached.get(&ix).map(|(dist, _)| (*dist, ix)))
                .min_by_key(|(dist, _)| *dist)?;
            let mut chain = vec![ctx.node(goal).0.clone()];
            let mut at = goal;
            while let Some((_, Some(prev))) = reached.get(&at) {
                chain.push(ctx.node(*prev).0.clone());
                at = *prev;
            }
            chain.reverse();
            Some(chain)
        })
    }
}

/// The routed trait an impl the engine takes over implements, by name: a bare or `self::` trait
/// path without arguments, not negative.
fn adopted_trait(im: &ItemImpl, routed: &HashSet<Ident>) -> Option<String> {
    let (bang, path, _) = im.trait_.as_ref()?;
    let ident = bare_plain_ident(path).filter(|i| bang.is_none() && routed.contains(*i))?;
    Some(crate::helper::unraw(ident))
}

/// Whether `im` (an impl of a routed trait for the bare `head`) is a concrete node.
fn is_concrete(im: &ItemImpl, head: &Ident, scope: &ModuleScope) -> bool {
    let Type::Path(TypePath { qself: None, path }) = &*im.self_ty else {
        return false;
    };
    im.generics.params.is_empty()
        && im.defaultness.is_none()
        && path.segments.iter().all(|seg| seg.arguments.is_none())
        && scope.declares_nominal(head)
        && im.attrs.iter().all(is_inert)
}

/// An attribute that does not change which items exist, or how: a lint level or a doc comment.
/// Anything else (`#[cfg]`, an attribute macro) may remove or rewrite the item after this pass
/// reads it.
pub(crate) fn is_inert(attr: &Attribute) -> bool {
    ["allow", "warn", "deny", "forbid", "expect", "doc"]
        .iter()
        .any(|name| attr.path().is_ident(name))
}

/// Whether `bound` is the plain bound `trait_name` (bare or `self::`, no arguments, modifier or
/// binder).
fn names_trait(bound: &TypeParamBound, trait_name: &str) -> bool {
    let TypeParamBound::Trait(TraitBound {
        paren_token: None,
        modifier: TraitBoundModifier::None,
        lifetimes: None,
        path,
    }) = bound
    else {
        return false;
    };
    bare_name(path).is_some_and(|name| name == trait_name)
}

/// The ident a bare or `self::` path without arguments spells.
fn bare_plain_ident(path: &Path) -> Option<&Ident> {
    let ident = bare_ident(path)?;
    path.segments.last()?.arguments.is_none().then_some(ident)
}

/// The name a bare or `self::` path without arguments spells.
fn bare_name(path: &Path) -> Option<String> {
    bare_plain_ident(path).map(crate::helper::unraw)
}

/// `path` as the user wrote it, without the token spacing (`crate::m::C`).
fn written(path: &Path) -> String {
    let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    let lead = path.leading_colon.map_or("", |_| "::");
    format!("{lead}{}", segments.join("::"))
}

fn report(
    ty: &Type,
    path: &Path,
    carrier: &str,
    target: &str,
    trait_name: &str,
    chain: &[String],
) -> OptOutCycle {
    let written = written(path);
    let cycle = std::iter::once(carrier)
        .chain(chain.iter().map(String::as_str))
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(" → ");
    let leads_back = if target == carrier {
        format!("it bounds `{target}`'s own impl of `{trait_name}` ({cycle})")
    } else {
        format!("`{target}`'s impl of `{trait_name}` leads back to this impl ({cycle})")
    };
    OptOutCycle {
        at: ty.clone(),
        message: format!(
            "decycle: `{written}` names `{target}` of this module by its path, so this bound is \
             left as written, but {leads_back}: rustc cannot prove that cycle (E0275)"
        ),
        help: format!("write `{target}` to make the bound part of the cycle decycle breaks"),
    }
}

/// The module's own types, as the fallback (`quiet`) tells them from other types.
pub(crate) struct ModuleTypes<'s> {
    /// The types declared in the module (struct, enum, union, type alias) and the self types of its
    /// impls of the routed traits without type parameters (`impl Tr for u8`), by their bare names.
    /// A generic impl (`impl<T: Tr> Tr for Box<T>`) forwards to its parameter, which a bound on
    /// the module's types names.
    names: HashSet<String>,
    /// Under `module = path`, a path to a type declared in the module (`crate::m::C`) names it too.
    scope: Option<&'s ModuleScope>,
}

impl<'s> ModuleTypes<'s> {
    /// The own types of a module with `items`, whose routed traits are `routed`. A type a macro
    /// declares is not seen.
    pub(crate) fn of(
        items: &[Item],
        routed: &HashSet<Ident>,
        scope: Option<&'s ModuleScope>,
    ) -> Self {
        let names = items
            .iter()
            .filter_map(|item| match item {
                Item::Struct(it) => Some(it.ident.clone()),
                Item::Enum(it) => Some(it.ident.clone()),
                Item::Union(it) => Some(it.ident.clone()),
                Item::Type(it) => Some(it.ident.clone()),
                Item::Impl(im)
                    if impls_routed(im, routed) && im.generics.type_params().next().is_none() =>
                {
                    crate::names::local_type_head_ident(&im.self_ty)
                }
                _ => None,
            })
            .map(|ident| crate::helper::unraw(&ident))
            .collect();
        ModuleTypes { names, scope }
    }

    /// Whether `ty` names one of the module's types anywhere in it: `B`, `self::B`, `Box<B>`, or
    /// `crate::m::B` under `module = crate::m`.
    fn named_in(&self, ty: &Type) -> bool {
        struct Find<'a, 's> {
            types: &'a ModuleTypes<'s>,
            found: bool,
        }
        impl<'ast> Visit<'ast> for Find<'_, '_> {
            fn visit_type_path(&mut self, tp: &'ast TypePath) {
                self.found |= tp.qself.is_none() && self.types.names(&tp.path);
                syn::visit::visit_type_path(self, tp);
            }
        }
        let mut find = Find {
            types: self,
            found: false,
        };
        find.visit_type(ty);
        find.found
    }

    fn names(&self, path: &Path) -> bool {
        bare_ident(path).is_some_and(|ident| self.names.contains(&crate::helper::unraw(ident)))
            || self
                .scope
                .is_some_and(|scope| scope.declared_type_by_path(path).is_some())
    }
}

/// `item` for the fallback emitted after an error, with the module's spelling (before
/// `ModuleScope::qualify_item`). Each `where` predicate that names no generic parameter of the
/// impl (nor `Self`), and whose type names one of the module's types (`types`), loses its bounds on
/// the traits in `routed`.
///
/// rustc proves such a global predicate where it is written, so on a cycle each one is an E0275
/// of its own. Without them the impls hold unconditionally, which is all the bodies need. Bounds
/// on generic parameters, which bodies rely on, stay. So do bounds on other types
/// (`crate::other::Leaf: Tr`, `u8: Tr`) and bounds with parenthesized arguments (`Tr(u8)`). They
/// take no part in a cycle of the module's impls, and rustc's errors on them are real: a misspelt
/// type, or a type that does not implement the trait.
pub(crate) fn quiet(mut item: Item, routed: &HashSet<Ident>, types: &ModuleTypes<'_>) -> Item {
    let Item::Impl(im) = &mut item else {
        return item;
    };
    let params = Params::of(im);
    let Some(where_clause) = &mut im.generics.where_clause else {
        return item;
    };
    let predicates = std::mem::take(&mut where_clause.predicates);
    for mut pred in predicates {
        // Global: no `for<..>` binder, and no mention of one of the impl's parameters or `Self`.
        let names = Names::of_predicate(&pred);
        let global = !names.idents.contains("Self") && !params.mentioned_by(&names);
        if let WherePredicate::Type(pt) = &mut pred {
            if global && pt.lifetimes.is_none() && types.named_in(&pt.bounded_ty) {
                let bounds = std::mem::take(&mut pt.bounds);
                pt.bounds = bounds
                    .into_iter()
                    .filter(|b| !names_routed(b, routed))
                    .collect();
                if pt.bounds.is_empty() {
                    continue;
                }
            }
        }
        where_clause.predicates.push(pred);
    }
    if where_clause.predicates.is_empty() {
        im.generics.where_clause = None;
    }
    item
}

/// Whether `im` implements a routed trait, by the trait's last segment.
fn impls_routed(im: &ItemImpl, routed: &HashSet<Ident>) -> bool {
    im.trait_.as_ref().is_some_and(|(_, path, _)| {
        path.segments
            .last()
            .is_some_and(|seg| routed.contains(&seg.ident))
    })
}

/// Whether a bound names a routed trait by its last segment, in any spelling, without
/// parenthesized arguments. The fallback drops a path-spelled opt-out (`crate::m::Loop`) too.
fn names_routed(bound: &TypeParamBound, routed: &HashSet<Ident>) -> bool {
    let TypeParamBound::Trait(TraitBound { path, .. }) = bound else {
        return false;
    };
    path.segments.last().is_some_and(|seg| {
        routed.contains(&seg.ident) && !matches!(seg.arguments, PathArguments::Parenthesized(_))
    })
}

#[cfg(test)]
mod tests;
