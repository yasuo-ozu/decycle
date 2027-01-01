//! The obligation graph of `crate::analysis::analyze_announced`: the graph of
//! `crate::analysis::analyze_items`, with each bound followed the way the solver follows it. And
//! the rewrite of a module from such a graph, for `full_resolve::process_module_with_graph`
//! ([`rewrite`]).
//!
//! For each impl of a listed trait (its `in_module = true` node), the solver's graph of the impl is
//! built ([`Solver::explore`]), with the impl's header as the root and its `where` bounds below.
//! An obligation is followed through the impls of the module whose headers it unifies with, as
//! `analyze_items` finds them (an edge to each), and through the first of them that it matches
//! one way, which fills in its predicates. Through no impl of the module, it is followed through a
//! rule, then an impl of an announced type. The obligations that something matched become
//! `in_module = false` nodes, and the others are leaves: premises of the impl when the impl writes
//! them, and else stored in the node that needs them.

use std::collections::{HashMap, HashSet, VecDeque};

use safegraph::graph::Graph as _;
use syn::punctuated::Punctuated;
use syn::visit_mut::VisitMut;
use syn::{
    Generics, Item, ItemImpl, ItemMod, Path, PredicateType, TraitBoundModifier, Type,
    TypeParamBound, TypePath, WherePredicate,
};
use template_quote::ToTokens;

use super::solve::{
    dedup, drop_instances, is_sized_pred, known_sized, map_generics, maybe_sized_params,
    mentions_self, module_sized_types, split_predicates, Builder, Listed, Proof, Solver, TraitPred,
};
use super::Failure;
use crate::analysis::{
    header_matches, same_tokens, Announced, AnnouncedTrait, Graph, NodeImpl, ObligationNode,
    PathKey, SelfIs,
};
use crate::names::strip_parens;
use crate::unify::Params;

/// The graph of `items` for the traits `traits`, with the bounds followed through `announced`, as
/// `crate::analysis::analyze_announced` describes it.
pub(crate) fn analyze(
    items: &[&Item],
    traits: &HashSet<PathKey>,
    announced: &Announced,
) -> Result<Graph, Failure> {
    let impls: Vec<(&ItemImpl, NodeImpl)> = items
        .iter()
        .filter_map(|item| match item {
            Item::Impl(im) => NodeImpl::of(im, traits).map(|node| (im, node)),
            _ => None,
        })
        .collect();
    let mut index: HashMap<(&PathKey, &PathKey), Vec<(usize, &NodeImpl)>> = HashMap::new();
    for (i, (_, node)) in impls.iter().enumerate() {
        index
            .entry((&node.ty, &node.trait_path))
            .or_default()
            .push((i, node));
    }

    // The traits: those of `announced`, then one with no rules for each name that a listed path
    // ends in and none of them has.
    let mut working: Vec<AnnouncedTrait> = announced.traits.clone();
    let mut listed: Vec<&PathKey> = traits.iter().collect();
    listed.sort_by_key(|key| {
        let path = key.as_ref();
        (path.segments.len(), path.to_token_stream().to_string())
    });
    for key in &listed {
        let Some(last) = key.as_ref().segments.last() else {
            continue;
        };
        if !working.iter().any(|t| t.local == last.ident) {
            working.push(AnnouncedTrait::new(
                last.ident.clone(),
                last.ident.clone(),
                Vec::new(),
            ));
        }
    }
    // Each trait is spelled by the shortest listed path that ends in its name.
    let spelled = working
        .iter()
        .map(|t| {
            listed
                .iter()
                .find(|key| key.as_ref().segments.last().map(|s| &s.ident) == Some(&t.local))
                .map(|key| {
                    let mut path = key.as_ref().clone();
                    path.segments.last_mut().expect("checked above").arguments =
                        syn::PathArguments::None;
                    path
                })
        })
        .collect();
    let all: Vec<syn::Item> = items.iter().map(|item| (*item).clone()).collect();
    let sized_types = module_sized_types(&all);
    // As the solver reads the impls of the module: their elided lifetimes named.
    let named: Vec<ItemImpl> = impls.iter().map(|(im, _)| super::name_elided(im)).collect();
    let solver = Solver::listed(
        &working,
        &named,
        &announced.types,
        &sized_types,
        Listed {
            paths: traits.clone(),
            spelled,
        },
    );

    let mut graph = Graph::default();
    let mut edges: Vec<(End, End)> = Vec::new();
    // The `in_module = false` nodes, by impl: their node, and where they are in `graph`.
    let mut parts: Vec<Vec<Part>> = Vec::with_capacity(impls.len());
    let mut premises = Vec::with_capacity(impls.len());
    for (s, (im, node)) in impls.iter().enumerate() {
        let (part, own, more) = source(&solver, s, im, node, &named, &index, &sized_types)?;
        parts.push(part);
        premises.push(own);
        edges.extend(more);
    }

    // An `in_module = false` node with no binder and no leaves, whose one edge goes to an
    // `in_module = true` node with its `ty` and `trait_path`, token for token, gives that node its
    // place.
    let mut out: HashMap<End, Vec<End>> = HashMap::new();
    for &(from, to) in &edges {
        let targets = out.entry(from).or_default();
        if !targets.contains(&to) {
            targets.push(to);
        }
    }
    let trimmed = |end: End| -> Option<usize> {
        let End::Bound(s, m) = end else {
            return None;
        };
        let part = &parts[s][m];
        match out.get(&end).map(Vec::as_slice) {
            Some([End::Impl(t)])
                if part.pred.binder.is_none()
                    && part.leaves.is_empty()
                    && same_tokens(&part.pred.ty, impls[*t].1.ty.as_ref())
                    && same_tokens(&part.pred.path, impls[*t].1.trait_path.as_ref()) =>
            {
                Some(*t)
            }
            _ => None,
        }
    };

    graph.scope_mut(|mut ctx| {
        let impl_ixs: Vec<_> = impls
            .iter()
            .zip(premises)
            .map(|((im, node), premises)| {
                let mut generics = Generics {
                    where_clause: None,
                    ..im.generics.clone()
                };
                if !premises.is_empty() {
                    generics.make_where_clause().predicates.extend(premises);
                }
                ctx.insert_node(ObligationNode {
                    in_module: true,
                    generics,
                    ty: Type::Path(TypePath {
                        qself: None,
                        path: node.ty.as_ref().clone(),
                    }),
                    trait_path: node.trait_path.as_ref().clone(),
                    binder: None,
                })
                .expect("insertion into a VecGraph cannot fail")
            })
            .collect();
        let part_ixs: Vec<Vec<_>> = parts
            .iter()
            .enumerate()
            .map(|(s, of_impl)| {
                of_impl
                    .iter()
                    .enumerate()
                    .map(|(m, part)| {
                        trimmed(End::Bound(s, m)).is_none().then(|| {
                            let mut generics = Generics {
                                where_clause: None,
                                ..impls[s].0.generics.clone()
                            };
                            if !part.leaves.is_empty() {
                                generics
                                    .make_where_clause()
                                    .predicates
                                    .extend(part.leaves.iter().cloned());
                            }
                            ctx.insert_node(ObligationNode {
                                in_module: false,
                                generics,
                                ty: part.pred.ty.clone(),
                                trait_path: part.pred.path.clone(),
                                binder: part.pred.binder.clone(),
                            })
                            .expect("insertion into a VecGraph cannot fail")
                        })
                    })
                    .collect()
            })
            .collect();
        let node = |end: End| match end {
            End::Impl(t) => impl_ixs[t],
            End::Bound(s, m) => match trimmed(end) {
                Some(t) => impl_ixs[t],
                None => part_ixs[s][m].expect("an `in_module = false` node that is kept is made"),
            },
        };
        let mut made = HashSet::new();
        for &(from, to) in &edges {
            if trimmed(from).is_some() {
                continue;
            }
            let ends = [node(from), node(to)];
            if made.insert(ends) {
                ctx.insert_edge((), ends).expect("both endpoints are nodes");
            }
        }
    });
    Ok(graph)
}

/// An end of an edge, before any `in_module = false` node is trimmed: an impl, or an obligation of
/// an impl, by the impl's position and its own.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum End {
    Impl(usize),
    Bound(usize, usize),
}

/// An obligation of an impl that becomes an `in_module = false` node, unless it is trimmed.
struct Part {
    pred: TraitPred,
    /// What it needs that is no node: its leaves, and the lifetime bounds of what proved it.
    leaves: Vec<WherePredicate>,
}

/// The `in_module = false` nodes of the impl `im` (the node `node`, at `s`), its premises, and the
/// edges from it and from those nodes.
#[allow(clippy::type_complexity)]
fn source(
    solver: &Solver,
    s: usize,
    im: &ItemImpl,
    node: &NodeImpl,
    named: &[ItemImpl],
    index: &HashMap<(&PathKey, &PathKey), Vec<(usize, &NodeImpl)>>,
    sized_types: &HashSet<String>,
) -> Result<(Vec<Part>, Vec<WherePredicate>, Vec<(End, End)>), Failure> {
    let receiver = Params::of(im);
    let self_path = node.ty.as_ref();
    let type_params = crate::names::type_param_idents(&im.generics);
    let mut self_is = SelfIs::written(self_path);
    let mut root_trait = node.trait_path.as_ref().clone();
    self_is.visit_path_mut(&mut root_trait);

    // The graph of the impl: its header at 0, its `where` bounds below.
    let mut graph = Builder::default();
    graph.insert(
        solver.obligation(
            &TraitPred {
                binder: None,
                bound_binder: None,
                ty: Type::Path(TypePath {
                    qself: None,
                    path: self_path.clone(),
                }),
                path: root_trait,
            },
            None,
        ),
        None,
    );
    let written = |pt: &PredicateType, tb: &syn::TraitBound| {
        let mut ty = strip_parens(&pt.bounded_ty).clone();
        let mut path = tb.path.clone();
        let mut self_is = SelfIs::written(self_path);
        self_is.visit_type_mut(&mut ty);
        self_is.visit_path_mut(&mut path);
        TraitPred {
            binder: pt.lifetimes.clone(),
            bound_binder: tb.lifetimes.clone(),
            ty,
            path,
        }
    };
    let trait_bounds = |pt: &PredicateType| -> Vec<syn::TraitBound> {
        pt.bounds
            .iter()
            .filter_map(|bound| match bound {
                TypeParamBound::Trait(tb) if matches!(tb.modifier, TraitBoundModifier::None) => {
                    Some(tb.clone())
                }
                _ => None,
            })
            .collect()
    };
    let mut queue = VecDeque::new();
    for pt in crate::names::type_predicates(&im.generics) {
        for tb in trait_bounds(pt) {
            let (ix, new) = graph.insert(solver.obligation(&written(pt, &tb), None), Some(0));
            graph.edge(0, ix);
            if new {
                queue.push_back(ix);
            }
        }
    }
    solver.explore(&mut graph, queue, &receiver, &im.self_ty, |ob| {
        // The impls of the module whose headers the obligation unifies with.
        let reached = reached(
            &ob.pred.ty,
            &ob.pred.path,
            self_path,
            &type_params,
            im,
            index,
        );
        if reached.is_empty() {
            return solver.expand_outside(ob, &receiver);
        }
        // Their predicates, through the first one the obligation matches one way, with parameters:
        // one without has its node's edges.
        let filled = reached
            .iter()
            .find_map(|&t| solver.expand_through(t, ob, &receiver).map(|p| (t, p)));
        let proof = match filled {
            Some((t, proof)) if !named[t].generics.params.is_empty() => proof,
            _ => Proof {
                complete: true,
                ..Proof::default()
            },
        };
        Some(Proof {
            reaches: reached,
            ..proof
        })
    })?;

    // The nodes: the obligations, other than the header, that something matched.
    let n = graph.nodes.len();
    let mut position = vec![None; n];
    let mut parts = Vec::new();
    for (m, at) in position.iter_mut().enumerate().skip(1) {
        if graph.nodes[m].proved {
            *at = Some(parts.len());
            parts.push(Part {
                pred: graph.nodes[m].ob.pred.clone(),
                leaves: Vec::new(),
            });
        }
    }
    let end = |m: usize| match (m, position[m]) {
        (0, _) => Some(End::Impl(s)),
        (_, Some(p)) => Some(End::Bound(s, p)),
        _ => None,
    };
    // A leaf `X: Sized` that holds whatever the parameters are is left out.
    let maybe_sized = maybe_sized_params(&im.generics);
    let sized_params: HashSet<String> = receiver
        .names
        .iter()
        .filter(|name| !receiver.consts.contains(*name) && !maybe_sized.contains(*name))
        .cloned()
        .collect();
    let holds =
        |pred: &TraitPred| is_sized_pred(pred) && known_sized(&pred.ty, &sized_params, sized_types);
    let mut edges = Vec::new();
    for &(a, b) in &graph.edges {
        if a == 0 {
            continue;
        }
        let Some(End::Bound(_, p)) = end(a) else {
            continue;
        };
        match end(b) {
            Some(to) => edges.push((End::Bound(s, p), to)),
            None => {
                let pred = &graph.nodes[b].ob.pred;
                if !holds(pred) {
                    parts[p].leaves.push(pred.to_predicate());
                }
            }
        }
    }
    for (m, node) in graph.nodes.iter().enumerate() {
        if let Some(End::Bound(_, p)) = end(m) {
            edges.extend(
                node.reaches
                    .iter()
                    .map(|&t| (End::Bound(s, p), End::Impl(t))),
            );
            parts[p].leaves.extend(node.sides.iter().cloned());
        }
    }

    // The premises: each bound that no node stands for, as written.
    let mut premises = Vec::new();
    let mut from_impl = Vec::new();
    for pred in crate::names::where_predicates(&im.generics) {
        let WherePredicate::Type(pt) = pred else {
            premises.push(pred.clone());
            continue;
        };
        let mut kept = Punctuated::new();
        for bound in &pt.bounds {
            let to = match bound {
                TypeParamBound::Trait(tb) if matches!(tb.modifier, TraitBoundModifier::None) => {
                    let ob = solver.obligation(&written(pt, tb), None);
                    end(graph.index[&ob.key])
                }
                _ => None,
            };
            match to {
                Some(to) => from_impl.push((End::Impl(s), to)),
                None => kept.push(bound.clone()),
            }
        }
        if !kept.is_empty() {
            premises.push(WherePredicate::Type(PredicateType {
                bounds: kept,
                ..pt.clone()
            }));
        }
    }
    from_impl.extend(edges);
    Ok((parts, premises, from_impl))
}

/// The impls of the module, by their position, whose headers the obligation `ty: trait_path` of
/// the impl `im` unifies with, as `analyze_items` reaches them: `ty` a path type that is not a
/// parameter of `im` or a projection, and the same type and trait as [`PathKey`]s.
fn reached(
    ty: &Type,
    trait_path: &Path,
    self_path: &Path,
    type_params: &HashSet<proc_macro2::Ident>,
    im: &ItemImpl,
    index: &HashMap<(&PathKey, &PathKey), Vec<(usize, &NodeImpl)>>,
) -> Vec<usize> {
    let Type::Path(TypePath { qself: None, path }) = strip_parens(ty) else {
        return Vec::new();
    };
    if path.leading_colon.is_none() {
        let Some(first) = path.segments.first() else {
            return Vec::new();
        };
        if first.ident == "Self" || type_params.contains(&first.ident) {
            return Vec::new();
        }
    }
    let key = (PathKey::from_ref(path), PathKey::from_ref(trait_path));
    let mut trait_path = trait_path.clone();
    SelfIs::matching(self_path).visit_path_mut(&mut trait_path);
    index
        .get(&key)
        .into_iter()
        .flatten()
        .filter(|(_, target)| header_matches(target, path, &trait_path, &im.generics.params))
        .map(|&(ix, _)| ix)
        .collect()
}

// ----- rewriting a module from a graph -----------------------------------------------------------

/// `module` with the impl of each `in_module = true` node of `graph` rewritten the way the engine
/// rewrites it, as `full_resolve::process_module_with_graph` describes it, its `#[decycle]` markers
/// taken.
pub(crate) fn rewrite(module: ItemMod, graph: &Graph, decycle: &Path) -> syn::Result<ItemMod> {
    let (nodes, edges) = crate::graph::decompose(graph);
    // Any node may be written as a bound: each one must be one.
    crate::analysis::check_nodes(&nodes, &vec![true; nodes.len()])?;
    let mut module = crate::markers::without_markers(module, decycle);
    let Some((_, items)) = module.content.as_mut() else {
        return Ok(module);
    };
    let (matched, mismatched) = crate::analysis::match_impls(items, &nodes);
    if let Some(e) = mismatched.into_iter().reduce(|mut a, b| {
        a.combine(b);
        a
    }) {
        return Err(e);
    }
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (a, b, ()) in edges {
        if !out[a].contains(&b) {
            out[a].push(b);
        }
    }
    for (k, s) in matched {
        let Item::Impl(im) = &mut items[k] else {
            unreachable!("matched only impls")
        };
        rewrite_impl(im, s, &nodes, &out);
    }
    Ok(module)
}

/// What the impl of the node `s` sees of the graph, as the engine's graph of one impl: the nodes
/// reached from `s`, not through an `in_module = true` node with generic parameters other than
/// `s`. The `in_module = false` nodes of an impl are in its terms, and so are those of an impl with
/// no parameters. An edge to another impl with parameters stands for what its `in_module = false`
/// node fills in from it, which are edges of their own: it is left out.
struct View {
    /// The nodes, by their position in the graph; `s` first.
    members: Vec<usize>,
    position: HashMap<usize, usize>,
    /// The edges between them, by position in `members`.
    out: Vec<Vec<usize>>,
    /// Whether a node has an edge that is left out.
    cut: Vec<bool>,
}

impl View {
    fn of(s: usize, nodes: &[ObligationNode], out: &[Vec<usize>]) -> Self {
        let left_out =
            |y: usize| y != s && nodes[y].in_module && !nodes[y].generics.params.is_empty();
        let mut view = View {
            members: vec![s],
            position: HashMap::from([(s, 0)]),
            out: Vec::new(),
            cut: Vec::new(),
        };
        let mut stack = vec![s];
        while let Some(x) = stack.pop() {
            for &y in &out[x] {
                if !left_out(y) && !view.position.contains_key(&y) {
                    view.position.insert(y, view.members.len());
                    view.members.push(y);
                    stack.push(y);
                }
            }
        }
        for &x in &view.members {
            view.out.push(
                out[x]
                    .iter()
                    .filter_map(|y| view.position.get(y).copied())
                    .collect(),
            );
            view.cut.push(out[x].iter().any(|&y| left_out(y)));
        }
        view
    }
}

/// The bound a node stands for: its `ty: trait_path`, under its `binder`.
fn bound_of(node: &ObligationNode) -> TraitPred {
    TraitPred {
        binder: node.binder.clone(),
        bound_binder: None,
        ty: node.ty.clone(),
        path: node.trait_path.clone(),
    }
}

/// Rewrite `im`, the impl of the node `s`: each bound of it that stands for a node on a cycle of
/// its [`View`] is replaced by what that cycle depends on outside itself.
fn rewrite_impl(im: &mut ItemImpl, s: usize, nodes: &[ObligationNode], out: &[Vec<usize>]) {
    let view = View::of(s, nodes, out);
    let n = view.members.len();
    let mut composed = safegraph::VecGraph::default();
    composed.scope_mut(|mut ctx| {
        let index: Vec<_> = (0..n)
            .map(|v| {
                ctx.insert_node(v)
                    .expect("insertion into a VecGraph cannot fail")
            })
            .collect();
        for (v, targets) in view.out.iter().enumerate() {
            for &w in targets {
                ctx.insert_edge((), [index[v], index[w]])
                    .expect("both endpoints are nodes");
            }
        }
    });
    let components = crate::graph::cyclic_components(&composed);
    if components.is_empty() {
        return;
    }
    let mut component_of = vec![None; n];
    for (ci, members) in components.iter().enumerate() {
        for &v in members {
            component_of[v] = Some(ci);
        }
    }
    // A node holds when nothing in it needs stating: no premises or leaves, no edge left out, and
    // only edges to nodes that hold. `s` never does.
    let mut holds = vec![false; n];
    loop {
        let mut changed = false;
        for v in 1..n {
            let node = &nodes[view.members[v]];
            if !holds[v]
                && node.generics.where_clause.is_none()
                && !view.cut[v]
                && view.out[v].iter().all(|&w| holds[w])
            {
                holds[v] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // What each cycle depends on outside itself: the premises of the impls on it other than `s`
    // (which has its own), the leaves of its `in_module = false` nodes, and each edge that leaves
    // it to a node that does not hold.
    let deps: Vec<(Vec<TraitPred>, Vec<WherePredicate>)> = components
        .iter()
        .enumerate()
        .map(|(ci, members)| {
            let mut stated = Vec::new();
            for &v in members {
                let x = view.members[v];
                if x == s {
                    continue;
                }
                let Some(wc) = &nodes[x].generics.where_clause else {
                    continue;
                };
                let mut preds: Vec<WherePredicate> = wc.predicates.iter().cloned().collect();
                if nodes[x].in_module {
                    // Written in another impl, `Self` is that impl's type. A `Self::Out` cannot be
                    // written there: it is left out.
                    if let Type::Path(TypePath { qself: None, path }) = &nodes[x].ty {
                        let mut self_is = SelfIs::written(path);
                        preds
                            .iter_mut()
                            .for_each(|p| self_is.visit_where_predicate_mut(p));
                    }
                    preds.retain(|p| !mentions_self(p));
                }
                stated.extend(preds);
            }
            let (mut traits, sides) = split_predicates(stated.iter());
            let mut seen = HashSet::new();
            for &v in members {
                for &w in &view.out[v] {
                    if component_of[w] != Some(ci) && !holds[w] && seen.insert(w) {
                        traits.push(bound_of(&nodes[view.members[w]]));
                    }
                }
            }
            (traits, sides)
        })
        .collect();

    let self_path = match strip_parens(&im.self_ty) {
        Type::Path(TypePath { qself: None, path }) => path.clone(),
        _ => return,
    };
    let mut flattened = Vec::new();
    map_generics(&mut im.generics, |pred| {
        // The node the bound stands for: one that `s` has an edge to, with its binder, type and
        // trait, `Self` read as the impl's type.
        let binder = match (&pred.binder, &pred.bound_binder) {
            (Some(_), Some(_)) => return None,
            (binder, None) | (None, binder) => binder.clone(),
        };
        let mut ty = strip_parens(&pred.ty).clone();
        let mut path = pred.path.clone();
        let mut self_is = SelfIs::written(&self_path);
        self_is.visit_type_mut(&mut ty);
        self_is.visit_path_mut(&mut path);
        let y = *out[s].iter().find(|&&y| {
            let node = &nodes[y];
            same_tokens(&node.ty, &ty)
                && same_tokens(&node.trait_path, &path)
                && if node.in_module {
                    binder.is_none()
                } else {
                    same_tokens(&node.binder, &binder)
                }
        })?;
        let ci = component_of[*view.position.get(&y)?]?;
        if !flattened.contains(&ci) {
            flattened.push(ci);
        }
        Some(deps[ci].0.clone())
    });
    let sides: Vec<WherePredicate> = flattened
        .iter()
        .flat_map(|&ci| deps[ci].1.iter().cloned())
        .collect();
    if !sides.is_empty() {
        im.generics.make_where_clause().predicates.extend(sides);
    }
    dedup(&mut im.generics);
    drop_instances(&mut im.generics);
}
