//! Reject a bound on the associated type of a cycle member whose impl leads back to the impl that
//! states the bound.
//!
//! ```text
//! impl<A, S> Tr<A> for Expr<S>
//! where
//!     Stmt<S>: Tr<A>,
//!     <Stmt<S> as Tr<A>>::Error: Into<String>,   // ← rejected
//! { .. }
//! impl<A, S> Tr<A> for Stmt<S> where Expr<S>: Tr<A> { .. }
//! ```
//!
//! To prove such a bound, rustc normalizes `<Stmt<S> as Tr<A>>::Error` through `Stmt`'s impl. Its
//! bounds lead back to this impl, whose bounds ask for the same projection again. Neither engine
//! breaks that loop: the bound is not a cyclic bound on a member, but a bound on a type that only
//! the cycle defines. rustc reports an overflow (`E0275`) that names generated items, and on nightly
//! it may not finish. So both engines reject such a bound first, and say how to write it: as a
//! bound on the trait's associated type (`type Error: Into<String>;`), or with a binding on the
//! member's bound (`Stmt<S>: Tr<A, Error = String>`).
//!
//! # What it rejects
//!
//! In an impl of a routed trait, a `where` predicate, or a bound on one of the impl's parameters,
//! that names one of these in its type, or in a type argument of one of its bounds:
//!
//! 1. `<M as Tr<..>>::X`, where `M` is `Self` or a type the module implements a routed trait for,
//!    named bare, `Tr` is a routed trait by its last segment (so `crate::Tr` counts too), and an
//!    impl of the module that may be `M`'s impl of `Tr<..>` (its header and `<M as Tr<..>>` match,
//!    one as an instance of the other) reaches this impl along the routed bounds, or is this impl.
//!    An impl reaches the impls whose headers match its bounds that way; a bound on a wrapper that
//!    the module implements reaches only what that impl demands of its parts. So
//!    `<Stmt as Tr<u16>>::Error` beside `impl Tr<u16> for Stmt`, which has no bounds, is left as
//!    written, though `impl Tr<u8> for Stmt` leads back;
//! 2. `Self::X`, where this impl defines `type X`.
//!
//! An associated-type binding (`Stmt<S>: Tr<A, Error = ..>`) is not read: that is one way to write
//! the bound. A projection on a type parameter (`T::Out: Clone`) is not either: it names no member.

use crate::analysis;
use crate::names::{bare_ident, is_routed_bound, shown, strip_parens, type_param_idents};
use proc_macro2::TokenStream;
use std::collections::{HashMap, HashSet, VecDeque};
use syn::visit::Visit;
use syn::{
    GenericParam, Ident, ImplItem, Item, ItemImpl, ItemMod, Path, PathArguments, Type,
    TypeParamBound, TypePath, WherePredicate,
};
use template_quote::quote;

/// A rejected bound: where to report it, and what to say.
pub(crate) struct Rejected {
    /// The predicate or parameter bound, whose tokens give the span.
    pub(crate) at: TokenStream,
    pub(crate) message: String,
    pub(crate) help: String,
}

/// What `check` found, with what the fallback needs.
pub(crate) struct Check {
    pub(crate) rejected: Vec<Rejected>,
    /// Each rejected bound, by the position of its impl among the module's items: a `where`
    /// predicate, or a type parameter, as tokens.
    at: HashSet<(usize, String)>,
    routed: HashSet<Ident>,
    participants: HashSet<Ident>,
}

/// A node of the graph: an impl, by its position among the impls the check reads, with the head of
/// its self type and its trait for the error.
type Node = usize;

/// The head of an impl's self type, and its trait.
type Names = (String, String);

/// Find every bound of `module` that this module rejects. It reads the module as written, markers
/// included, so both engines call it before they take the markers.
pub(crate) fn check(module: &ItemMod, decycle: &Path) -> Check {
    let Some((items, routed)) = analysis::module_routes(module, decycle) else {
        return Check {
            rejected: Vec::new(),
            at: HashSet::new(),
            routed: HashSet::new(),
            participants: HashSet::new(),
        };
    };
    let participants = analysis::participants(items, &routed);
    let impls: Vec<(usize, &ItemImpl, Names)> = items
        .iter()
        .enumerate()
        .filter_map(|(k, item)| match item {
            Item::Impl(im) => Some((k, im, node_of(im, &routed)?)),
            _ => None,
        })
        .collect();
    // Every impl of a routed trait, a wrapper's without a head (`impl<X, Y> Tr for (X, Y)`) too.
    let module_impls: Vec<&ItemImpl> = items
        .iter()
        .filter_map(|item| match item {
            Item::Impl(im) if analysis::impls_routed_trait(im, &routed) => Some(im),
            _ => None,
        })
        .collect();
    let graph = Graph::of(&impls, &module_impls, &routed, &participants);
    let mut rejected = Vec::new();
    let mut at = HashSet::new();
    for (node, (k, im, _)) in impls.iter().enumerate() {
        let cx = Cx {
            im,
            node,
            routed: &routed,
            participants: &participants,
            params: type_param_idents(&im.generics),
            graph: &graph,
            impls: &impls,
        };
        for pred in im
            .generics
            .where_clause
            .iter()
            .flat_map(|wc| &wc.predicates)
        {
            let WherePredicate::Type(pt) = pred else {
                continue;
            };
            let mut found = Found::default();
            found.visit_type(&pt.bounded_ty);
            pt.bounds.iter().for_each(|b| found.visit_bound(b));
            // The bounds a trait-side bound would take, when the projection is the bounded type.
            let bounded = strip_parens(&pt.bounded_ty);
            let bounds = &pt.bounds;
            let trait_side = |tp: &TypePath| {
                (quote!(#tp).to_string() == quote!(#bounded).to_string())
                    .then(|| shown(&quote!(#bounds)))
            };
            if let Some(r) = cx.reject(&found, quote!(#pred), &trait_side) {
                at.insert((*k, quote!(#pred).to_string()));
                rejected.push(r);
            }
        }
        for param in &im.generics.params {
            let GenericParam::Type(tp) = param else {
                continue;
            };
            let mut found = Found::default();
            tp.bounds.iter().for_each(|b| found.visit_bound(b));
            if let Some(r) = cx.reject(&found, quote!(#tp), &|_| None) {
                at.insert((*k, tp.ident.to_string()));
                rejected.push(r);
            }
        }
    }
    Check {
        rejected,
        at,
        routed,
        participants,
    }
}

impl Check {
    /// `items`, the module's items, for the fallback emitted after the errors. An impl of a routed
    /// trait loses the bounds rejected here, and its bounds on routed traits of `Self` and of the
    /// types that name a member. So the impls no longer lead back to each other, a projection on a
    /// member normalizes through the member's impl, and the errors stand alone. A bound on a type
    /// parameter, which a body relies on, stays.
    pub(crate) fn quiet(&self, items: &[Item]) -> Vec<Item> {
        items
            .iter()
            .enumerate()
            .map(|(k, item)| self.quiet_item(k, item))
            .collect()
    }

    fn quiet_item(&self, k: usize, item: &Item) -> Item {
        let mut item = item.clone();
        let Item::Impl(im) = &mut item else {
            return item;
        };
        if !analysis::impls_routed_trait(im, &self.routed) {
            return item;
        }
        for param in im.generics.params.iter_mut() {
            if let GenericParam::Type(tp) = param {
                if self.at.contains(&(k, tp.ident.to_string())) {
                    tp.colon_token = None;
                    tp.bounds.clear();
                }
            }
        }
        let params = type_param_idents(&im.generics);
        let Some(where_clause) = &mut im.generics.where_clause else {
            return item;
        };
        let predicates = std::mem::take(&mut where_clause.predicates);
        for mut pred in predicates {
            if self.at.contains(&(k, quote!(#pred).to_string())) {
                continue;
            }
            if let WherePredicate::Type(pt) = &mut pred {
                let ty = strip_parens(&pt.bounded_ty);
                let on_member = is_self(ty)
                    || (!is_param(ty, &params)
                        && !analysis::nested_participants(ty, &self.participants).is_empty());
                if on_member {
                    let bounds = std::mem::take(&mut pt.bounds);
                    pt.bounds = bounds
                        .into_iter()
                        .filter(|b| !is_routed_bound(b, &self.routed))
                        .collect();
                    if pt.bounds.is_empty() {
                        continue;
                    }
                }
            }
            where_clause.predicates.push(pred);
        }
        if where_clause.predicates.is_empty() {
            im.generics.where_clause = None;
        }
        item
    }
}

/// The names of `im`'s node: its self type's head and its routed trait, both by bare name.
fn node_of(im: &ItemImpl, routed: &HashSet<Ident>) -> Option<Names> {
    let trait_ = im
        .trait_
        .as_ref()
        .and_then(|(_, path, _)| bare_ident(path))?;
    if !routed.contains(trait_) {
        return None;
    }
    Some((analysis::self_head(im)?.to_string(), trait_.to_string()))
}

fn is_self(ty: &Type) -> bool {
    matches!(ty, Type::Path(TypePath { qself: None, path }) if path.is_ident("Self"))
}

fn is_param(ty: &Type, params: &HashSet<Ident>) -> bool {
    matches!(ty, Type::Path(TypePath { qself: None, path })
        if path.get_ident().is_some_and(|i| params.contains(i)))
}

/// The impls of routed traits, and which reach which along their routed bounds.
struct Graph {
    edges: HashMap<Node, Vec<Node>>,
}

impl Graph {
    /// The edges go from each impl to the impls its routed bounds may select, read as the
    /// structural engine reads them: a bound on a member reaches each member its type names, and a
    /// bound on a wrapper the module implements reaches what that impl demands of its parts. A
    /// bound on a member selects the impls whose header matches it (`may_select`).
    fn of(
        impls: &[(usize, &ItemImpl, Names)],
        module_impls: &[&ItemImpl],
        routed: &HashSet<Ident>,
        participants: &HashSet<Ident>,
    ) -> Self {
        let mut edges: HashMap<Node, Vec<Node>> = HashMap::new();
        for (from, (_, im, _)) in impls.iter().enumerate() {
            let cx = Reach {
                im,
                module_impls,
                routed,
                participants,
                params: type_param_idents(&im.generics),
            };
            let mut reached = Vec::new();
            for pt in crate::names::type_predicates(&im.generics) {
                let mut pt = pt.clone();
                pt.bounded_ty = crate::structural::subst_self(&pt.bounded_ty, &im.self_ty);
                cx.reach(&pt, 0, &mut reached);
            }
            let to = edges.entry(from).or_default();
            for (member, trait_path) in &reached {
                to.extend(
                    impls
                        .iter()
                        .enumerate()
                        .filter(|(_, (_, j, _))| may_select(j, member, trait_path, im))
                        .map(|(n, _)| n),
                );
            }
        }
        Graph { edges }
    }

    /// A shortest path from `from` to `to`, both included, if `to` is reachable.
    fn path(&self, from: Node, to: Node) -> Option<Vec<Node>> {
        let mut parent: HashMap<Node, Node> = HashMap::new();
        let mut queue = VecDeque::from([from]);
        let mut seen = HashSet::from([from]);
        while let Some(n) = queue.pop_front() {
            if n == to {
                let mut out = vec![n];
                let mut at = n;
                while let Some(p) = parent.get(&at) {
                    out.push(*p);
                    at = *p;
                }
                out.reverse();
                return Some(out);
            }
            for &next in self.edges.get(&n).into_iter().flatten() {
                if seen.insert(next) {
                    parent.insert(next, n);
                    queue.push_back(next);
                }
            }
        }
        None
    }
}

/// How many wrappers deep `Reach` follows what a wrapper's impl demands, as the structural engine
/// does. Past that, a wrapper is taken to need every member inside it.
const WRAPPER_DEPTH: usize = 8;

/// What `Graph::of` reads one impl's bounds against.
struct Reach<'a> {
    im: &'a ItemImpl,
    module_impls: &'a [&'a ItemImpl],
    routed: &'a HashSet<Ident>,
    participants: &'a HashSet<Ident>,
    params: HashSet<Ident>,
}

impl Reach<'_> {
    /// Add to `out` the member types, each with its bound's trait, that the predicate `pt` of
    /// `self.im`, `Self` resolved, reaches.
    fn reach(&self, pt: &syn::PredicateType, depth: usize, out: &mut Vec<(Type, Path)>) {
        let ty = strip_parens(&pt.bounded_ty);
        if is_param(ty, &self.params) {
            return;
        }
        let members: Vec<Type> =
            crate::names::bare_named_in(ty, &|i| self.participants.contains(i))
                .into_iter()
                .map(|tp| Type::Path(tp.clone()))
                .collect();
        let head = crate::names::local_type_head_ident(ty);
        let member_head = head.is_some_and(|h| self.participants.contains(&h));
        for b in &pt.bounds {
            let TypeParamBound::Trait(tb) = b else {
                continue;
            };
            if !bare_ident(&tb.path).is_some_and(|t| self.routed.contains(t)) {
                continue;
            }
            if !member_head && depth < WRAPPER_DEPTH {
                let demands =
                    crate::premise_flow::wrapper_demands(self.im, pt, tb, self.module_impls);
                if let Some(demands) = demands {
                    for q in &demands {
                        self.reach(q, depth + 1, out);
                    }
                    continue;
                }
            }
            out.extend(members.iter().map(|m| (m.clone(), tb.path.clone())));
        }
    }
}

/// Whether the impl `j` may be the one that proves `member: trait_path`, a bound of `receiver`: the
/// trait by its bare name, and the header and the bound match, either one as an instance of the
/// other (`impl Tr<u8> for Stmt<u8>` and `Stmt<S>: Tr<A>`, or `impl<T> Tr<T> for Stmt<T>` and
/// `Stmt<u8>: Tr<u8>`). When neither matches, no edge is drawn; rustc then reports any loop it
/// meets itself.
fn may_select(j: &ItemImpl, member: &Type, trait_path: &Path, receiver: &ItemImpl) -> bool {
    use crate::unify::{Matcher, Params, Reading};
    let Some((_, j_trait, _)) = &j.trait_ else {
        return false;
    };
    let (Some(js), Some(bs)) = (j_trait.segments.last(), trait_path.segments.last()) else {
        return false;
    };
    if js.ident != bs.ident {
        return false;
    }
    let (jp, rp) = (Params::of(j), Params::of(receiver));
    let mut forward = Matcher::new(&jp, &rp, Reading::Premises);
    if forward.ty(&j.self_ty, member) && forward.args(&js.arguments, &bs.arguments) {
        return true;
    }
    let mut backward = Matcher::new(&rp, &jp, Reading::Premises);
    backward.ty(member, &j.self_ty) && backward.args(&bs.arguments, &js.arguments)
}

/// The projections a predicate names: qualified ones (`<M as Tr>::X`) and `Self::X`, outermost
/// first. An associated-type binding of a bound is not read.
#[derive(Default)]
struct Found {
    projections: Vec<TypePath>,
}

impl Found {
    fn visit_bound(&mut self, bound: &TypeParamBound) {
        self.visit_type_param_bound(bound);
    }
}

impl<'ast> Visit<'ast> for Found {
    fn visit_type_path(&mut self, tp: &'ast TypePath) {
        let self_projection = tp.qself.is_none()
            && tp.path.leading_colon.is_none()
            && tp.path.segments.len() > 1
            && tp.path.segments[0].ident == "Self";
        if tp.qself.is_some() || self_projection {
            self.projections.push(tp.clone());
        }
        syn::visit::visit_type_path(self, tp);
    }
    fn visit_assoc_type(&mut self, _: &'ast syn::AssocType) {}
    fn visit_assoc_const(&mut self, _: &'ast syn::AssocConst) {}
    fn visit_constraint(&mut self, _: &'ast syn::Constraint) {}
    fn visit_expr(&mut self, _: &'ast syn::Expr) {}
}

/// What `check` reads one impl against.
struct Cx<'a> {
    im: &'a ItemImpl,
    node: Node,
    routed: &'a HashSet<Ident>,
    participants: &'a HashSet<Ident>,
    params: HashSet<Ident>,
    graph: &'a Graph,
    impls: &'a [(usize, &'a ItemImpl, Names)],
}

impl Cx<'_> {
    /// The error for the first projection in `found` that this module rejects, reported at `at`.
    /// `trait_side` gives the predicate's bounds when the projection is its bounded type.
    fn reject(
        &self,
        found: &Found,
        at: TokenStream,
        trait_side: &dyn Fn(&TypePath) -> Option<String>,
    ) -> Option<Rejected> {
        found.projections.iter().find_map(|tp| {
            let (nodes, trait_seg, item) = self.projection_nodes(tp)?;
            // The impls that may be the projection's: this impl itself, or one that leads back.
            let (node, path) = nodes.iter().find_map(|&n| {
                if n == self.node {
                    return Some((n, None));
                }
                self.graph.path(n, self.node).map(|p| (n, Some(p)))
            })?;
            let shown_proj = shown(&quote!(#tp));
            let assoc = item.to_string();
            let bound = trait_side(tp).unwrap_or_else(|| "..".to_string());
            let on_trait = format!("`type {assoc}: {bound};`");
            let Some(path) = path else {
                let given = self.im.items.iter().find_map(|it| match it {
                    ImplItem::Type(t) if t.ident == item => Some(shown(&quote!(#{&t.ty}))),
                    _ => None,
                });
                let instead = given.map_or_else(String::new, |ty| {
                    format!("write the type this impl gives it, `{ty}`, instead, or ")
                });
                return Some(Rejected {
                    at: at.clone(),
                    message: format!(
                        "decycle: this bound names `{shown_proj}`, an associated type of this impl \
                         itself: rustc cannot prove such a bound (E0275)"
                    ),
                    help: format!("{instead}bound the associated type on the trait ({on_trait})"),
                });
            };
            let head_of = |n: Node| self.impls[n].2 .0.as_str();
            let mut heads: Vec<&str> = vec![head_of(self.node)];
            for &n in &path {
                if heads.last() != Some(&head_of(n)) {
                    heads.push(head_of(n));
                }
            }
            let chain = heads
                .iter()
                .map(|h| format!("`{}`", h.trim_start_matches("r#")))
                .collect::<Vec<_>>()
                .join(" → ");
            let member = tp.qself.as_ref().map(|q| strip_parens(&q.ty))?;
            let member = shown(&quote!(#member));
            let trait_name = &trait_seg.ident;
            let given = self.given(node, &item).unwrap_or_else(|| "..".to_string());
            let binding = match &trait_seg.arguments {
                PathArguments::AngleBracketed(a) if !a.args.is_empty() => {
                    let args = &a.args;
                    format!("{trait_name}<{}, {assoc} = {given}>", shown(&quote!(#args)))
                }
                _ => format!("{trait_name}<{assoc} = {given}>"),
            };
            Some(Rejected {
                at: at.clone(),
                message: format!(
                    "decycle: this bound names `{shown_proj}`, an associated type of `{}`, whose \
                     impl of `{trait_name}` leads back to this impl ({chain}): rustc cannot prove \
                     such a bound (E0275)",
                    head_of(node).trim_start_matches("r#")
                ),
                help: format!(
                    "bound the associated type on the trait ({on_trait}), or give its type in the \
                     bound on the member (`{member}: {binding}`)"
                ),
            })
        })
    }

    /// The type that the impl `node` gives `item`, when it names none of that impl's parameters,
    /// nor `Self`: then it is the same type in the impl naming it.
    fn given(&self, node: Node, item: &Ident) -> Option<String> {
        let (_, im, _) = &self.impls[node];
        let ty = im.items.iter().find_map(|it| match it {
            ImplItem::Type(t) if t.ident == *item => Some(&t.ty),
            _ => None,
        })?;
        let names = crate::unify::Names::of_value(&crate::unify::Value::Type(ty.clone()));
        let params = crate::unify::Params::of(im);
        (!names.opaque && !names.idents.contains("Self") && !params.mentioned_by(&names))
            .then(|| shown(&quote!(#ty)))
    }

    /// The impls that may give the associated type `tp` names (`may_select`), with the trait's
    /// segment and the associated type's ident, when `tp` is a projection the check reads.
    fn projection_nodes(&self, tp: &TypePath) -> Option<(Vec<Node>, syn::PathSegment, Ident)> {
        let Some(q) = &tp.qself else {
            // `Self::X`, for an `X` this impl defines.
            let item = &tp.path.segments.get(1)?.ident;
            let defines = self
                .im
                .items
                .iter()
                .any(|it| matches!(it, ImplItem::Type(t) if t.ident == *item));
            let trait_seg = self.im.trait_.as_ref()?.1.segments.last()?;
            return defines.then(|| (vec![self.node], trait_seg.clone(), item.clone()));
        };
        let trait_seg = tp.path.segments.iter().nth(q.position.checked_sub(1)?)?;
        let item = &tp.path.segments.get(q.position)?.ident;
        if !self.routed.contains(&trait_seg.ident) {
            return None;
        }
        let ty = strip_parens(&q.ty);
        let member = if is_self(ty) {
            (*self.im.self_ty).clone()
        } else {
            let head = crate::names::local_type_head_ident(ty)?;
            if self.params.contains(&head) || !self.participants.contains(&head) {
                return None;
            }
            ty.clone()
        };
        let trait_path = Path::from(trait_seg.clone());
        let nodes: Vec<Node> = self
            .impls
            .iter()
            .enumerate()
            .filter(|(_, (_, j, _))| may_select(j, &member, &trait_path, self.im))
            .map(|(n, _)| n)
            .collect();
        (!nodes.is_empty()).then(|| (nodes, trait_seg.clone(), item.clone()))
    }
}
