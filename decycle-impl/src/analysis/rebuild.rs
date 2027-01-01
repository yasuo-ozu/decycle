//! Spelling a module from a [`Graph`] for the engines: the shared first step of both
//! `process_module_with_graph`s.
//!
//! The engines read a cycle from how the module spells it: a bare trait and a bare type are part of
//! it, a path is not. `rebuild` writes the impl of each `in_module = true` node in that spelling
//! from the graph alone. It reads the impl headers, to find each node's impl, but never an impl's
//! own where clause.

use super::items::{node_header, Graph, ObligationNode, PathKey};
use crate::written::written;
use proc_macro2::{Ident, Span};
use std::collections::{HashMap, HashSet};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit_mut::VisitMut;
use syn::{
    GenericParam, Item, ItemMod, Path, PathArguments, PathSegment, PredicateType, Token,
    TraitBound, TraitBoundModifier, Type, TypeParamBound, TypePath, WhereClause, WherePredicate,
};
use template_quote::{quote, ToTokens};

/// `module` with the impl of each `in_module = true` node rewritten from `graph`:
/// - the header's trait and self type are spelled bare: their last segment, arguments kept, and
///   each type in the arguments that names the type of an `in_module = true` node spelled bare too;
/// - the where clause is replaced by the node's where clause (its premises), and one bound for each
///   node it has an edge to, whatever that node's `in_module`. The bound is that node's
///   `ty: trait_path` as written, under its `binder` if it has one (`for<'r> Sub<'r>: Tr<A>`), with
///   the trait spelled bare, and each type in it that names the type of an `in_module = true` node
///   spelled bare too. So a header and a bound toward it spell a node type alike, wherever it is
///   (`Wrap<Leaf>` in both, never `Wrap<crate::m::Leaf>` in one). That holds in a bounded type that
///   is not a path too: `[Box<crate::m::Value<S>>; 2]` is written `[Box<Value<S>>; 2]`, and
///   `<crate::m::Wrap<Stmt> as Proj>::Y` is written `<Wrap<Stmt> as Proj>::Y`. Bounds are not
///   changed in any other way: no argument is put in or taken out.
///
/// For an edge to an `in_module = false` node, that is the bound as the graph holds it. For an edge
/// to an `in_module = true` node, it is that impl's self type and trait.
/// [`analyze_items`](super::analyze_items) makes such an edge only for a bound spelled as that self
/// type and trait, token for token, so the bound comes out as written. A caller who builds a graph
/// by hand should add an edge to an `in_module = true` node only for such a bound, too. The self
/// type and trait are written as they are, and a parameter of the impl in them (`T` in
/// `impl<T> Tr for List<T>`) means nothing in another impl.
///
/// An impl is the impl of an `in_module = true` node when its whole header (generic parameters,
/// self type and trait) is the node's, token for token. Only nodes with `in_module = true` are
/// matched: a node with `in_module = false` can have the same header. Other items are left as
/// written.
///
/// An error if a node has an empty self type or trait, or if, among the nodes with
/// `in_module = true`, one has a self type that is not a path, two have one whole header, two types
/// or two traits have the same last segment (they would be spelled alike), or a trait is not routed
/// in the module by its last segment (`#[decycle] trait` or `#[decycle] use`).
pub(crate) fn rebuild(mut module: ItemMod, graph: &Graph, decycle: &Path) -> syn::Result<ItemMod> {
    let (nodes, edges) = crate::graph::decompose(graph);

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
    }
    // Each `in_module = true` node, with the path of its self type.
    let impls = || {
        nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.in_module)
            .map(|(i, n)| (i, n, path_of(&n.ty).expect("checked above")))
    };

    let mut by_header: HashMap<String, usize> = HashMap::new();
    // The type of each `in_module = true` node spelled bare: its last segment.
    let mut bare_types: HashMap<PathKey, Ident> = HashMap::new();
    let mut by_name: HashMap<String, &PathKey> = HashMap::new();
    let mut traits_by_name: HashMap<String, &PathKey> = HashMap::new();
    for (i, node, self_path) in impls() {
        let header = header_key(&node.generics.params, self_path, &node.trait_path);
        if by_header.insert(header.clone(), i).is_some() {
            return Err(syn::Error::new(
                node.ty.span(),
                format!(
                    "decycle: the graph has two nodes with `in_module = true` and the header \
                     `{}`",
                    header_written(&node.generics.params, self_path, &node.trait_path)
                ),
            ));
        }
        let (ty, trait_path) = (
            PathKey::from_ref(self_path),
            PathKey::from_ref(&node.trait_path),
        );
        let ident = last_ident(self_path);
        if let Some(other) = by_name.insert(ident.to_string(), ty) {
            if other != ty {
                return Err(syn::Error::new(
                    node.ty.span(),
                    format!(
                        "decycle: the graph has two node types named `{ident}`, `{other}` and \
                         `{ty}`; process_module_with_graph spells a node's type by its last \
                         segment, so these must differ"
                    ),
                ));
            }
        }
        bare_types.insert(ty.clone(), ident.clone());
        let trait_ident = last_ident(&node.trait_path);
        if let Some(other) = traits_by_name.insert(trait_ident.to_string(), trait_path) {
            if other != trait_path {
                return Err(syn::Error::new(
                    node.trait_path.span(),
                    format!(
                        "decycle: the graph has two node traits named `{trait_ident}`, `{other}` \
                         and `{trait_path}`; process_module_with_graph spells a node's trait by \
                         its last segment, so these must differ"
                    ),
                ));
            }
        }
    }

    let routed: HashSet<Ident> = super::module_routes(&module, decycle)
        .map(|(_, routed)| routed)
        .unwrap_or_default();
    for (_, node, _) in impls() {
        let path = &node.trait_path;
        if !routed.contains(last_ident(path)) {
            let mut bare = path.clone();
            if let Some(last) = bare.segments.last_mut() {
                last.arguments = PathArguments::None;
            }
            return Err(syn::Error::new(
                path.span(),
                format!(
                    "decycle: the trait `{}` of the graph is not routed in this module by its last \
                     segment; add `#[decycle] use {};` (or mark the module's trait `#[decycle]`)",
                    PathKey::from_ref(path),
                    written(&bare)
                ),
            ));
        }
    }

    let Some((_, items)) = module.content.as_mut() else {
        return Ok(module);
    };

    // The impl of each `in_module = true` node, by its whole header.
    let mut matched: Vec<(usize, usize)> = Vec::new();
    for (k, item) in items.iter().enumerate() {
        let Item::Impl(im) = item else { continue };
        let Some((trait_path, self_path)) = node_header(im) else {
            continue;
        };
        let header = header_key(&im.generics.params, &self_path, &trait_path);
        if let Some(&n) = by_header.get(&header) {
            matched.push((k, n));
        }
    }

    for (k, n) in matched {
        let Item::Impl(im) = &mut items[k] else {
            unreachable!("matched only impls")
        };
        let (_, trait_path, _) = im.trait_.as_mut().expect("matched only trait impls");
        *trait_path = bare(trait_path, &bare_types);
        let (_, self_path) = node_header(im).expect("matched only node headers");
        *im.self_ty = Type::Path(TypePath {
            qself: None,
            path: bare(&self_path, &bare_types),
        });

        let mut predicates: Vec<WherePredicate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let bounds = edges
            .iter()
            .filter(|(from, _, ())| *from == n)
            .map(|(_, to, ())| bound_predicate(&nodes[*to], &bare_types));
        let premises = nodes[n].generics.where_clause.iter();
        let premises = premises.flat_map(|w| w.predicates.iter().cloned());
        for pred in premises.chain(bounds) {
            if seen.insert(pred.to_token_stream().to_string()) {
                predicates.push(pred);
            }
        }
        im.generics.where_clause = (!predicates.is_empty()).then(|| WhereClause {
            where_token: Default::default(),
            predicates: predicates.into_iter().collect(),
        });
    }
    Ok(module)
}

/// What `process_module_with_graph` gives when [`rebuild`] fails: the error, and `module` as given,
/// its `#[decycle]` markers taken. Without the module, each use of one of its items would add an
/// error of its own (`E0432`).
pub(crate) fn with_module_as_given(
    err: syn::Error,
    module: ItemMod,
    decycle: &Path,
) -> proc_macro2::TokenStream {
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

/// The bound an edge to `node` stands for, whatever its `in_module`: its `ty: trait_path` as
/// written, under its `binder` (on the predicate), with the trait spelled bare and each type that
/// names the type of an `in_module = true` node spelled bare, wherever it is in `ty`.
fn bound_predicate(node: &ObligationNode, bare_types: &HashMap<PathKey, Ident>) -> WherePredicate {
    let mut bounded = node.ty.clone();
    BareTypes(bare_types).visit_type_mut(&mut bounded);
    let trait_path = &node.trait_path;
    WherePredicate::Type(PredicateType {
        lifetimes: node.binder.clone(),
        bounded_ty: bounded,
        colon_token: Default::default(),
        bounds: Punctuated::from_iter([TypeParamBound::Trait(TraitBound {
            paren_token: None,
            modifier: TraitBoundModifier::None,
            lifetimes: None,
            path: bare(trait_path, bare_types),
        })]),
    })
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

/// `path`'s last segment alone, with its arguments, node types in them spelled bare.
fn bare(path: &Path, bare_types: &HashMap<PathKey, Ident>) -> Path {
    let mut path = Path::from(
        path.segments
            .last()
            .expect("rebuild checks that a node's path has a segment")
            .clone(),
    );
    BareTypes(bare_types).visit_path_mut(&mut path);
    path
}

/// Spells each path type that names the self type of an `in_module = true` node (by [`PathKey`]) by
/// its last segment, arguments kept.
struct BareTypes<'a>(&'a HashMap<PathKey, Ident>);

impl VisitMut for BareTypes<'_> {
    fn visit_type_path_mut(&mut self, tp: &mut TypePath) {
        if tp.qself.is_none() && !tp.path.segments.is_empty() {
            if let Some(ident) = self.0.get(PathKey::from_ref(&tp.path)) {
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
