//! The obligation graph of a set of impls, for macro authors who generate the impls they hand to
//! an engine.
//!
//! [`analyze_items`] reads impls, a list of traits, and a `peel` closure, and returns a [`Graph`]
//! of [`ObligationNode`]s. There are two kinds of node, told apart by
//! [`in_module`](ObligationNode::in_module):
//! - `in_module = true`: one node for each impl of a listed trait, with its header and the where
//!   predicates that are not part of the cycle (its premises);
//! - `in_module = false`: for each where bound that reaches an `in_module = true` node, a node for
//!   the whole bound as written, and one for each part peeled from it on the way down to a type
//!   that reaches one. An `in_module = false` node with the self type and trait of the one
//!   `in_module = true` node it reaches, token for token, and nothing reached below it, is trimmed:
//!   the edge goes to the `in_module = true` node itself (`Stmt: Tr` toward `impl Tr for Stmt`).
//!   The nodes of a bound under `for<..>` hold it in [`binder`](ObligationNode::binder), and are
//!   never trimmed (`for<'r> Sub<'r>: Tr` toward `impl<'r> Tr for Sub<'r>`).
//!
//! Edges carry no data. They go from an `in_module = true` node to its bounds, from a bound to its
//! peeled parts, and from a part to each `in_module = true` node it reaches. An edge to a trimmed
//! node goes to the `in_module = true` node in its place. So an edge can go between two
//! `in_module = true` nodes, or from one to itself. `peel` says which parts a type has: given a
//! type, it returns the types inside it to look at next. [`peel_generic_args`] gives the path types
//! in the generic arguments of a path, and in any other type itself (`[Box<Stmt>; 2]` gives
//! `Box<Stmt>`).
//!
//! A bound on any type takes part: on a path (`Vec<Box<Stmt>>: Tr`), an array, a tuple, a
//! reference, or a qualified path (`<Wrap<Stmt> as Proj>::Y: Tr`). Only a path type can reach an
//! `in_module = true` node, so the others reach one through their parts, and the `ty` of an
//! `in_module = true` node is always a path type.
//!
//! An `in_module = false` node that is kept can have the whole header of an `in_module = true` node
//! (see [`ObligationNode`]), so `in_module`, not the header, says whether a node is an impl.
//!
//! Paths are compared as [`PathKey`]s: by their segment names, without generic arguments. No
//! prefix is trimmed, so `self::Stmt` and `Stmt` are two different types. How a path is spelled
//! decides nothing else.
//!
//! `unroll_traits::process_module_with_graph` and `wrap_types::process_module_with_graph` take such
//! a graph, and solve the cycle it describes, not the one the module's spelling describes.
//!
//! ```text
//! mod ast {
//!     #[decycle] use crate::p::Tr;
//!     impl<A> crate::p::Tr<A> for Expr where Vec<Box<Stmt>>: crate::p::Tr<A> { … }
//!     impl<A> crate::p::Tr<A> for Stmt where Expr: crate::p::Tr<Vec<A>>, Expr: Clone { … }
//! }
//! traits: { crate::p::Tr }
//! peel:   peel_generic_args
//! nodes:  0: in_module = true   <A> Expr: crate::p::Tr<A>
//!         1: in_module = true   <A> Stmt: crate::p::Tr<A>    where Expr: Clone
//!         2: in_module = false  <A> Vec<Box<Stmt>>: crate::p::Tr<A>
//!         3: in_module = false  <A> Box<Stmt>: crate::p::Tr<A>
//!         4: in_module = false  <A> Expr: crate::p::Tr<Vec<A>>
//! edges:  0 -> 2 -> 3 -> 1
//!         1 -> 4 -> 0
//! ```
//!
//! The part `Stmt: crate::p::Tr<A>` has the self type and trait of node 1, so it is trimmed,
//! and node 3 has the edge to node 1. `Expr: crate::p::Tr<Vec<A>>` has another trait than node
//! 0, so it is kept.
//!
//! # A graph from announce data
//!
//! [`analyze_announced`] builds the same kind of graph with no `peel`. It follows each where bound
//! the way `#[decycle(flatten_bounds)]` does: through the impls of the module whose headers it
//! reaches (an edge to each), filling in the predicates of a generic one that it matches one way,
//! or else through a rule of its trait or an impl of an announced type. What nothing matches is a
//! leaf, kept in the where clause of the `in_module = false` node that needs it (or a premise of
//! the impl that writes it):
//!
//! ```text
//! impl<T: Tr> Tr for Wrap<T> {}
//! impl<T: Clone> Tr for Pair<T> {}
//! impl Tr for Stmt where Wrap<Stmt>: Tr, Pair<Stmt>: Tr {}
//!
//! nodes:  0: in_module = true   <T: Tr> Wrap<T>: Tr
//!         1: in_module = true   <T: Clone> Pair<T>: Tr
//!         2: in_module = true   Stmt: Tr
//!         3: in_module = false  Wrap<Stmt>: Tr
//!         4: in_module = false  Pair<Stmt>: Tr                  where Stmt: Clone
//! edges:  2 -> 3 -> 0,  3 -> 2
//!         2 -> 4 -> 1
//! ```
//!
//! `Wrap<Stmt>: Tr` fills in `Stmt: Tr` from `Wrap`'s impl, which is trimmed into node 2: a cycle
//! `2 -> 3 -> 2`. `Pair<Stmt>: Tr` fills in `Stmt: Clone`, a leaf: no cycle goes through it.
//!
//! The rules and the announced types come from an [`Announced`]: what a
//! `#[decycle(flatten_bounds)]` module reads from the announcements of the items it uses, the
//! traits it works on with their rules ([`AnnouncedTrait`], [`Rule`]), and the announced types with
//! their impls ([`AnnouncedType`]). [`fetch_announced`] starts the announce chain that fetches them
//! for a macro of your own, and [`read_announced`] reads them where the chain ends. It can also be
//! built by hand.
//!
//! The crate also reads a `#[decycle]` module's own graph by its spelling (bare names only), to
//! find the cycle members for its growth check. That one is internal.

// Built on the `flatten_bounds` engine, and behind its feature.
#[cfg(feature = "flatten_bounds")]
mod announced;
mod items;
mod rebuild;

#[cfg(feature = "flatten_bounds")]
pub(crate) use announced::read_input;
#[cfg(feature = "flatten_bounds")]
pub use announced::{
    analyze_announced, fetch_announced, read_announced, Announced, AnnouncedTrait, AnnouncedType,
    Rule,
};
pub use items::{analyze_items, peel_generic_args, Graph, ObligationNode, PathKey};
// For the `flatten_bounds` engine.
#[cfg(feature = "flatten_bounds")]
pub(crate) use items::{header_matches, same_tokens, NodeImpl, SelfIs};
pub(crate) use rebuild::rebuild;
#[cfg(feature = "flatten_bounds")]
pub(crate) use rebuild::{check_nodes, match_impls};
/// The graph crate [`Graph`] is built with, to read it.
pub use safegraph;

use crate::names::{bare_ident, is_routed_bound};
use proc_macro2::Ident;
use safegraph::graph::Graph as _;
use safegraph::VecGraph;
use std::collections::{HashMap, HashSet};
use syn::{Attribute, Item, ItemImpl, ItemMod, Path, Type};

/// Build the obligation graph of `module`.
///
/// Nodes are the head idents of types with an impl of a routed trait (the engines'
/// `cycle_self_heads`). Edges go from the type carrying a bound to every participant the bound
/// names, directly (`Stmt: Tr`) or inside another type (`Vec<Box<Stmt>>: Tr`).
///
/// Only the first segment of `decycle` is used, to recognise `#[<crate>::decycle]` as well as a
/// bare `#[decycle]`. A path with no segments routes nothing, so the graph is empty.
///
/// Not represented:
/// - bounds on `Self` or on one of the impl's type parameters: there is no other endpoint;
/// - bounds on a path-spelled type (`crate::other::Stmt: Tr`): a different item, as in the
///   engines. Only bare and `self::` names denote a participant;
/// - which trait an edge came from: the graph is about types;
/// - impls whose self type is spelled by a path (`impl Tr for crate::m::Term`): that is the
///   opt-out, and the engines do not take them over.
///
/// A glob `#[decycle] use path::*;` routes no trait, since it names none. The ranked engine
/// rejects such a module anyway.
pub(crate) fn analyze_module(module: &ItemMod, decycle: &Path) -> VecGraph<Ident, ()> {
    module_routes(module, decycle)
        .map_or_else(VecGraph::default, |(items, routed)| build(items, &routed))
}

/// The items of `module` and the traits they route. `None` for a module with no body, or for a
/// `decycle` path with no segments.
pub(crate) fn module_routes<'m>(
    module: &'m ItemMod,
    decycle: &Path,
) -> Option<(&'m [Item], HashSet<Ident>)> {
    let (_, items) = module.content.as_ref()?;
    let decycle_crate = &decycle.segments.first()?.ident;
    let routed = routed_traits(items, &|attrs| has_decycle_attr(attrs, decycle_crate));
    Some((items, routed))
}

fn build(items: &[Item], routed: &HashSet<Ident>) -> VecGraph<Ident, ()> {
    let participants = participants(items, routed);

    // Sorted for a reproducible node order. Idents are cloned, never rebuilt with `Ident::new`,
    // which rejects a raw identifier's `to_string()` (`"r#loop"`).
    let mut node_idents: Vec<Ident> = participants.iter().cloned().collect();
    node_idents.sort_by_key(|i| i.to_string());

    let mut graph = VecGraph::default();
    graph.scope_mut(|mut ctx| {
        let index: HashMap<String, _> = node_idents
            .into_iter()
            .map(|ident| {
                let name = ident.to_string();
                let ix = ctx
                    .insert_node(ident)
                    .expect("insertion into a VecGraph cannot fail");
                (name, ix)
            })
            .collect();
        let mut seen = HashSet::new();
        for item in items {
            let Item::Impl(im) = item else { continue };
            if !impls_routed_trait(im, routed) {
                continue;
            }
            let Some(from) = self_head(im) else {
                continue;
            };
            if !participants.contains(&from) {
                continue;
            }
            for to in bound_edges(im, routed, &participants) {
                let ends = [index[&from.to_string()], index[&to.to_string()]];
                if seen.insert(ends) {
                    ctx.insert_edge((), ends).expect("both endpoints are nodes");
                }
            }
        }
    });
    graph
}

/// Trait idents routed through an engine: each `#[decycle] trait`, and each local name a
/// `#[decycle] use` binds. `marked` says whether attributes carry the marker. A glob routes none.
fn routed_traits(items: &[Item], marked: &dyn Fn(&[Attribute]) -> bool) -> HashSet<Ident> {
    let mut out = HashSet::new();
    for item in items {
        match item {
            Item::Trait(t) if marked(&t.attrs) => {
                out.insert(t.ident.clone());
            }
            Item::Use(u) if marked(&u.attrs) => {
                out.extend(crate::names::use_names(&u.tree).cloned());
            }
            _ => {}
        }
    }
    out
}

/// Checks the attribute path only, so reading a module never reports an error. Both engines reject
/// an argument list through `abort!`, which panics outside a proc-macro entry point. The engine
/// the caller runs next reports it.
fn has_decycle_attr(attrs: &[Attribute], decycle_crate: &Ident) -> bool {
    attrs
        .iter()
        .any(|a| crate::names_decycle_attribute(a, Some(decycle_crate)))
}

/// Head idents of the types implementing a routed trait here.
fn participants(items: &[Item], routed: &HashSet<Ident>) -> HashSet<Ident> {
    items
        .iter()
        .filter_map(|item| {
            let Item::Impl(im) = item else { return None };
            impls_routed_trait(im, routed)
                .then(|| self_head(im))
                .flatten()
        })
        .collect()
}

/// The head ident of the impl's self type. A self type spelled by a path
/// (`impl Tr for crate::m::Term`) is the opt-out and is no node.
fn self_head(im: &ItemImpl) -> Option<Ident> {
    crate::names::local_type_head_ident(&im.self_ty)
}

/// Whether this impl's trait is a routed trait spelled bare or with `self::`. Any other spelling
/// (`crate::m::Tr`, `super::Tr`, `::Tr`) is the opt-out.
fn impls_routed_trait(im: &ItemImpl, routed: &HashSet<Ident>) -> bool {
    im.trait_
        .as_ref()
        .and_then(|(_, path, _)| bare_ident(path))
        .is_some_and(|ident| routed.contains(ident))
}

/// The participants reached by this impl's cyclic where-bounds.
fn bound_edges(
    im: &ItemImpl,
    routed: &HashSet<Ident>,
    participants: &HashSet<Ident>,
) -> Vec<Ident> {
    // A bound on a type parameter (`impl<Stmt> .. where Stmt: Tr`) targets the parameter, not a
    // participant of the same name.
    let param_idents = crate::names::type_param_idents(&im.generics);
    let mut out = Vec::new();
    for pt in crate::names::type_predicates(&im.generics) {
        if !pt.bounds.iter().any(|b| is_routed_bound(b, routed)) {
            continue;
        }
        // A bound on `Self` or a type parameter has no other endpoint.
        if let Type::Path(syn::TypePath { qself: None, path }) = &pt.bounded_ty {
            if path.is_ident("Self")
                || (path.segments.len() == 1 && param_idents.contains(&path.segments[0].ident))
            {
                continue;
            }
        }
        // A bound reaches every participant it names, the head included: `Wrap<Stmt>: Tr`, where
        // `Wrap` also implements the trait, is an edge to both `Wrap` and `Stmt`.
        out.extend(nested_participants(&pt.bounded_ty, participants));
    }
    out
}

/// Participant idents anywhere inside `ty`, its head included, outermost first, without repeats.
///
/// Only a bare ident or its `self::` form denotes a participant. A path rooted elsewhere
/// (`crate::other::Stmt`, `super::Stmt`) names a different item, so a bound on it is a plain
/// premise, as in the engines. A foreign wrapper's arguments are still visited:
/// `crate::other::Wrap<Stmt>` reaches the local `Stmt`. Idents are cloned, so raw idents survive.
fn nested_participants(ty: &Type, participants: &HashSet<Ident>) -> Vec<Ident> {
    let mut seen: HashSet<String> = HashSet::new();
    crate::names::bare_named_in(ty, &|i| participants.contains(i))
        .into_iter()
        .filter_map(|tp| crate::names::bare_ident(&tp.path))
        .filter(|ident| seen.insert(ident.to_string()))
        .cloned()
        .collect()
}

/// Restrict `graph` to the nodes on a cycle, with the edges between them. A node stays when its
/// strongly connected component has more than one node, or when it has a self-edge.
pub(crate) fn cyclic_subgraph(graph: &VecGraph<Ident, ()>) -> VecGraph<Ident, ()> {
    // Keyed by position, not name, so two same-named nodes stay distinct.
    let (nodes, edges) = crate::graph::decompose(graph);
    let cyclic: HashSet<usize> = crate::graph::cyclic_components(graph)
        .into_iter()
        .flatten()
        .collect();

    // Kept nodes keep their order.
    let mut out = VecGraph::default();
    out.scope_mut(|mut ctx| {
        let kept: HashMap<usize, _> = nodes
            .into_iter()
            .enumerate()
            .filter(|(i, _)| cyclic.contains(i))
            .map(|(i, n)| {
                let ix = ctx
                    .insert_node(n)
                    .expect("insertion into a VecGraph cannot fail");
                (i, ix)
            })
            .collect();
        for (a, b, ()) in edges {
            if let (Some(&a), Some(&b)) = (kept.get(&a), kept.get(&b)) {
                ctx.insert_edge((), [a, b])
                    .expect("both endpoints are nodes");
            }
        }
    });
    out
}

#[cfg(test)]
mod tests;
