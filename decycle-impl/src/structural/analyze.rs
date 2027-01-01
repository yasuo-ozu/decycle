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
    ///
    /// A bound reaches the pair of its type's head, and what the type's parts are asked for (see
    /// `EdgeWalk`).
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
        let module_impls: Vec<&ItemImpl> = self.module_impls.iter().collect();
        let opaque_traits = self.traits_with_cyclic_supertraits(allowed_traits);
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
                    let mut pt = pt.clone();
                    pt.bounded_ty = subst_self(&pt.bounded_ty, &im.item.self_ty);
                    for bound in &pt.bounds {
                        let syn::TypeParamBound::Trait(tb) = bound else {
                            continue;
                        };
                        let mut walk = EdgeWalk {
                            im: &im.item,
                            module_impls: &module_impls,
                            allowed_traits,
                            opaque_traits: &opaque_traits,
                            adt_names: &adt_names,
                            seen: HashSet::new(),
                            out: Vec::new(),
                        };
                        walk.bound(&pt, tb, 0);
                        for p in &walk.out {
                            if let Some(dst) = position(p) {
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

    /// The traits among `allowed_traits` declared in the module with a supertrait among them
    /// (`trait Tr: Size`, or `where Self: Size`). Proving `W: Tr` also proves `W: Size`, which
    /// the module's impl of `Tr` for `W` does not show, so `EdgeWalk` does not follow it.
    fn traits_with_cyclic_supertraits(&self, allowed_traits: &HashSet<String>) -> HashSet<String> {
        let allowed = |b: &syn::TypeParamBound| {
            matches!(b, syn::TypeParamBound::Trait(tb)
                if trait_key(&tb.path).is_some_and(|k| allowed_traits.contains(&k)))
        };
        self.traits
            .iter()
            .filter(|(name, tr)| {
                allowed_traits.contains(*name)
                    && (tr.supertraits.iter().any(allowed)
                        || crate::names::type_predicates(&tr.generics).any(|pt| {
                            matches!(&pt.bounded_ty, Type::Path(tp) if tp.path.is_ident("Self"))
                                && pt.bounds.iter().any(allowed)
                        }))
            })
            .map(|(name, _)| name.clone())
            .collect()
    }
}

/// How many bounds `EdgeWalk` follows in all from one bound. Past that, or past `WRAPPER_DEPTH`
/// wrappers deep, a wrapper is taken to need every local type inside it.
const FOLLOW_BUDGET: usize = 64;

/// The pairs one bound of `im` reaches.
///
/// A bound `W<..>: Tr` reaches `(W, Tr)` when `W` is a local type. What `W`'s parts are asked for
/// depends on `W`'s impl. When the module implements `Tr` for `W`, the walk follows that impl with
/// `W`'s arguments put in (`premise_flow::all_wrapper_demands`), so a part reaches only what the
/// impl asks of it. With `impl<T: Clone> Tr for Wrap<T>`, `Wrap<Stmt>: Tr` asks `Stmt: Clone`, a
/// trait outside the cycle: no edge to `(Stmt, Tr)`. When the impl is not in sight (`Box<Stmt>`,
/// or a bound it asks cannot be said in `im`'s terms), every local type inside the wrapper is taken
/// to need `Tr`, as `Box<Stmt>: Tr` needs `Stmt: Tr`. So is a trait with a `#[decycle]`
/// supertrait (`opaque_traits`).
struct EdgeWalk<'a> {
    im: &'a ItemImpl,
    module_impls: &'a [&'a ItemImpl],
    allowed_traits: &'a HashSet<String>,
    opaque_traits: &'a HashSet<String>,
    adt_names: &'a HashSet<String>,
    /// The bounds already followed, by spelling.
    seen: HashSet<String>,
    out: Vec<Pair>,
}

impl EdgeWalk<'_> {
    fn bound(&mut self, pt: &syn::PredicateType, tb: &syn::TraitBound, depth: usize) {
        let Some(key) = trait_key(&tb.path).filter(|t| self.allowed_traits.contains(t)) else {
            return;
        };
        let refs = local_refs(&pt.bounded_ty, self.adt_names);
        if refs.is_empty() {
            return;
        }
        let head = crate::names::local_type_head_ident(crate::names::strip_parens(&pt.bounded_ty));
        if let Some(head) = head {
            self.out.push((head.to_string(), key.clone()));
        }
        let spelled = format!(
            "{}: {}",
            pt.bounded_ty.to_token_stream(),
            tb.to_token_stream()
        );
        if !self.seen.insert(spelled) {
            // Its pairs are in `out` already.
            return;
        }
        if depth < WRAPPER_DEPTH
            && self.seen.len() <= FOLLOW_BUDGET
            && !self.opaque_traits.contains(&key)
        {
            let demands =
                crate::premise_flow::all_wrapper_demands(self.im, pt, tb, self.module_impls);
            if let Some(demands) = demands {
                for q in &demands {
                    for b in &q.bounds {
                        if let syn::TypeParamBound::Trait(qb) = b {
                            self.bound(q, qb, depth + 1);
                        }
                    }
                }
                return;
            }
        }
        self.out.extend(refs.into_iter().map(|r| (r, key.clone())));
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
