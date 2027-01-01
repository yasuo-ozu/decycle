//! Analysis: build an obligation graph over `(type, trait)` pairs and find its cyclic SCCs.
//! Nodes are pairs, not types, so a cross-trait cycle is found. For example,
//! `impl Eval for Expr where Expr: Size` and `impl Size for Expr where Expr: Eval` form one SCC,
//! though neither trait alone has a cycle.

use super::*;
use std::cell::RefCell;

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
        let opaque_traits = self.traits_with_cyclic_supertraits(allowed_traits);
        let reach = TraitReach::new(self, allowed_traits);
        let known = RefCell::new(HashMap::new());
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
                        // A bound the impl writes is read under its own trait only, bare: a path
                        // is the opt-out.
                        let Some(key) = trait_key(&tb.path).filter(|t| allowed_traits.contains(t))
                        else {
                            continue;
                        };
                        let mut walk = EdgeWalk {
                            model: self,
                            im: &im.item,
                            nodes: &nodes,
                            opaque_traits: &opaque_traits,
                            adt_names: &adt_names,
                            reach: &reach,
                            generics: im.item.generics.params.to_token_stream().to_string(),
                            known: &known,
                            seen: HashSet::new(),
                            whole: true,
                            unknown: false,
                            out: Vec::new(),
                        };
                        walk.bound(&pt, tb, &key, 0);
                        if walk.unknown {
                            // A demand's trait is not in sight: the edges the bound has unread.
                            let refs = local_refs(&pt.bounded_ty, &adt_names);
                            walk.out.extend(refs.into_iter().map(|r| (r, key.clone())));
                        }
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
    pub(crate) fn traits_with_cyclic_supertraits(
        &self,
        allowed_traits: &HashSet<String>,
    ) -> HashSet<String> {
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
/// impl asks of it. With `impl<T: Clone> Tr for Wrap<T>`, `Wrap<Stmt>: Tr` asks `Stmt: Clone`,
/// and `Clone` cannot lead back to a `#[decycle]` trait: no edge to `(Stmt, Tr)`. What the impl
/// asks under another `#[decycle]` trait is an edge: with
/// `impl<T, X: Other<T>, Y> Size<T> for (X, Y)`, `(Term, Leaf): Size<T>` reaches `(Term, Other)`.
/// A demand under a trait that may lead back is an edge to the traits it may lead to
/// (`TraitReach`): with `impl<T: Tr> TrAlias for T`, `Stmt: TrAlias` reaches `(Stmt, Tr)`. A
/// demand spelled by path (`crate::m::Tr`) under the name of a `#[decycle]` trait is read as that
/// trait. When the impl is not in sight (`Box<Stmt>`, or a bound it asks cannot be said in `im`'s
/// terms), or a demand's trait is not in sight either (declared outside the module), every local
/// type inside the wrapper is taken to need `Tr`, as `Box<Stmt>: Tr` needs `Stmt: Tr`. So is a
/// trait with a `#[decycle]` supertrait (`opaque_traits`).
struct EdgeWalk<'a> {
    model: &'a Model,
    im: &'a ItemImpl,
    /// The graph's nodes, sorted.
    nodes: &'a [Pair],
    opaque_traits: &'a HashSet<String>,
    adt_names: &'a HashSet<String>,
    reach: &'a TraitReach<'a>,
    /// `im`'s generic parameters, spelled. What a bound reaches depends on `im` only through
    /// them (`Model::all_wrapper_demands`).
    generics: String,
    /// What a bound reached from another bound of the module, by `generics`, the bound's spelling
    /// and depth, with `unknown`. Nested wrappers that each ask several traits of their parts
    /// reach the same part under the same trait along many ways, and the members of a cycle often
    /// name the same wrappers.
    known: &'a RefCell<HashMap<ReadKey, (Vec<Pair>, bool)>>,
    /// The bounds already followed from this bound, by spelling.
    seen: HashSet<String>,
    /// Whether the current bound's pairs are all its own: no bound inside it was cut short by
    /// `seen` or `FOLLOW_BUDGET`. Only then are they kept in `known`.
    whole: bool,
    /// Whether a demand's trait was not in sight. The bound then also has the edges it has unread:
    /// every local type inside it under its trait.
    unknown: bool,
    out: Vec<Pair>,
}

impl EdgeWalk<'_> {
    /// The pairs `pt` (with the bound `tb`) reaches. `key` is the bound's `#[decycle]` trait.
    fn bound(&mut self, pt: &syn::PredicateType, tb: &syn::TraitBound, key: &str, depth: usize) {
        let refs = local_refs(&pt.bounded_ty, self.adt_names);
        if refs.is_empty() {
            return;
        }
        let head = crate::names::local_type_head_ident(crate::names::strip_parens(&pt.bounded_ty));
        if let Some(head) = head {
            let pair = (head.to_string(), key.to_string());
            // A node with no other local type inside: its own impls give its edges, so following
            // them here reaches nothing new.
            let node = refs == [pair.0.clone()] && self.nodes.binary_search(&pair).is_ok();
            self.out.push(pair);
            if node {
                return;
            }
        }
        let spelled = format!(
            "{}: {}",
            pt.bounded_ty.to_token_stream(),
            tb.to_token_stream()
        );
        let known_key = (
            self.generics.clone(),
            format!("{} {spelled}", pt.lifetimes.to_token_stream()),
            depth,
        );
        if let Some((pairs, unknown)) = self.known.borrow().get(&known_key) {
            self.out.extend(pairs.iter().cloned());
            self.unknown |= unknown;
            return;
        }
        if !self.seen.insert(spelled) {
            // Its pairs are in `out` already, or it is being followed.
            self.whole = false;
            return;
        }
        let (start, whole, unknown) = (self.out.len(), self.whole, self.unknown);
        self.whole = true;
        self.unknown = false;
        self.follow(pt, tb, key, refs, depth);
        // Without repeats, so a bound reached along many ways does not grow `out` with each.
        let pairs: BTreeSet<Pair> = self.out.drain(start..).collect();
        self.out.extend(pairs.iter().cloned());
        if self.whole {
            let pairs: Vec<Pair> = pairs.into_iter().collect();
            self.known
                .borrow_mut()
                .insert(known_key, (pairs, self.unknown));
        }
        self.whole &= whole;
        self.unknown |= unknown;
    }

    fn follow(
        &mut self,
        pt: &syn::PredicateType,
        tb: &syn::TraitBound,
        key: &str,
        refs: Vec<String>,
        depth: usize,
    ) {
        if self.seen.len() > FOLLOW_BUDGET {
            self.whole = false;
        } else if depth < WRAPPER_DEPTH && !self.opaque_traits.contains(key) {
            if let Some(demands) = self.model.all_wrapper_demands(self.im, pt, tb) {
                if self.demands(&demands, depth) {
                    return;
                }
            }
        }
        self.out
            .extend(refs.into_iter().map(|r| (r, key.to_string())));
    }

    /// Follow what a wrapper's impl demands. `false` if a demand's trait is not in sight, so the
    /// wrapper is taken to need its bound's trait of every local type inside it.
    fn demands(&mut self, demands: &[syn::PredicateType], depth: usize) -> bool {
        let mut in_sight = true;
        for q in demands {
            for b in &q.bounds {
                let syn::TypeParamBound::Trait(qb) = b else {
                    continue;
                };
                match self.reach.of(&qb.path) {
                    Reach::Routed(key) => {
                        let qb = bare_trait_bound(qb);
                        self.bound(q, &qb, &key, depth + 1);
                    }
                    Reach::Closed => {}
                    Reach::Leads(traits) => {
                        for r in local_refs(&q.bounded_ty, self.adt_names) {
                            self.out
                                .extend(traits.iter().map(|t| (r.clone(), t.clone())));
                        }
                    }
                    Reach::Unknown => {
                        self.unknown = true;
                        in_sight = false;
                    }
                }
            }
        }
        in_sight
    }
}

/// A bound read against an impl: the impl's generic parameters, the bound, and how deep in
/// wrappers it is.
pub(crate) type ReadKey = (String, String, usize);

/// `tb` with its path cut to the last segment, so `crate::m::Tr<A>` reads as `Tr<A>`.
pub(crate) fn bare_trait_bound(tb: &syn::TraitBound) -> syn::TraitBound {
    let mut tb = tb.clone();
    if let Some(last) = tb.path.segments.pop() {
        tb.path.leading_colon = None;
        tb.path.segments.clear();
        tb.path.segments.push(last.into_value());
    }
    tb
}

/// Standard traits whose impls in the standard library ask the types inside only for themselves,
/// or for a trait of this list, with the supertraits of each. Such a trait leads to a `#[decycle]`
/// trait only through an impl in the module (`impl Clone for Stmt where Stmt: Tr`).
const STD_TRAITS: &[(&str, &[&str])] = &[
    ("Clone", &[]),
    ("Copy", &["Clone"]),
    ("Debug", &[]),
    ("Display", &[]),
    ("Default", &[]),
    ("PartialEq", &[]),
    ("Eq", &["PartialEq"]),
    ("PartialOrd", &["PartialEq"]),
    ("Ord", &["Eq", "PartialOrd"]),
    ("Hash", &[]),
    ("Send", &[]),
    ("Sync", &[]),
    ("Sized", &[]),
    ("Unpin", &[]),
    ("Fn", &["FnMut"]),
    ("FnMut", &["FnOnce"]),
    ("FnOnce", &[]),
];

fn std_trait(name: &str) -> Option<&'static (&'static str, &'static [&'static str])> {
    STD_TRAITS.iter().find(|(n, _)| *n == name)
}

/// What a bound under some trait may lead to, as far as the module shows (`TraitReach::of`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// A `#[decycle]` trait of the module: a bare name, or a path whose last segment names one
    /// (`crate::m::Tr`).
    Routed(String),
    /// Nothing leads from the trait to a `#[decycle]` trait: no impl of it in the module, blanket
    /// or not, no supertrait and no bound of its declaration asks for one.
    Closed,
    /// The trait may lead to these `#[decycle]` traits, through an impl of it in the module, a
    /// supertrait or a bound of its declaration. `trait TrAlias: Tr {}` with
    /// `impl<T: Tr> TrAlias for T {}` leads to `Tr`.
    Leads(BTreeSet<String>),
    /// Declared outside the module, and not a standard trait of `STD_TRAITS`: what its impls and
    /// supertraits ask is not in sight.
    Unknown,
}

/// Reads what a trait may lead to, against the module's traits, impls and imports.
pub(crate) struct TraitReach<'a> {
    model: &'a Model,
    allowed_traits: &'a HashSet<String>,
    /// The answers for the module's traits and the standard ones, by name.
    known: RefCell<HashMap<String, Reach>>,
}

/// What a trait path names, before its bounds are read.
enum TraitName {
    Routed(String),
    Module(String),
    Std(&'static str),
    Unknown,
}

impl<'a> TraitReach<'a> {
    pub(crate) fn new(model: &'a Model, allowed_traits: &'a HashSet<String>) -> Self {
        TraitReach {
            model,
            allowed_traits,
            known: RefCell::new(HashMap::new()),
        }
    }

    /// What a bound under `path` may lead to.
    pub(crate) fn of(&self, path: &syn::Path) -> Reach {
        let name = self.name(path);
        let key = match &name {
            TraitName::Routed(key) => return Reach::Routed(key.clone()),
            TraitName::Unknown => return Reach::Unknown,
            TraitName::Module(name) => format!("self::{name}"),
            TraitName::Std(name) => format!("std::{name}"),
        };
        if let Some(known) = self.known.borrow().get(&key) {
            return known.clone();
        }
        let mut leads = BTreeSet::new();
        let mut seen = HashSet::new();
        let reach = if !self.collect(name, &mut leads, &mut seen) {
            Reach::Unknown
        } else if leads.is_empty() {
            Reach::Closed
        } else {
            Reach::Leads(leads)
        };
        self.known.borrow_mut().insert(key, reach.clone());
        reach
    }

    /// The name of the trait `path` names, if the module declares it and it is no `#[decycle]`
    /// trait.
    pub(crate) fn module_trait(&self, path: &syn::Path) -> Option<String> {
        match self.name(path) {
            TraitName::Module(name) => Some(name),
            _ => None,
        }
    }

    fn name(&self, path: &syn::Path) -> TraitName {
        let last = match path.segments.last() {
            Some(seg) => seg.ident.to_string(),
            None => return TraitName::Unknown,
        };
        if self.allowed_traits.contains(&last) {
            return TraitName::Routed(last);
        }
        if bare_ident(path).is_some() {
            if self.model.traits.contains_key(&last) {
                return TraitName::Module(last);
            }
            return match self.model.imports.get(&last) {
                // `use core::fmt::Debug;`, or a rename of it.
                Some(Some(original)) => {
                    std_trait(original).map_or(TraitName::Unknown, |(n, _)| TraitName::Std(n))
                }
                // `use super::Helper;`
                Some(None) => TraitName::Unknown,
                None => std_trait(&last).map_or(TraitName::Unknown, |(n, _)| TraitName::Std(n)),
            };
        }
        let root = path.segments.first().map(|s| s.ident.to_string());
        match (root.as_deref(), std_trait(&last)) {
            (Some("std" | "core" | "alloc"), Some((n, _))) => TraitName::Std(n),
            _ => TraitName::Unknown,
        }
    }

    /// Add the `#[decycle]` traits `name` may lead to. `false` if something on the way is not in
    /// sight.
    fn collect(
        &self,
        name: TraitName,
        leads: &mut BTreeSet<String>,
        seen: &mut HashSet<String>,
    ) -> bool {
        let (name, supers): (String, &[&str]) = match name {
            TraitName::Routed(key) => {
                leads.insert(key);
                return true;
            }
            TraitName::Unknown => return false,
            TraitName::Module(name) => (name, &[]),
            TraitName::Std(name) => (name.to_string(), std_trait(name).map_or(&[], |(_, s)| s)),
        };
        if !seen.insert(name.clone()) {
            return true;
        }
        for s in supers {
            if !self.collect(TraitName::Std(s), leads, seen) {
                return false;
            }
        }
        let mut bounds: Vec<&syn::TraitBound> = Vec::new();
        if let Some(tr) = self.model.traits.get(&name) {
            trait_bounds_in(tr.supertraits.iter(), &mut bounds);
            generics_trait_bounds(&tr.generics, &mut bounds);
            for item in &tr.items {
                if let syn::TraitItem::Type(t) = item {
                    trait_bounds_in(t.bounds.iter(), &mut bounds);
                    generics_trait_bounds(&t.generics, &mut bounds);
                }
            }
        }
        // Every impl of the trait in the module, whatever its self type: a blanket impl, or an
        // impl for a type a wrapper's part may be.
        for im in &self.model.module_impls {
            let implemented = im.trait_.as_ref().and_then(|(_, p, _)| p.segments.last());
            if implemented.is_some_and(|seg| seg.ident == name) {
                generics_trait_bounds(&im.generics, &mut bounds);
            }
        }
        bounds
            .into_iter()
            .all(|tb| self.collect(self.name(&tb.path), leads, seen))
    }
}

/// The trait bounds among `bounds`, but `?Sized`.
fn trait_bounds_in<'b>(
    bounds: impl Iterator<Item = &'b syn::TypeParamBound>,
    out: &mut Vec<&'b syn::TraitBound>,
) {
    out.extend(bounds.filter_map(|b| match b {
        syn::TypeParamBound::Trait(tb) if matches!(tb.modifier, syn::TraitBoundModifier::None) => {
            Some(tb)
        }
        _ => None,
    }));
}

/// The trait bounds of `generics`, inline and in its `where` clause.
fn generics_trait_bounds<'b>(generics: &'b syn::Generics, out: &mut Vec<&'b syn::TraitBound>) {
    for tp in generics.type_params() {
        trait_bounds_in(tp.bounds.iter(), out);
    }
    for pt in crate::names::type_predicates(generics) {
        trait_bounds_in(pt.bounds.iter(), out);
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
