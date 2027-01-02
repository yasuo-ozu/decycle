//! Analysis: build an obligation graph over `(type, trait)` pairs and find its cyclic SCCs.
//! Nodes are pairs, not types, so a cross-trait cycle is found. For example,
//! `impl Eval for Expr where Expr: Size` and `impl Size for Expr where Expr: Eval` form one SCC,
//! though neither trait alone has a cycle.

use super::*;

/// A `(type_ident, trait_key)` node in the obligation graph.
pub(crate) type Pair = (String, String);

/// A recursion cycle: an SCC of `(type, trait)` pairs. Each distinct type gets one
/// `#[repr(transparent)]` terminator. Each pair gets a terminator impl and a natural impl.
pub(crate) struct Scc {
    pub pairs: Vec<Pair>,
}

impl Scc {
    pub fn contains(&self, ty: &str, tr: &str) -> bool {
        self.pairs.iter().any(|(t, k)| t == ty && k == tr)
    }
    pub fn types(&self) -> HashSet<String> {
        self.pairs.iter().map(|(t, _)| t.clone()).collect()
    }
}

impl Model {
    /// Every cyclic SCC over the `#[decycle]` traits in `allowed_traits` (keyed by bare name).
    /// A component is cyclic if it has more than one pair or one self-looping pair. Pairs are
    /// sorted inside each SCC, and SCCs come in the order of their smallest pair. Impls of other
    /// traits are ignored.
    pub fn cyclic_sccs(&self, allowed_traits: &HashSet<String>) -> Vec<Scc> {
        use safegraph::graph::Graph as _;
        let adt_names: HashSet<String> = self.adts.keys().cloned().collect();
        let participating = || {
            self.impls
                .iter()
                .filter(move |im| allowed_traits.contains(&im.trait_key))
        };
        let pair = |im: &ImplBlock| -> Pair { (im.self_ident.to_string(), im.trait_key.clone()) };
        let nodes: Vec<Pair> = participating()
            .map(pair)
            .collect::<BTreeSet<Pair>>()
            .into_iter()
            .collect();
        let position = |p: &Pair| nodes.binary_search(p).ok();
        // edge: `impl Tr for A where <ref B>: TrB`  =>  (A, Tr) -> (B, TrB), when (B, TrB) is a node.
        let mut graph = safegraph::VecGraph::default();
        graph.scope_mut(|mut ctx| {
            let ix: Vec<_> = nodes
                .iter()
                .map(|p| {
                    ctx.insert_node(p.clone())
                        .expect("insertion into a VecGraph cannot fail")
                })
                .collect();
            for im in participating() {
                let src = position(&pair(im)).expect("every participating impl is a node");
                for pt in crate::names::type_predicates(&im.item.generics) {
                    // Resolve `Self` to the self type. `Self` alone never matches a local ADT, so
                    // `where Self: Tr` would otherwise form no edge.
                    let bounded = subst_self(&pt.bounded_ty, &im.item.self_ty);
                    let refs = local_refs(&bounded, &adt_names);
                    for bound in &pt.bounds {
                        let syn::TypeParamBound::Trait(tb) = bound else {
                            continue;
                        };
                        let Some(btr) = trait_key(&tb.path).filter(|t| allowed_traits.contains(t))
                        else {
                            continue;
                        };
                        for b in &refs {
                            if let Some(dst) = position(&(b.clone(), btr.clone())) {
                                ctx.insert_edge((), [ix[src], ix[dst]])
                                    .expect("both endpoints are nodes");
                            }
                        }
                    }
                }
            }
        });
        crate::graph::cyclic_components(&graph)
            .into_iter()
            .map(|component| Scc {
                pairs: component.into_iter().map(|k| nodes[k].clone()).collect(),
            })
            .collect()
    }
}

/// Local ADT idents anywhere in `ty`, outermost first, without repeats.
///
/// Only a bare (or `self::`) name counts. A qualified path (`crate::m::Stmt`, `super::Stmt`) is
/// the opt-out and forms no edge. Path arguments are still visited, so `crate::other::Wrap<Stmt>`
/// names `Stmt`.
pub(crate) fn local_refs(ty: &Type, adt_names: &HashSet<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tp in local_ref_paths(ty, adt_names) {
        let name = bare_ident(&tp.path).map(|i| i.to_string());
        if let Some(name) = name.filter(|name| !out.contains(name)) {
            out.push(name);
        }
    }
    out
}

/// Like `local_refs`, but returns each path with its arguments (`Term<S>` in `Box<Term<S>>`).
pub(crate) fn local_ref_paths(ty: &Type, adt_names: &HashSet<String>) -> Vec<syn::TypePath> {
    crate::names::bare_named_in(ty, &|i| adt_names.contains(&i.to_string()))
        .into_iter()
        .cloned()
        .collect()
}
