//! Spelling a module from a [`Graph`] for the engines: the shared first step of both
//! `process_module_with_graph`s.
//!
//! The engines read a cycle from how the module spells it: a bare trait and a bare type are part
//! of it, a path is not. `rebuild` writes each node's impl in that spelling from the graph alone.
//! It reads the impl headers, to find each node's impl, but never an impl's own where clause.

use super::items::{node_header, BoundEdge, EdgeKind, Graph, ImplNode, PathKey, TrimSelf};
use proc_macro2::Ident;
use std::collections::{HashMap, HashSet};
use syn::spanned::Spanned;
use syn::visit_mut::VisitMut;
use syn::{
    parse_quote, Item, ItemMod, Path, PathArguments, PathSegment, Type, TypePath, WhereClause,
    WherePredicate,
};
use template_quote::ToTokens;

/// `module` with each impl of a node rewritten from `graph`:
/// - the header's trait and self type are spelled bare (their last segment, arguments kept);
/// - the where clause is replaced by the node's premises and one bound per edge, each bound's
///   types that name a node also spelled bare.
///
/// An impl is a node's impl when its trait path equals the node's (as a [`PathKey`]) and the last
/// segment of its self type is the node's ident. Other items are left as written. An error if two
/// nodes have the same ident and trait, or if a node's trait is not routed in the module by its
/// last segment (`#[decycle] trait` or `#[decycle] use`).
pub(crate) fn rebuild(mut module: ItemMod, graph: &Graph, decycle: &Path) -> syn::Result<ItemMod> {
    let (nodes, edges) = crate::graph::decompose(graph);

    let mut by_header: HashMap<(String, PathKey), usize> = HashMap::new();
    for (i, node) in nodes.iter().enumerate() {
        let key = (node.ident.to_string(), node.trait_path.clone());
        if by_header.insert(key, i).is_some() {
            return Err(syn::Error::new(
                node.ident.span(),
                format!(
                    "decycle: the graph has two nodes for `{}` with trait `{}`; \
                     process_module_with_graph names a node's type by its last segment, so these \
                     must differ",
                    node.ident, node.trait_path
                ),
            ));
        }
    }

    let routed: HashSet<Ident> = super::module_routes(&module, decycle)
        .map(|(_, routed)| routed)
        .unwrap_or_default();
    for node in &nodes {
        if !node
            .trait_path
            .last_ident()
            .is_some_and(|i| routed.contains(i))
        {
            let path = node.trait_path.path();
            let mut bare = path.clone();
            if let Some(last) = bare.segments.last_mut() {
                last.arguments = PathArguments::None;
            }
            return Err(syn::Error::new(
                path.span(),
                format!(
                    "decycle: the trait `{}` of the graph is not routed in this module by its last \
                     segment; add `#[decycle] use {};` (or mark the module's trait `#[decycle]`)",
                    node.trait_path,
                    bare.to_token_stream()
                ),
            ));
        }
    }

    let Some((_, items)) = module.content.as_mut() else {
        return Ok(module);
    };

    // Each node's impl, by header only, and the full path of its self type.
    let mut matched: Vec<(usize, usize)> = Vec::new();
    let mut bare_types: HashMap<PathKey, Ident> = HashMap::new();
    for (k, item) in items.iter().enumerate() {
        let Item::Impl(im) = item else { continue };
        let Some((trait_path, self_path)) = node_header(im) else {
            continue;
        };
        let self_key = PathKey::new(self_path);
        let Some(ident) = self_key.last_ident() else {
            continue;
        };
        if let Some(&n) = by_header.get(&(ident.to_string(), PathKey::new(trait_path))) {
            bare_types.insert(self_key.clone(), nodes[n].ident.clone());
            matched.push((k, n));
        }
    }

    for (k, n) in matched {
        let Item::Impl(im) = &mut items[k] else {
            unreachable!("matched only impls")
        };
        TrimSelf.visit_generics_mut(&mut im.generics);
        let (_, trait_path, _) = im.trait_.as_mut().expect("matched only trait impls");
        TrimSelf.visit_path_mut(trait_path);
        *trait_path = bare(trait_path, None);
        let (_, self_path) = node_header(im).expect("matched only node headers");
        *im.self_ty = Type::Path(TypePath {
            qself: None,
            path: bare(&self_path, None),
        });

        let mut predicates: Vec<WherePredicate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let edge_bounds = edges
            .iter()
            .filter(|(from, _, _)| *from == n)
            .map(|(_, to, edge)| edge_bound(&nodes[*to], edge, &bare_types));
        for pred in nodes[n].premises.iter().cloned().chain(edge_bounds) {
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

/// The bound `edge` stands for, toward `target`, with node types spelled bare.
fn edge_bound(
    target: &ImplNode,
    edge: &BoundEdge,
    bare_types: &HashMap<PathKey, Ident>,
) -> WherePredicate {
    let mut bounded = match &edge.kind {
        EdgeKind::Direct(args) => Type::Path(TypePath {
            qself: None,
            path: Path::from(PathSegment {
                ident: target.ident.clone(),
                arguments: args.clone(),
            }),
        }),
        EdgeKind::Peeled(path) => Type::Path(TypePath {
            qself: None,
            path: path.clone(),
        }),
    };
    BareTypes(bare_types).visit_type_mut(&mut bounded);
    let trait_path = bare(target.trait_path.path(), Some(&edge.trait_args));
    parse_quote!(#bounded: #trait_path)
}

/// `path`'s last segment alone, with `args` or else its own arguments.
fn bare(path: &Path, args: Option<&PathArguments>) -> Path {
    let last = path.segments.last().expect("a parsed path has a segment");
    Path::from(PathSegment {
        ident: last.ident.clone(),
        arguments: args.unwrap_or(&last.arguments).clone(),
    })
}

/// Spells each path type that names a node's self type (by [`PathKey`]) by the node's ident,
/// arguments kept.
struct BareTypes<'a>(&'a HashMap<PathKey, Ident>);

impl VisitMut for BareTypes<'_> {
    fn visit_type_path_mut(&mut self, tp: &mut TypePath) {
        if tp.qself.is_none() && !tp.path.segments.is_empty() {
            if let Some(ident) = self.0.get(&PathKey::new(tp.path.clone())) {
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

#[cfg(test)]
mod tests;
