//! The obligation graph of `crate::analysis::analyze_announced`: the graph of
//! `crate::analysis::analyze_items`, with each bound followed the way the solver follows it. And
//! the rewrite of a module from such a graph, for `flatten_bounds::process_module_with_graph`
//! ([`rewrite`]).
//!
//! For each impl of a listed trait (its `in_module = true` node), the solver's graph of the impl is
//! built ([`Solver::explore`]), with the impl's header as the root and its `where` bounds below.
//! An obligation is followed through the impls of the module whose headers it unifies with, as
//! `analyze_items` finds them (an edge to each), and through the one of them that it matches one
//! way, which fills in its predicates (two are an error: `#[cfg]` is not evaluated). Through no
//! impl with a node, it is followed through an impl of the module with no node (`(A, B)`), a rule,
//! then an impl of an announced type. The obligations that something matched become
//! `in_module = false` nodes, and the others are leaves: premises of the impl when the impl writes
//! them, and else stored in the node that needs them. A node whose proof has a [`Gap`] has no
//! where clause: its leaves are not known.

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
    check_projections, dedup, display, drop_instances, is_sized_pred, key, known_sized,
    map_generics, maybe_sized_params, mentions_self, module_sized_types, split_predicates, Builder,
    Gap, Listed, Proof, Solver, TraitPred,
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
    // As the solver reads the impls of the module: their elided lifetimes named. Those with no
    // node (`impl<A: Tr, B: Tr> Tr for (A, B)`) prove bounds too.
    let named: Vec<ItemImpl> = impls.iter().map(|(im, _)| super::name_elided(im)).collect();
    let others: Vec<ItemImpl> = items
        .iter()
        .filter_map(|item| match item {
            Item::Impl(im) if NodeImpl::of(im, traits).is_none() => Some(super::name_elided(im)),
            _ => None,
        })
        .collect();
    let solver = Solver::listed(
        &working,
        &named,
        &others,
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

    // An `in_module = false` node with no binder and no leaves, whose proof left nothing out and
    // whose one edge goes to an `in_module = true` node with its `ty` and `trait_path`, token for
    // token, gives that node its place.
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
                    && part.known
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
                            // Its leaves, an empty where clause when there are none, or `None`
                            // when they are not known.
                            let mut generics = Generics {
                                where_clause: None,
                                ..impls[s].0.generics.clone()
                            };
                            if part.known {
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
    /// Its proof left nothing out ([`Gap`]): `leaves` is all it needs.
    known: bool,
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
    // Two impls that one obligation matches one way: without `#[cfg]`, rustc rejects them
    // (`E0119`), so one of them is not compiled, and which one is not known here.
    let mut overlap = None;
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
            return solver
                .expand_others(ob, &receiver)
                .or_else(|| solver.expand_outside(ob, &receiver));
        }
        // Their predicates, through the one the obligation matches one way, with parameters: one
        // without has its node's edges. Through none, what proves it is not known.
        let mut filled = reached
            .iter()
            .filter_map(|&t| solver.expand_through(t, ob, &receiver).map(|p| (t, p)));
        let first = filled.next();
        if let (Some((a, _)), Some((b, _))) = (&first, filled.next()) {
            overlap.get_or_insert_with(|| overlapping(&ob.pred, &named[*a], &named[b]));
        }
        let proof = match first {
            Some((t, proof)) if !named[t].generics.params.is_empty() => proof,
            Some(_) => Proof::default(),
            None => Proof {
                gaps: vec![Gap::Unmatched],
                ..Proof::default()
            },
        };
        Some(Proof {
            reaches: reached,
            ..proof
        })
    })?;
    if let Some(failure) = overlap {
        return Err(failure);
    }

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
                known: graph.nodes[m].gaps.is_empty(),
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

/// The header of `im`, as the solver reads it, for a message: `impl<T: Tr> Tr for Wrap<T>`. The
/// lifetimes it names for elided ones are `'_` again.
fn header(im: &ItemImpl) -> String {
    struct Unname;
    impl VisitMut for Unname {
        fn visit_lifetime_mut(&mut self, lt: &mut syn::Lifetime) {
            if lt.ident.to_string().starts_with(super::ELIDED) {
                *lt = syn::Lifetime::new("'_", lt.span());
            }
        }
    }
    let mut im = im.clone();
    im.items.clear();
    im.generics.where_clause = None;
    im.generics.params = std::mem::take(&mut im.generics.params)
        .into_iter()
        .filter(|param| {
            !matches!(param, syn::GenericParam::Lifetime(l)
                if l.lifetime.ident.to_string().starts_with(super::ELIDED))
        })
        .collect();
    if im.generics.params.is_empty() {
        im.generics.lt_token = None;
        im.generics.gt_token = None;
    }
    Unname.visit_item_impl_mut(&mut im);
    let trait_path = im.trait_.as_ref().map(|(_, path, _)| path);
    display(&template_quote::quote!(impl #{&im.generics} #trait_path for #{&im.self_ty}))
}

/// The error for the obligation `pred`, which the impls `a` and `b` both match one way.
fn overlapping(pred: &TraitPred, a: &ItemImpl, b: &ItemImpl) -> Failure {
    Failure::spanned(
        &pred.ty,
        format!(
            "decycle: `{}` matches two impls of the module, `{}` and `{}`; the graph is built \
             without evaluating `#[cfg]`, so which of them exists is not known",
            display(&pred.to_predicate()),
            header(a),
            header(b)
        ),
    )
    .help(
        "evaluate the `#[cfg]` of the impls before building the graph, and give it only the \
         impls that exist",
    )
}

// ----- rewriting a module from a graph -----------------------------------------------------------

/// `module` with the impl of each `in_module = true` node of `graph` rewritten the way the engine
/// rewrites it, as `flatten_bounds::process_module_with_graph` describes it, its `#[decycle]`
/// markers taken.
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
    // The impls of the module, as the solver reads them, each with its node if it has one.
    let impls: Vec<(ItemImpl, Option<usize>)> = items
        .iter()
        .enumerate()
        .filter_map(|(k, item)| match item {
            Item::Impl(im) if im.trait_.is_some() => {
                let node = matched.iter().find(|(at, _)| *at == k).map(|(_, n)| *n);
                Some((super::name_elided(im), node))
            }
            _ => None,
        })
        .collect();
    let sized_types = module_sized_types(items);
    let solver = Solver::new(&[], &[], &[], &sized_types);
    let rewriter = Rewriter {
        nodes: &nodes,
        out: &out,
        impls: &impls,
        solver: &solver,
    };
    for (k, s) in matched {
        let Item::Impl(im) = &mut items[k] else {
            unreachable!("matched only impls")
        };
        rewriter.rewrite_impl(im, s).map_err(Failure::into_syn)?;
    }
    Ok(module)
}

/// What the rewrite of a module from a graph reads: the nodes of the graph, the edges from each,
/// and the impls of the module, each with its node if it has one.
struct Rewriter<'a> {
    nodes: &'a [ObligationNode],
    out: &'a [Vec<usize>],
    impls: &'a [(ItemImpl, Option<usize>)],
    /// A solver with no traits, to read what an impl needs for a node.
    solver: &'a Solver<'a>,
}

/// What the impl of the node `s` sees of the graph, as the engine's graph of one impl: the nodes
/// reached from `s`, not through an `in_module = true` node with generic parameters other than
/// `s`. The `in_module = false` nodes of an impl are in its terms, and so are those of an impl with
/// no parameters. An edge to another impl with parameters stands for what its `in_module = false`
/// node fills in from it, which are edges of their own: it is left out. An impl with an elided
/// lifetime in its header (`impl Tr for &Foo`) has a parameter too, though it declares none.
struct View {
    /// The nodes, by their position in the graph; `s` first.
    members: Vec<usize>,
    position: HashMap<usize, usize>,
    /// The edges between them, by position in `members`.
    out: Vec<Vec<usize>>,
    /// Whether a node has an edge that is left out.
    cut: Vec<bool>,
    /// Whether a node is in the terms of `s`: reached from it through no other `in_module = true`
    /// node. The others are of an impl with no parameters, where `Self` is another type.
    own: Vec<bool>,
}

impl View {
    fn of(s: usize, nodes: &[ObligationNode], out: &[Vec<usize>]) -> Self {
        let left_out = |y: usize| {
            y != s
                && nodes[y].in_module
                && (!nodes[y].generics.params.is_empty()
                    || super::has_elided(&nodes[y].ty, &nodes[y].trait_path))
        };
        let mut view = View {
            members: vec![s],
            position: HashMap::from([(s, 0)]),
            out: Vec::new(),
            cut: Vec::new(),
            own: Vec::new(),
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
        view.own = vec![false; view.members.len()];
        view.own[0] = true;
        let mut stack = vec![0];
        while let Some(v) = stack.pop() {
            for &w in &view.out[v] {
                if !view.own[w] && !nodes[view.members[w]].in_module {
                    view.own[w] = true;
                    stack.push(w);
                }
            }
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

/// Whether `node` stands for the bound `pred`: the same `for<..>` (none for an impl), type, and
/// trait with its arguments, by their tokens.
fn stands_for(node: &ObligationNode, pred: &TraitPred) -> bool {
    let binder = pred.binder.as_ref().or(pred.bound_binder.as_ref());
    let binder_ok = if node.in_module {
        binder.is_none()
    } else {
        key(&node.binder) == key(&binder)
    };
    binder_ok
        && key(strip_parens(&node.ty)) == key(strip_parens(&pred.ty))
        && PathKey::from_ref(&node.trait_path) == PathKey::from_ref(&pred.path)
        && key(&node.trait_path.segments.last().map(|s| &s.arguments))
            == key(&pred.path.segments.last().map(|s| &s.arguments))
}

/// Whether the where clause of `node` says all that it needs: the premises of an impl, `None` when
/// there are none, or the leaves of an `in_module = false` node, where `None` says they are not
/// known.
fn stated(node: &ObligationNode) -> bool {
    node.in_module || node.generics.where_clause.is_some()
}

/// Whether the where clause of `node` is empty, and says so ([`stated`]).
fn needs_nothing(node: &ObligationNode) -> bool {
    stated(node)
        && node
            .generics
            .where_clause
            .as_ref()
            .map_or(true, |w| w.predicates.is_empty())
}

impl Rewriter<'_> {
    /// Rewrite `im`, the impl of the node `s`: each bound of it that stands for a node on a cycle
    /// of its [`View`] is replaced by what that cycle depends on outside itself. An error for a
    /// cycle through a node that does not say what it needs, and that the impls of the module do
    /// not tell either ([`check_unknown`](Self::check_unknown)), and for a bound on an associated
    /// type of a node on the impl's own cycle.
    fn rewrite_impl(&self, im: &mut ItemImpl, s: usize) -> Result<(), Failure> {
        let (nodes, out) = (self.nodes, self.out);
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
            return Ok(());
        }
        let mut component_of = vec![None; n];
        for (ci, members) in components.iter().enumerate() {
            for &v in members {
                component_of[v] = Some(ci);
            }
        }
        // A node holds when nothing in it needs stating: no premises or leaves, and it says so, no
        // edge left out, and only edges to nodes that hold. `s` never does.
        let mut holds = vec![false; n];
        loop {
            let mut changed = false;
            for v in 1..n {
                if !holds[v]
                    && needs_nothing(&nodes[view.members[v]])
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
        // The bound of a node, to state in this impl. `Self` in a node of another impl (one with
        // no parameters) is that impl's type, which cannot be written here: such a bound is left
        // out. That impl states it, as a fact with no parameters, which rustc checks there.
        let carried = |v: usize, pred: &WherePredicate| view.own[v] || !mentions_self(pred);
        // What each cycle depends on outside itself: the premises of the impls on it other than `s`
        // (which has its own), the leaves of its `in_module = false` nodes, and each edge that
        // leaves it to a node that does not hold.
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
                        // Written in another impl, `Self` is that impl's type.
                        if let Type::Path(TypePath { qself: None, path }) = &nodes[x].ty {
                            let mut self_is = SelfIs::written(path);
                            preds
                                .iter_mut()
                                .for_each(|p| self_is.visit_where_predicate_mut(p));
                        }
                    }
                    preds.retain(|p| carried(v, p));
                    stated.extend(preds);
                }
                let (mut traits, sides) = split_predicates(stated.iter());
                let mut seen = HashSet::new();
                for &v in members {
                    for &w in &view.out[v] {
                        if component_of[w] != Some(ci) && !holds[w] && seen.insert(w) {
                            let node = &nodes[view.members[w]];
                            let mut bound = bound_of(node);
                            if node.in_module {
                                if let Type::Path(TypePath { qself: None, path }) = &node.ty {
                                    SelfIs::written(path).visit_path_mut(&mut bound.path);
                                }
                            }
                            if carried(w, &bound.to_predicate()) {
                                traits.push(bound);
                            }
                        }
                    }
                }
                (traits, sides)
            })
            .collect();

        let self_path = match strip_parens(&im.self_ty) {
            Type::Path(TypePath { qself: None, path }) => path.clone(),
            _ => return Ok(()),
        };
        let mut flattened = Vec::new();
        let mut failure = None;
        let mut checked = HashSet::new();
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
            // A node on the cycle that does not say what it needs: the impls of the module tell
            // it, or the bound cannot be replaced.
            if checked.insert(ci) {
                let unknown = components[ci]
                    .iter()
                    .map(|&v| view.members[v])
                    .filter(|&x| !stated(&nodes[x]));
                for x in unknown {
                    if let Err(e) = self.check_unknown(x, pred) {
                        failure.get_or_insert(e);
                        return None;
                    }
                }
            }
            if failure.is_some() {
                return None;
            }
            if !flattened.contains(&ci) {
                flattened.push(ci);
            }
            Some(deps[ci].0.clone())
        });
        if let Some(failure) = failure {
            return Err(failure);
        }
        let sides: Vec<WherePredicate> = flattened
            .iter()
            .flat_map(|&ci| deps[ci].1.iter().cloned())
            .collect();
        if !sides.is_empty() {
            im.generics.make_where_clause().predicates.extend(sides);
        }
        dedup(&mut im.generics);
        drop_instances(&mut im.generics, &im.self_ty);
        // A bound on an associated type of a node on the impl's own cycle: rustc proves the node
        // to read the type, which needs this impl again.
        if let Some(root_ci) = component_of[0] {
            check_projections(&im.generics, |projected| {
                let mut projected = projected.clone();
                SelfIs::written(&self_path).visit_type_mut(&mut projected.ty);
                components[root_ci]
                    .iter()
                    .any(|&v| stands_for(&nodes[view.members[v]], &projected))
            })?;
        }
        Ok(())
    }

    /// Check what the `in_module = false` node `x` needs, when its where clause does not say
    /// (`None`): each impl of the module that proves it, one way, must need only what its edges
    /// show, or hold anyway (`Stmt: Sized`). One with no parameters that it has an edge to shows
    /// what it needs in its own node. An error at `at`, the bound of the impl being rewritten whose
    /// cycle goes through `x`, when an impl needs more, when its proof leaves something out, or
    /// when no impl of the module proves `x`.
    fn check_unknown(&self, x: usize, at: &TraitPred) -> Result<(), Failure> {
        let node = &self.nodes[x];
        let through = bound_of(node);
        let receiver = Params::of_params(&node.generics.params);
        let ob = self.solver.obligation(&through, None);
        let maybe = maybe_sized_params(&node.generics);
        let sized: HashSet<String> = receiver
            .names
            .iter()
            .filter(|name| !receiver.consts.contains(*name) && !maybe.contains(*name))
            .cloned()
            .collect();
        let shown = |pred: &TraitPred| {
            (is_sized_pred(pred) && known_sized(&pred.ty, &sized, self.solver.sized_types))
                || self.out[x]
                    .iter()
                    .any(|&z| stands_for(&self.nodes[z], pred))
        };
        let mut proved = false;
        for (im, of) in self.impls {
            let Some((_, path, _)) = &im.trait_ else {
                continue;
            };
            if PathKey::from_ref(path) != PathKey::from_ref(&node.trait_path) {
                continue;
            }
            let Some(proof) = self.solver.fill_in(im, &ob, &receiver) else {
                continue;
            };
            proved = true;
            if let Some(gap) = proof.gaps.first() {
                return Err(gap.failure(&at.to_predicate(), &through));
            }
            if im.generics.params.is_empty() && of.is_some_and(|y| self.out[x].contains(&y)) {
                continue;
            }
            let missing = proof
                .children
                .iter()
                .map(|child| &child.pred)
                .find(|pred| !shown(pred))
                .map(|pred| display(&pred.to_predicate()))
                .or_else(|| proof.sides.first().map(display));
            if let Some(missing) = missing {
                return Err(Failure::spanned(
                    &at.to_predicate(),
                    format!(
                        "decycle: this bound is on a cycle through `{}`, and `{}` needs `{}` for \
                         it, which the graph does not show",
                        display(&through.to_predicate()),
                        header(im),
                        missing
                    ),
                )
                .help(
                    "the node's where clause is `None`, so what it needs is read from the impl \
                     that proves it; give the graph a node for the bound with an edge to it, or \
                     store the bound in the node's where clause, as `analyze_announced` does",
                ));
            }
        }
        if !proved {
            return Err(Failure::spanned(
                &at.to_predicate(),
                format!(
                    "decycle: this bound is on a cycle through `{}`, and the graph does not show \
                     what that needs: its node's where clause is `None`, and no impl of the \
                     module proves it as written",
                    display(&through.to_predicate())
                ),
            )
            .help(
                "store what the node needs in its where clause, as `analyze_announced` does (an \
                 empty where clause says it needs nothing)",
            ));
        }
        Ok(())
    }
}
