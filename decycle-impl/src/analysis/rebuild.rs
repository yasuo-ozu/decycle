//! Spelling a module from a [`Graph`] for the engines: the shared first step of both
//! `process_module_with_graph`s.
//!
//! The engines read a cycle from how the module spells it: a bare trait and a bare type are part
//! of it, a path is not. `rebuild` writes each node's impl in that spelling from the graph alone.
//! It reads the impl headers, to find each node's impl, but never an impl's own where clause.

use super::items::{node_header, BoundEdge, EdgeKind, Graph, ImplNode, PathKey, TrimSelf};
use crate::unify::{Apply, Params, Reading, Subst, Value};
use proc_macro2::Ident;
use std::collections::{HashMap, HashSet};
use syn::spanned::Spanned;
use syn::visit_mut::VisitMut;
use syn::{
    parse_quote, GenericArgument, GenericParam, Item, ItemMod, Path, PathArguments, PathSegment,
    Type, TypePath, WhereClause, WherePredicate,
};
use template_quote::ToTokens;

/// `module` with each impl of a node rewritten from `graph`:
/// - the header's trait and self type are spelled bare: their last segment, arguments kept, and
///   each type in the arguments that names a node spelled bare too;
/// - the where clause is replaced by the node's where clause (its premises) and one bound per
///   edge, each bound's types that name a node also spelled bare. So a header and a bound toward
///   it spell a node type alike, wherever it is (`Wrap<Leaf>` in both, never
///   `Wrap<crate::m::Leaf>` in one).
///
/// An impl is a node's impl when its self type and its trait path equal the node's, as
/// [`PathKey`]s. Other items are left as written. An error if two nodes have the same self type and
/// trait, if two node types or two node traits have the same last segment (they would be spelled
/// alike), or if a node's trait is not routed in the module by its last segment
/// (`#[decycle] trait` or `#[decycle] use`).
pub(crate) fn rebuild(mut module: ItemMod, graph: &Graph, decycle: &Path) -> syn::Result<ItemMod> {
    let (nodes, edges) = crate::graph::decompose(graph);

    let mut by_header: HashMap<(&PathKey, &PathKey), usize> = HashMap::new();
    // Each node type spelled bare: its last segment.
    let mut bare_types: HashMap<PathKey, Ident> = HashMap::new();
    let mut by_name: HashMap<String, &PathKey> = HashMap::new();
    let mut traits_by_name: HashMap<String, &PathKey> = HashMap::new();
    for (i, node) in nodes.iter().enumerate() {
        let (ty, trait_path) = (
            PathKey::from_ref(&node.ty),
            PathKey::from_ref(&node.trait_path),
        );
        if by_header.insert((ty, trait_path), i).is_some() {
            return Err(syn::Error::new(
                node.ty.span(),
                format!("decycle: the graph has two nodes for `{ty}` with trait `{trait_path}`"),
            ));
        }
        let ident = last_ident(&node.ty);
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
    for node in &nodes {
        let path = &node.trait_path;
        if !path
            .segments
            .last()
            .is_some_and(|s| routed.contains(&s.ident))
        {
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
                    bare.to_token_stream()
                ),
            ));
        }
    }

    let Some((_, items)) = module.content.as_mut() else {
        return Ok(module);
    };

    // Each node's impl, by header only.
    let mut matched: Vec<(usize, usize)> = Vec::new();
    for (k, item) in items.iter().enumerate() {
        let Item::Impl(im) = item else { continue };
        let Some((trait_path, self_path)) = node_header(im) else {
            continue;
        };
        let key = (
            PathKey::from_ref(&self_path),
            PathKey::from_ref(&trait_path),
        );
        if let Some(&n) = by_header.get(&key) {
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
        *trait_path = bare(trait_path, &bare_types);
        let (_, self_path) = node_header(im).expect("matched only node headers");
        *im.self_ty = Type::Path(TypePath {
            qself: None,
            path: bare(&self_path, &bare_types),
        });

        let mut predicates: Vec<WherePredicate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let edge_bounds = edges
            .iter()
            .filter(|(from, _, _)| *from == n)
            .filter_map(|(_, to, edge)| edge_bound(&nodes[n], &nodes[*to], edge, &bare_types));
        let premises = nodes[n].generics.where_clause.iter();
        let premises = premises.flat_map(|w| w.predicates.iter().cloned());
        for pred in premises.chain(edge_bounds) {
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

/// The bound `edge` of `source` stands for: `target`'s self type (or the peeled type) and trait,
/// with the edge's arguments for `target`'s generic parameters, and node types spelled bare.
/// `None` if an argument cannot be put in (not for an edge `analyze_items` made).
fn edge_bound(
    source: &ImplNode,
    target: &ImplNode,
    edge: &BoundEdge,
    bare_types: &HashMap<PathKey, Ident>,
) -> Option<WherePredicate> {
    let vars = Params::of_params(&target.generics.params);
    let receiver = Params::of_params(&source.generics.params);
    let subst: Subst = target
        .generics
        .params
        .iter()
        .zip(&edge.args)
        .map(|(param, arg)| {
            let name = match param {
                GenericParam::Lifetime(l) => l.lifetime.to_string(),
                GenericParam::Type(t) => t.ident.to_string(),
                GenericParam::Const(c) => c.ident.to_string(),
            };
            let value = match arg {
                GenericArgument::Lifetime(l) => Value::Lifetime(l.clone()),
                GenericArgument::Const(e) => Value::Const(e.clone()),
                GenericArgument::Type(t) => Value::Type(t.clone()),
                _ => return None,
            };
            Some((name, value))
        })
        .collect::<Option<_>>()?;
    let mut apply = Apply::new(&subst, &vars, &receiver, Reading::Premises);
    let mut trait_path = target.trait_path.clone();
    apply.visit_path_mut(&mut trait_path);
    let mut bounded = match &edge.kind {
        EdgeKind::Direct => {
            let mut ty = target.ty.clone();
            apply.visit_path_mut(&mut ty);
            Type::Path(TypePath {
                qself: None,
                path: ty,
            })
        }
        EdgeKind::Peeled(path) => Type::Path(TypePath {
            qself: None,
            path: path.clone(),
        }),
    };
    if apply.failed {
        return None;
    }
    BareTypes(bare_types).visit_type_mut(&mut bounded);
    let trait_path = bare(&trait_path, bare_types);
    Some(parse_quote!(#bounded: #trait_path))
}

/// The ident of `path`'s last segment. A parsed path always has one.
fn last_ident(path: &Path) -> &Ident {
    &path
        .segments
        .last()
        .expect("a parsed path has a segment")
        .ident
}

/// `path`'s last segment alone, with its arguments, node types in them spelled bare.
fn bare(path: &Path, bare_types: &HashMap<PathKey, Ident>) -> Path {
    let mut path = Path::from(
        path.segments
            .last()
            .expect("a parsed path has a segment")
            .clone(),
    );
    BareTypes(bare_types).visit_path_mut(&mut path);
    path
}

/// Spells each path type that names a node's self type (by [`PathKey`]) by its last segment,
/// arguments kept.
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
