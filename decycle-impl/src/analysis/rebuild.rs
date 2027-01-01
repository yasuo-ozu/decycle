//! Spelling a module from a [`Graph`] for the engines: the shared first step of both
//! `process_module_with_graph`s.
//!
//! The engines read a cycle from how the module spells it: a bare trait and a bare type are part of
//! it, a path is not. `rebuild` writes the impl of each `in_module = true` node in that spelling
//! from the graph alone. It reads the impl headers, to find each node's impl, but never an impl's
//! own where clause.

use super::items::{
    add_lifetime_params, name_left_out_lifetimes, node_header, path_mentions_self, FindsSelf,
    Graph, ObligationNode, PathKey, SelfIs,
};
use crate::names::strip_parens;
use crate::written::written;
use proc_macro2::{Group, Ident, Span, TokenStream, TokenTree};
use std::collections::{HashMap, HashSet};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::visit_mut::VisitMut;
use syn::{
    GenericParam, Item, ItemImpl, ItemMod, Path, PathArguments, PathSegment, PredicateType, Token,
    TraitBound, TraitBoundModifier, Type, TypeParamBound, TypePath, WhereClause, WherePredicate,
};
use template_quote::{quote, ToTokens};

/// `module` with the impl of each `in_module = true` node rewritten from `graph`:
/// - the header's trait is spelled bare (its last segment, arguments kept), and so is its self type
///   when it is written `self::X` (see below). Each node type in their arguments is respelled the
///   same way, and a `Self` in the trait's arguments is written as the self type
///   (`impl Tr<Self> for Stmt` is `impl Tr<Stmt> for Stmt`), which the engines read there;
/// - the where clause is replaced by the node's where clause (its premises), and one bound for each
///   node it has an edge to, whatever that node's `in_module`. The bound is that node's
///   `ty: trait_path` as written, under its `binder` if it has one (`for<'r> Sub<'r>: Tr<A>`), with
///   the trait spelled bare, and each node type in it respelled as in a header. So a header and a
///   bound toward it spell a node type alike, wherever it is (`Wrap<Leaf>` in both, never
///   `Wrap<self::Leaf>` in one). That holds in a bounded type that is not a path too:
///   `[Box<self::Value<S>>; 2]` is written `[Box<Value<S>>; 2]`. Bounds are not changed in any
///   other way: no argument is put in or taken out. A `Self` in a bound is written as the impl's
///   self type: `Box<Self>: Tr` in `impl Tr for List` is written `Box<List>: Tr`, which the ranked
///   engine takes (it overflows on `Box<Self>: Tr`). `analyze_items` holds most bounds so already.
///   It keeps `Self` when the self type leaves a lifetime out (`Sub<'_>`, `Leaf<&u8>`), since a
///   where clause cannot have `'_` or a bare `&`. Then those lifetimes are named in the header
///   first, and `Self` is written as the named type: `impl Tr for Sub<'_> where Box<Self>: Tr` is
///   written `impl<'__decycle_self_0> Tr for Sub<'__decycle_self_0>` with the bound
///   `Box<Sub<'__decycle_self_0>>: Tr`. So is a `Self` in the trait's arguments, which written as
///   `Sub<'_>` would be a lifetime of its own.
///
/// A node type is spelled bare only when it is written bare or `self::X`: only then does its last
/// segment name it in the module. Any other path is left as written, in the header and in every
/// bound: `crate::ast::Expr` stays `crate::ast::Expr`, also in a `mod ast` with an `Expr` of its
/// own, and `crate::other::Leaf` stays `crate::other::Leaf`, also when the module has a `Leaf` of
/// its own, which `Leaf` would name. Where a path leads cannot be seen from inside the module. The
/// engines read a type spelled by path as no cycle member, so its impl is emitted as written (an
/// opt-out). Off a cycle, that is what it means, and a wrapper on a cycle
/// (`impl<T: Tr> Tr for ::std::boxed::Box<T>`) works as one outside the module does. But an
/// `in_module = true` node whose self type is spelled by path, and which is on a cycle of the graph
/// (in a strongly connected component of two or more nodes, or with an edge to itself), is an error
/// at its impl's self type: the engines would leave it out of the cycle, and rustc would overflow
/// (`E0275`). For the cycle to go through the module's own types, spell them bare or `self::X`. A
/// bare spelling that would name a type parameter of the impl it is written into is an error too.
///
/// A node trait is spelled by its last segment. That name must be routed in the module
/// (`#[decycle] trait` or `#[decycle] use`), and must be that trait:
/// - a trait spelled bare or `self::Tr` is spelled by that name already;
/// - any other path must be routed by a `#[decycle] use` of the same path (`::syan::Parse` for
///   `#[decycle] use ::syan::Parse;`), or by a `#[decycle] use` under another name, such as a
///   trampoline announced with `macro_name` (`#[decycle] use ::syan::__tramp_Parse as Parse;`).
///   Which trait a trampoline leads to cannot be seen from the module, so it is taken for any trait
///   with that last segment, spelled by its own path or by a re-export. That holds unless the
///   module declares a trait of that name itself (`#[decycle]` or not), which the name then means;
/// - for any other path, a `use` without `#[decycle]` that binds the name to another path is an
///   error (`use crate::a::Tr;` for the trait `crate::b::Tr`): the name means what that `use`
///   binds. A glob `use` binds no name it can be seen to bind;
/// - a path to the module's own trait (`crate::ast::Tr` in `mod ast`) is not taken for it: it
///   cannot be seen to lead to this module. Spell it `Tr` or `self::Tr`.
///
/// Otherwise it is an error. This holds for the trait of each `in_module = true` node, and for the
/// trait of each bound written into one.
///
/// An impl of the module for a type that is not a path (`(X, Y)`, `&'x X`, `[X; 2]`) is no node,
/// but when its trait is the trait of an `in_module = true` node (as a [`PathKey`]), that trait is
/// spelled bare in its header too, its arguments respelled as in a node's header. The engines read
/// such an impl by its trait, as they read a node's, so a cycle through it (`(Stmt, Leaf): Tr`)
/// then is one to them. Its self type and where clause are left as written. An impl for a type
/// that is a path but no node is left as written.
///
/// For an edge to an `in_module = false` node, the bound is the node as the graph holds it. For an
/// edge to an `in_module = true` node, it is that impl's self type and trait, with a `Self` in the
/// trait's arguments read as that self type, as in its header. Each bound is located in the impl it
/// is written into, at its `where` (its self type when it has none), so a diagnostic about it
/// points there, not at the impl whose header it was copied from. Only the location moves: names
/// in it resolve as before. [`analyze_items`](super::analyze_items) makes an edge to an
/// `in_module = true` node only for a bound spelled as that self type and trait, token for token,
/// so the bound comes out as written. A caller who builds a graph by hand should add an edge to an
/// `in_module = true` node only for such a bound, too. The self type and trait are written as they
/// are, and a parameter of the impl in them (`T` in `impl<T> Tr for List<T>`) means nothing in
/// another impl.
///
/// An impl is the impl of an `in_module = true` node when its whole header (generic parameters,
/// self type and trait) is the node's, token for token. Only nodes with `in_module = true` are
/// matched: a node with `in_module = false` can have the same header. Impls with one header (one
/// per `#[cfg]`, say) take the nodes of that header in order, the order in which `analyze_items`
/// makes them; when there is one node, each such impl takes it. Other items are left as written.
///
/// An error if a node has an empty self type or trait, or is written as a bound but does not parse
/// as a where predicate (a hand-built `Type::Verbatim`, say), or if, among the nodes with
/// `in_module = true`, one has a self type that is not a path, one has a header that no impl of the
/// module has (the impl was changed after the graph was built, say), two or more have one whole
/// header but the module has another number of impls with it, one spelled by path is on a cycle,
/// two types spelled bare or two traits have the same last segment (they would be spelled alike),
/// or a trait is not the trait its last segment names in the module. The errors about one module
/// are reported together, as far as they can be.
///
/// On an error, the result is what `process_module_with_graph` emits instead:
/// [`with_module_as_given`].
pub(crate) fn rebuild(
    mut module: ItemMod,
    graph: &Graph,
    decycle: &Path,
) -> Result<ItemMod, TokenStream> {
    match rewrite(&mut module, graph, decycle) {
        Ok(()) => Ok(module),
        Err(e) => Err(with_module_as_given(e, module, decycle)),
    }
}

/// [`rebuild`], in place. On an error, `module` is left as given, except that when the impls of the
/// nodes could be found, each has only its node's premises in its where clause.
fn rewrite(module: &mut ItemMod, graph: &Graph, decycle: &Path) -> syn::Result<()> {
    let (nodes, edges) = crate::graph::decompose(graph);
    // Whether a bound is written for each node: an edge from an `in_module = true` node goes to it.
    let mut bounded = vec![false; nodes.len()];
    for (from, to, ()) in &edges {
        if nodes[*from].in_module {
            bounded[*to] = true;
        }
    }
    check_nodes(&nodes, &bounded)?;
    // Each `in_module = true` node, with the path of its self type.
    let impls = || {
        nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.in_module)
            .map(|(i, n)| (i, n, path_of(&n.ty).expect("checked in check_nodes")))
    };

    let scope = Scope::of(module, decycle);
    let mut errors = Errors::default();
    // The type of each `in_module = true` node that is spelled bare here: its last segment.
    let mut bare_types: HashMap<PathKey, Ident> = HashMap::new();
    let mut by_name: HashMap<String, &PathKey> = HashMap::new();
    for (_, node, self_path) in impls() {
        let ty = PathKey::from_ref(self_path);
        if let Some(ident) = bare_type(self_path) {
            if let Some(other) = by_name.insert(ident.to_string(), ty) {
                if other != ty {
                    errors.push(syn::Error::new(
                        node.ty.span(),
                        format!(
                            "decycle: the graph has two node types named `{ident}`, `{other}` \
                             and `{ty}`; process_module_with_graph spells both `{ident}` in this \
                             module, so these must differ"
                        ),
                    ));
                }
            }
            bare_types.insert(ty.clone(), ident.clone());
        }
    }
    // The trait of each node that is written: each `in_module = true` node's, and each trait of a
    // bound written into one. Each is spelled by its last segment.
    let mut impl_traits: HashSet<&PathKey> = HashSet::new();
    let mut traits_by_name: HashMap<String, &PathKey> = HashMap::new();
    for (i, node) in nodes.iter().enumerate() {
        if !node.in_module && !bounded[i] {
            continue;
        }
        let trait_path = PathKey::from_ref(&node.trait_path);
        if node.in_module {
            impl_traits.insert(trait_path);
        }
        let trait_ident = last_ident(&node.trait_path);
        match traits_by_name.insert(trait_ident.to_string(), trait_path) {
            Some(other) if other == trait_path => continue,
            Some(other) => errors.push(syn::Error::new(
                node.trait_path.span(),
                format!(
                    "decycle: the graph has two node traits named `{trait_ident}`, `{other}` and \
                     `{trait_path}`; process_module_with_graph spells a node's trait by its last \
                     segment, so these must differ"
                ),
            )),
            None => {}
        }
        if let Err(e) = scope.check_trait(&node.trait_path) {
            errors.push(e);
        }
    }

    let mut no_items = Vec::new();
    let items = match module.content.as_mut() {
        Some((_, items)) => items,
        None => &mut no_items,
    };

    // The impl of each `in_module = true` node, by its whole header.
    let (matched, mismatched) = match_impls(items, &nodes);
    for e in mismatched {
        errors.push(e);
    }

    // An impl on a cycle must be taken into it, which the engines do only for a type spelled bare.
    let mut impl_of: HashMap<usize, usize> = HashMap::new();
    for &(k, n) in &matched {
        impl_of.entry(n).or_insert(k);
    }
    for component in crate::graph::cyclic_components(graph) {
        for n in component {
            let node = &nodes[n];
            let Some(self_path) = node.in_module.then(|| path_of(&node.ty)).flatten() else {
                continue;
            };
            if bare_type(self_path).is_some() {
                continue;
            }
            let span = match impl_of.get(&n).map(|&k| &items[k]) {
                Some(Item::Impl(im)) => im.self_ty.span(),
                _ => node.ty.span(),
            };
            let last = last_ident(self_path);
            errors.push(syn::Error::new(
                span,
                format!(
                    "decycle: the impl of `{}` for `{}` is on a cycle of the graph, but its self \
                     type is spelled by a path, which process_module_with_graph leaves as written: \
                     the engines take only a type spelled bare into a cycle, so rustc would \
                     overflow (`E0275`); spell the module's own types bare (`{last}`) or \
                     `self::{last}`, here and in the bounds on them",
                    PathKey::from_ref(&node.trait_path),
                    PathKey::from_ref(self_path),
                ),
            ));
        }
    }

    // An impl of a node's trait for a type that is not a path (`(X, Y)`, `&'x X`) is no node, but
    // the engines read its trait as they read a node's: it is spelled bare too, so that a cycle
    // through it is one. Its trait is a node's, so it passed `check_trait`.
    let mut traits_respelled: Vec<(usize, Path)> = Vec::new();
    for (k, item) in items.iter().enumerate() {
        let Item::Impl(im) = item else { continue };
        let Some((None, trait_path, _)) = &im.trait_ else {
            continue;
        };
        let is_path = matches!(
            strip_parens(&im.self_ty),
            Type::Path(TypePath { qself: None, .. })
        );
        if is_path || !impl_traits.contains(PathKey::from_ref(trait_path)) {
            continue;
        }
        let mut respell = Respell::new(&bare_types, &im.generics);
        traits_respelled.push((k, respell.trait_path(trait_path)));
        if let Err(e) = respell.done() {
            errors.push(e);
        }
    }

    // Each matched impl as it is written, computed before any is changed, so that an error leaves
    // the module as given.
    let mut rewritten: Vec<(usize, ItemImpl)> = Vec::with_capacity(matched.len());
    for &(k, n) in &matched {
        let Item::Impl(im) = &items[k] else {
            unreachable!("matched only impls")
        };
        match rewrite_impl(im, n, &nodes, &edges, &bare_types) {
            Ok(im) => rewritten.push((k, im)),
            Err(e) => errors.push(e),
        }
    }
    if let Err(e) = errors.done() {
        // The module as given comes with the error. The bounds of the graph are taken out of
        // each matched impl's where clause, its premises kept, so that the cycle the engines did
        // not take over does not overflow too (`E0275`).
        for &(k, n) in &matched {
            if let Item::Impl(im) = &mut items[k] {
                im.generics.where_clause = nodes[n].generics.where_clause.clone();
            }
        }
        return Err(e);
    }
    for (k, trait_path) in traits_respelled {
        if let Item::Impl(ItemImpl {
            trait_: Some((_, path, _)),
            ..
        }) = &mut items[k]
        {
            *path = trait_path;
        }
    }
    for (k, im) in rewritten {
        items[k] = Item::Impl(im);
    }
    Ok(())
}

/// `im`, the impl of the `in_module = true` node `n`, as it is written: its header respelled, and
/// its where clause the node's premises and a bound for each node `n` has an edge to.
fn rewrite_impl(
    im: &ItemImpl,
    n: usize,
    nodes: &[ObligationNode],
    edges: &[(usize, usize, ())],
    bare_types: &HashMap<PathKey, Ident>,
) -> syn::Result<ItemImpl> {
    let mut im = im.clone();
    let mut respell = Respell::new(bare_types, &im.generics);
    // Where this impl's bounds are located: at its `where`, or its self type. A bound toward an
    // `in_module = true` node is that impl's header, its tokens and their locations too, so a
    // diagnostic about the bound would point at that other impl.
    let where_token = im.generics.where_clause.as_ref().map(|w| w.where_token);
    let here = where_token.map_or_else(|| im.self_ty.span(), |w| w.span);
    let (_, self_path) = node_header(&im).expect("matched only node headers");
    let mut self_path = Type::Path(TypePath {
        qself: None,
        path: self_path,
    });
    respell.visit_type_mut(&mut self_path);
    let Type::Path(TypePath {
        path: mut self_path,
        ..
    }) = self_path
    else {
        unreachable!("a path type is respelled to a path type")
    };
    let (_, trait_path, _) = im.trait_.as_mut().expect("matched only trait impls");
    *trait_path = respell.trait_path(trait_path);
    let mut bounds: Vec<WherePredicate> = edges
        .iter()
        .filter(|(from, _, ())| *from == n)
        .map(|(_, to, ())| respell.bound(&nodes[*to]))
        .collect();
    respell.done()?;
    // `Self` in the trait's arguments, and in a bound the graph keeps it in, is written as the
    // self type, which the engines read there and `Self` they do not: `impl Tr<Self> for Stmt` is
    // `impl Tr<Stmt> for Stmt`. A self type that leaves a lifetime out (`Sub<'_>`) cannot be
    // written in a where clause, and `'_` in the trait would be a lifetime of its own, so then its
    // lifetimes are named first: `impl<'__decycle_self_0> Tr for Sub<'__decycle_self_0>`.
    let mut finds = FindsSelf::default();
    bounds.iter().for_each(|b| finds.visit_where_predicate(b));
    if finds.0 || path_mentions_self(trait_path) {
        let named = name_left_out_lifetimes(&mut self_path);
        add_lifetime_params(&mut im.generics, named);
    }
    let mut self_is = SelfIs::written(&self_path);
    let (_, trait_path, _) = im.trait_.as_mut().expect("matched only trait impls");
    self_is.visit_path_mut(trait_path);
    bounds
        .iter_mut()
        .for_each(|b| self_is.visit_where_predicate_mut(b));
    *im.self_ty = Type::Path(TypePath {
        qself: None,
        path: self_path,
    });

    let mut predicates: Vec<WherePredicate> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let bounds = bounds
        .iter()
        .map(|b| located_at(b, here).expect("check_nodes checks that each bound parses again"));
    let premises = nodes[n].generics.where_clause.iter();
    let premises = premises.flat_map(|w| w.predicates.iter().cloned());
    for pred in premises.chain(bounds) {
        if seen.insert(pred.to_token_stream().to_string()) {
            predicates.push(pred);
        }
    }
    im.generics.where_clause = (!predicates.is_empty()).then(|| WhereClause {
        where_token: where_token.unwrap_or_default(),
        predicates: predicates.into_iter().collect(),
    });
    Ok(im)
}

/// Errors met in one pass, reported together.
#[derive(Default)]
struct Errors(Option<syn::Error>);

impl Errors {
    fn push(&mut self, e: syn::Error) {
        match &mut self.0 {
            Some(first) => first.combine(e),
            None => self.0 = Some(e),
        }
    }

    fn done(&mut self) -> syn::Result<()> {
        self.0.take().map_or(Ok(()), Err)
    }
}

/// The impl of each `in_module = true` node among `items`, as (item position, node position),
/// sorted by item, and an error for each header whose nodes and impls cannot be matched. An impl is
/// a node's when its whole header (generic parameters, self type and trait) is the node's, token
/// for token. The impls of one header (`#[cfg]` alternatives) take its nodes in order, or all take
/// its one node. An error when a node's header is no impl's, and when two or more nodes have a
/// header that another number of impls have. The nodes must be checked ([`check_nodes`]).
pub(crate) fn match_impls(
    items: &[Item],
    nodes: &[ObligationNode],
) -> (Vec<(usize, usize)>, Vec<syn::Error>) {
    // The `in_module = true` nodes of each whole header, in order, and the headers in the order of
    // their first node.
    let mut by_header: HashMap<String, Vec<usize>> = HashMap::new();
    let mut headers: Vec<String> = Vec::new();
    for (i, node) in nodes.iter().enumerate().filter(|(_, n)| n.in_module) {
        let self_path = path_of(&node.ty).expect("checked in check_nodes");
        let header = header_key(&node.generics.params, self_path, &node.trait_path);
        let nodes_of = by_header.entry(header.clone()).or_default();
        if nodes_of.is_empty() {
            headers.push(header);
        }
        nodes_of.push(i);
    }
    let mut errors = Vec::new();
    // The impl of each `in_module = true` node, by its whole header. The impls of one header
    // (`#[cfg]` alternatives) take its nodes in order, or all take its one node.
    let mut impls_by_header: HashMap<String, Vec<usize>> = HashMap::new();
    for (k, item) in items.iter().enumerate() {
        let Item::Impl(im) = item else { continue };
        let Some((trait_path, self_path)) = node_header(im) else {
            continue;
        };
        let header = header_key(&im.generics.params, &self_path, &trait_path);
        if by_header.contains_key(&header) {
            impls_by_header.entry(header).or_default().push(k);
        }
    }
    let mut matched: Vec<(usize, usize)> = Vec::new();
    for header in &headers {
        let nodes_of = &by_header[header];
        let impls_of = impls_by_header.get(header).map_or(&[][..], Vec::as_slice);
        match nodes_of[..] {
            [n] if !impls_of.is_empty() => matched.extend(impls_of.iter().map(|&k| (k, n))),
            _ if nodes_of.len() == impls_of.len() => {
                matched.extend(impls_of.iter().copied().zip(nodes_of.iter().copied()))
            }
            _ => {
                let node = &nodes[nodes_of[impls_of.len().min(nodes_of.len() - 1)]];
                let self_path = path_of(&node.ty).expect("checked in check_nodes");
                let header = header_written(&node.generics.params, self_path, &node.trait_path);
                let message = if impls_of.is_empty() {
                    format!(
                        "decycle: the graph has a node with `in_module = true` and the header \
                         `{header}`, but the module has no impl with it; a node is matched to \
                         the impl with its whole header, token for token, so build the graph \
                         from the impls as they are given"
                    )
                } else {
                    format!(
                        "decycle: the graph has {} nodes with `in_module = true` and the header \
                         `{header}`, but the module has {} impls with it; the nodes of one header \
                         are matched to its impls in order, so there must be as many of each",
                        nodes_of.len(),
                        impls_of.len()
                    )
                };
                errors.push(syn::Error::new(node.ty.span(), message));
            }
        }
    }
    matched.sort_unstable();
    (matched, errors)
}

/// An error if a node cannot be written: one with an empty self type or trait, one with
/// `in_module = true` whose self type is not a path, or one that a bound is written for (`bounded`)
/// whose `ty: trait_path`, under its binder, does not parse as a where predicate (a
/// `Type::Verbatim` of other tokens, say).
pub(crate) fn check_nodes(nodes: &[ObligationNode], bounded: &[bool]) -> syn::Result<()> {
    for (i, node) in nodes.iter().enumerate() {
        let empty = if is_empty_type(&node.ty) {
            Some("self type")
        } else if node.trait_path.segments.is_empty() {
            Some("trait")
        } else {
            None
        };
        if let Some(what) = empty {
            return Err(syn::Error::new(
                Span::call_site(),
                format!(
                    "decycle: node {i} of the graph has an empty {what}; every node needs a self \
                     type and a trait"
                ),
            ));
        }
        if node.in_module && path_of(&node.ty).is_none() {
            return Err(syn::Error::new(
                node.ty.span(),
                format!(
                    "decycle: node {i} of the graph has `in_module = true` and the self type `{}`, \
                     which is not a path; an impl of the module is a node only when its self type \
                     is a path",
                    written(&node.ty)
                ),
            ));
        }
        let bare_trait = Path::from(node.trait_path.segments.last().cloned().expect("checked"));
        if bounded[i] && located_at(&predicate(node, bare_trait), Span::call_site()).is_none() {
            return Err(syn::Error::new(
                node.ty.span(),
                format!(
                    "decycle: node {i} of the graph, `{}: {}`, is written as a bound, but it does \
                     not parse as a where predicate; a node's self type must be a type that can \
                     be the bounded type of one",
                    written(&node.ty),
                    PathKey::from_ref(&node.trait_path)
                ),
            ));
        }
    }
    Ok(())
}

/// The where predicate `ty: trait_path` of `node`, under its binder, with `trait_path` in place of
/// the node's trait.
fn predicate(node: &ObligationNode, trait_path: Path) -> WherePredicate {
    WherePredicate::Type(PredicateType {
        lifetimes: node.binder.clone(),
        bounded_ty: node.ty.clone(),
        colon_token: Default::default(),
        bounds: Punctuated::from_iter([TypeParamBound::Trait(TraitBound {
            paren_token: None,
            modifier: TraitBoundModifier::None,
            lifetimes: None,
            path: trait_path,
        })]),
    })
}

/// `pred` with each token located at `here`, its name resolution kept (`Span::located_at`): a
/// diagnostic about it points at `here`, and `$crate` or a macro's hygiene still resolve as before.
/// `None` when the moved tokens do not parse as a where predicate again, which [`check_nodes`]
/// rules out for the bounds that are written.
fn located_at(pred: &WherePredicate, here: Span) -> Option<WherePredicate> {
    fn relocate(stream: TokenStream, here: Span) -> TokenStream {
        stream
            .into_iter()
            .map(|tt| match tt {
                TokenTree::Group(group) => {
                    let mut moved = Group::new(group.delimiter(), relocate(group.stream(), here));
                    moved.set_span(group.span().located_at(here));
                    TokenTree::Group(moved)
                }
                mut tt => {
                    tt.set_span(tt.span().located_at(here));
                    tt
                }
            })
            .collect()
    }
    syn::parse2(relocate(pred.to_token_stream(), here)).ok()
}

/// What names mean in the module, as far as the rebuild needs: the traits it declares, the traits
/// it routes, and the names its plain `use`s bind.
struct Scope {
    /// The idents of the module's own traits, `#[decycle]` or not.
    traits: HashSet<Ident>,
    /// How each name a routed trait has here is routed.
    routes: HashMap<Ident, Route>,
    /// The paths each name is bound to by a `use` with no `#[decycle]`.
    uses: HashMap<Ident, Vec<Path>>,
}

/// How a trait is routed by a name in the module.
enum Route {
    /// The module's own `#[decycle] trait`.
    Own,
    /// A `#[decycle] use` under the name of what it uses, with the path it binds the name to
    /// (`crate::outer::Tr` for `#[decycle] use crate::outer::Tr;`).
    Use(Path),
    /// A `#[decycle] use` under another name (`#[decycle] use crate::outer::__tramp_Tr as Tr;`): a
    /// trampoline announced with `macro_name`, or an alias. Which trait it leads to cannot be seen
    /// from the module, through re-exports.
    Rename,
}

impl Scope {
    fn of(module: &ItemMod, decycle: &Path) -> Self {
        let decycle_crate = decycle.segments.first().map(|s| &s.ident);
        let marked = |attrs: &[syn::Attribute]| {
            attrs
                .iter()
                .any(|a| crate::names_decycle_attribute(a, decycle_crate))
        };
        let mut scope = Scope {
            traits: HashSet::new(),
            routes: HashMap::new(),
            uses: HashMap::new(),
        };
        for item in module.content.iter().flat_map(|(_, items)| items) {
            match item {
                Item::Trait(t) => {
                    scope.traits.insert(t.ident.clone());
                    if marked(&t.attrs) {
                        scope.routes.insert(t.ident.clone(), Route::Own);
                    }
                }
                Item::Use(u) if marked(&u.attrs) => {
                    for (local, path) in use_bindings(u) {
                        let route = if local == *last_ident(&path) {
                            Route::Use(path)
                        } else {
                            Route::Rename
                        };
                        scope.routes.insert(local, route);
                    }
                }
                Item::Use(u) => {
                    for (local, path) in use_bindings(u) {
                        scope.uses.entry(local).or_default().push(path);
                    }
                }
                _ => {}
            }
        }
        scope
    }

    /// Whether the node trait `path` is routed here by its last segment, and that name is it. A
    /// trait spelled bare or `self::Tr` is: it is spelled by that name already. Any other path
    /// is, when no plain `use` binds the name to another path, and the name is routed by a
    /// `#[decycle] use` of the same path, or by a `#[decycle] use` under another name (a
    /// trampoline) in a module that declares no trait of that name.
    fn check_trait(&self, path: &Path) -> syn::Result<()> {
        let name = last_ident(path);
        // The path without its arguments, for a `use` in a message.
        let mut bare = path.clone();
        if let Some(last) = bare.segments.last_mut() {
            last.arguments = PathArguments::None;
        }
        let Some(route) = self.routes.get(name) else {
            return Err(syn::Error::new(
                path.span(),
                format!(
                    "decycle: the trait `{}` of the graph is not routed in this module by its last \
                     segment; add `#[decycle] use {};` (or mark the module's trait `#[decycle]`)",
                    PathKey::from_ref(path),
                    written(&bare)
                ),
            ));
        };
        if is_bare_or_self(path) {
            return Ok(());
        }
        let trait_key = PathKey::from_ref(path);
        let used = self.uses.get(name).into_iter().flatten();
        if let Some(other) = used.map(PathKey::from_ref).find(|&used| used != trait_key) {
            return Err(syn::Error::new(
                path.span(),
                format!(
                    "decycle: the trait `{trait_key}` of the graph would be spelled `{name}` in \
                     this module, but `{name}` here is `{other}`, which a `use` binds; if the \
                     impls mean that trait, spell it `{other}`, or else take out the `use` and \
                     route `{bare}` as `{name}` (`#[decycle] use {bare};`, or \
                     `#[decycle] use path::to::trampoline as {name};`)",
                    bare = written(&bare)
                ),
            ));
        }
        let advice = match route {
            Route::Use(used) if PathKey::from_ref(used) == trait_key => return Ok(()),
            // Where a trampoline leads cannot be seen from here, so it is trusted, unless the
            // module declares a trait of this name: the name means that trait.
            Route::Rename if !self.traits.contains(name) => return Ok(()),
            Route::Use(used) => {
                let used = PathKey::from_ref(used);
                format!(
                    "`{used}`; if the impls mean that trait, spell it `{used}`, or else route the \
                     trampoline of `{trait_key}` as `{name}` instead \
                     (`#[decycle] use path::to::trampoline as {name};`)"
                )
            }
            Route::Own | Route::Rename => format!(
                "the module's own trait; if the impls mean that trait, spell it `{name}` or \
                 `self::{name}`, or else give the module's trait another name"
            ),
        };
        Err(syn::Error::new(
            path.span(),
            format!(
                "decycle: the trait `{trait_key}` of the graph would be spelled `{name}` in this \
                 module, but `{name}` here is {advice}"
            ),
        ))
    }
}

/// Whether `path` is spelled bare (`X`) or `self::X`: the two spellings that name, in the module,
/// what its last segment alone names.
fn is_bare_or_self(path: &Path) -> bool {
    let mut segments = path.segments.iter();
    path.leading_colon.is_none()
        && match (segments.next(), segments.next(), segments.next()) {
            (Some(_), None, None) => true,
            (Some(first), Some(_), None) => first.ident == "self" && first.arguments.is_none(),
            _ => false,
        }
}

/// The bare ident the node type `path` is spelled by in the module: its last segment, when it is
/// written bare or `self::X`. `None` when it must stay as written.
fn bare_type(path: &Path) -> Option<&Ident> {
    is_bare_or_self(path).then(|| last_ident(path))
}

/// The names a `use` binds, each with the path it binds it to: `use crate::m::{Tr, Other as O};`
/// binds `Tr` to `crate::m::Tr` and `O` to `crate::m::Other`. A glob binds none.
fn use_bindings(item: &syn::ItemUse) -> Vec<(Ident, Path)> {
    fn walk(tree: &syn::UseTree, prefix: &mut Vec<Ident>, out: &mut Vec<(Ident, Vec<Ident>)>) {
        match tree {
            syn::UseTree::Path(p) => {
                prefix.push(p.ident.clone());
                walk(&p.tree, prefix, out);
                prefix.pop();
            }
            // `use m::{self}` binds `m`.
            syn::UseTree::Name(n) if n.ident == "self" => {
                if let Some(last) = prefix.last() {
                    out.push((last.clone(), prefix.clone()));
                }
            }
            syn::UseTree::Name(n) => {
                let mut path = prefix.clone();
                path.push(n.ident.clone());
                out.push((n.ident.clone(), path));
            }
            syn::UseTree::Rename(r) => {
                let mut path = prefix.clone();
                path.push(r.ident.clone());
                out.push((r.rename.clone(), path));
            }
            syn::UseTree::Glob(_) => {}
            syn::UseTree::Group(g) => g.items.iter().for_each(|t| walk(t, prefix, out)),
        }
    }
    let mut out = Vec::new();
    walk(&item.tree, &mut Vec::new(), &mut out);
    out.into_iter()
        .map(|(local, segments)| {
            let path = Path {
                leading_colon: item.leading_colon,
                segments: segments.into_iter().map(PathSegment::from).collect(),
            };
            (local, path)
        })
        .collect()
}

/// What `process_module_with_graph` gives when [`rebuild`] fails: the error, and the module that
/// [`rewrite`] left (as given, the graph's bounds taken out of the node impls), its `#[decycle]`
/// markers taken. Without the module, each use of one of its items would add an error of its own
/// (`E0432`), and with those bounds, a cycle the engines did not take over would overflow
/// (`E0275`).
fn with_module_as_given(err: syn::Error, module: ItemMod, decycle: &Path) -> TokenStream {
    let err = err.to_compile_error();
    let module = crate::markers::without_markers(module, decycle);
    quote! { #err #module }
}

/// A whole header as one string: `impl < S , A > Parse < A > for Expr < S >`.
/// Two impls have one header when they have one string.
fn header_key(
    params: &Punctuated<GenericParam, Token![,]>,
    ty: &Path,
    trait_path: &Path,
) -> String {
    let params: Vec<String> = params
        .iter()
        .map(|param| param.to_token_stream().to_string())
        .collect();
    let params = if params.is_empty() {
        String::new()
    } else {
        format!("< {} > ", params.join(" , "))
    };
    format!(
        "impl {params}{} for {}",
        trait_path.to_token_stream(),
        ty.to_token_stream()
    )
}

/// A whole header as written, for a message: `impl<S, A> Parse<A> for Expr<S>`.
fn header_written(
    params: &Punctuated<GenericParam, Token![,]>,
    ty: &Path,
    trait_path: &Path,
) -> String {
    let params = (!params.is_empty()).then(|| quote!(<#params>));
    written(&quote!(impl #params #trait_path for #ty))
}

/// The path of `ty`, when it is a path type with no `<X as T>`: the only kind of self type an
/// `in_module = true` node has.
fn path_of(ty: &Type) -> Option<&Path> {
    match ty {
        Type::Path(TypePath { qself: None, path }) => Some(path),
        _ => None,
    }
}

/// Whether `ty` is empty: a path type with no segments, or no tokens at all.
fn is_empty_type(ty: &Type) -> bool {
    match ty {
        Type::Path(TypePath { path, .. }) => path.segments.is_empty(),
        ty => ty.to_token_stream().is_empty(),
    }
}

/// The ident of `path`'s last segment. `rebuild` has checked that every node's paths have one.
fn last_ident(path: &Path) -> &Ident {
    &path
        .segments
        .last()
        .expect("rebuild checks that a node's path has a segment")
        .ident
}

/// The node types of the module spelled bare where [`bare_type`] allows it, in the header of
/// one impl and the bounds written into it. A node type whose bare spelling would name a type
/// parameter of that impl is an error (`done`), not a guess.
struct Respell<'a> {
    bare_types: &'a HashMap<PathKey, Ident>,
    params: HashSet<Ident>,
    error: Option<syn::Error>,
}

impl<'a> Respell<'a> {
    fn new(bare_types: &'a HashMap<PathKey, Ident>, generics: &syn::Generics) -> Self {
        Respell {
            bare_types,
            params: crate::names::type_param_idents(generics),
            error: None,
        }
    }

    /// `path`'s last segment alone, with its arguments, node types in them respelled.
    fn trait_path(&mut self, path: &Path) -> Path {
        let mut path = Path::from(
            path.segments
                .last()
                .expect("rebuild checks that a node's path has a segment")
                .clone(),
        );
        self.visit_path_mut(&mut path);
        path
    }

    /// The bound an edge to `node` stands for, whatever its `in_module`: its `ty: trait_path` as
    /// written, under its `binder` (on the predicate), with the trait spelled bare and the node
    /// types in it respelled, wherever they are in `ty`. A `Self` in the trait's arguments of an
    /// `in_module = true` node is that node's self type, so it is written as that type, as in the
    /// node's header; a `Self` in another node is the `Self` of the impl the bound is written into.
    fn bound(&mut self, node: &ObligationNode) -> WherePredicate {
        let mut trait_path = node.trait_path.clone();
        if node.in_module {
            if let Some(self_path) = path_of(&node.ty) {
                SelfIs::written(self_path).visit_path_mut(&mut trait_path);
            }
        }
        let trait_path = self.trait_path(&trait_path);
        let mut bound = predicate(node, trait_path);
        if let WherePredicate::Type(pt) = &mut bound {
            self.visit_type_mut(&mut pt.bounded_ty);
        }
        bound
    }

    /// The first error met, if any.
    fn done(&mut self) -> syn::Result<()> {
        self.error.take().map_or(Ok(()), Err)
    }
}

impl VisitMut for Respell<'_> {
    fn visit_type_path_mut(&mut self, tp: &mut TypePath) {
        if tp.qself.is_none() && !tp.path.segments.is_empty() {
            if let Some(ident) = self.bare_types.get(PathKey::from_ref(&tp.path)) {
                let respelled = tp.path.segments.len() > 1;
                if respelled && self.params.contains(ident) && self.error.is_none() {
                    self.error = Some(syn::Error::new(
                        tp.path.span(),
                        format!(
                            "decycle: the node type `{}` would be spelled `{ident}` in this impl, \
                             which names its type parameter `{ident}`; rename the parameter",
                            PathKey::from_ref(&tp.path)
                        ),
                    ));
                }
                let args = tp.path.segments.last().map(|s| s.arguments.clone());
                tp.path = Path::from(PathSegment {
                    ident: ident.clone(),
                    arguments: args.unwrap_or(PathArguments::None),
                });
            }
        }
        syn::visit_mut::visit_type_path_mut(self, tp);
    }
}
