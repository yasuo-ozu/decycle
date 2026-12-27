//! [`analyze_items`]: the obligation graph of impls a caller hands over, matched by full path.

use crate::names::{strip_leading_self, strip_parens};
use crate::unify::{Matcher, Params, Reading, Value};
use proc_macro2::{Ident, TokenStream};
use safegraph::graph::Graph as _;
use safegraph::VecGraph;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::visit_mut::VisitMut;
use syn::{
    parse_quote, ConstParam, ExprPath, ExprStruct, GenericArgument, GenericParam, Generics, Item,
    ItemImpl, PatStruct, PatTupleStruct, Path, PredicateType, QSelf, TraitBound,
    TraitBoundModifier, Type, TypeParam, TypeParamBound, TypePath, WherePredicate,
};
use template_quote::ToTokens;

/// A path compared by its segment names only.
///
/// Two keys are equal when both have a leading `::` or both have none, and their segments have
/// the same idents. Generic arguments are kept, but not compared: `Parse<A>` equals `Parse<B>` and
/// `Parse`. Every prefix counts: `crate::m::Tr`, `::m::Tr`, `self::Tr` and `Tr` are four different
/// keys. [`analyze_items`] and `process_module_with_graph` trim a leading `self::` from the paths
/// they read before they compare them.
///
/// A key is the path itself (`#[repr(transparent)]`): [`PathKey::from_ref`] and
/// [`PathKey::from_mut`] view a `Path` as a key without copying it, and `as_ref` / `as_mut` view a
/// key as its path. It is not `Borrow<Path>`, since a `Path` compares its arguments too.
#[derive(Clone)]
#[repr(transparent)]
pub struct PathKey(Path);

impl PathKey {
    /// The key of `path`.
    pub fn new(path: Path) -> Self {
        PathKey(path)
    }

    /// `path`, viewed as a key.
    pub fn from_ref(path: &Path) -> &Self {
        // SAFETY: `PathKey` is `#[repr(transparent)]` over `Path`, so the two have one layout.
        unsafe { &*(path as *const Path).cast::<Self>() }
    }

    /// `path`, viewed as a key, mutably.
    pub fn from_mut(path: &mut Path) -> &mut Self {
        // SAFETY: as in `from_ref`.
        unsafe { &mut *(path as *mut Path).cast::<Self>() }
    }

    /// The path, with its arguments.
    pub fn into_path(self) -> Path {
        self.0
    }
}

impl AsRef<Path> for PathKey {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsMut<Path> for PathKey {
    fn as_mut(&mut self) -> &mut Path {
        &mut self.0
    }
}

impl From<Path> for PathKey {
    fn from(path: Path) -> Self {
        PathKey::new(path)
    }
}

impl From<Ident> for PathKey {
    fn from(ident: Ident) -> Self {
        PathKey::new(Path::from(ident))
    }
}

impl PartialEq for PathKey {
    fn eq(&self, other: &Self) -> bool {
        self.0.leading_colon.is_some() == other.0.leading_colon.is_some()
            && self.0.segments.len() == other.0.segments.len()
            && self
                .0
                .segments
                .iter()
                .zip(&other.0.segments)
                .all(|(a, b)| a.ident == b.ident)
    }
}

impl Eq for PathKey {}

impl Hash for PathKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.leading_colon.is_some().hash(state);
        for segment in &self.0.segments {
            segment.ident.hash(state);
        }
    }
}

impl ToTokens for PathKey {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        self.0.to_tokens(tokens);
    }
}

impl fmt::Display for PathKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.to_token_stream())
    }
}

impl fmt::Debug for PathKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PathKey({self})")
    }
}

/// One impl of a listed trait: a (self type, trait) pair, with the impl's header.
#[derive(Clone)]
pub struct ImplNode {
    /// The impl's generic parameters, inline bounds kept: `<S, A: Copy>` in
    /// `impl<S, A: Copy> Parse<A> for crate::ast::Expr<S>`.
    ///
    /// Its where clause holds the impl's premises: the where predicates that are not part of the
    /// cycle, that is every bound that reaches no node. A predicate with both kinds of bound keeps
    /// only the others: in `B: Tr + Clone`, where `B: Tr` reaches a node, the premise is
    /// `B: Clone`. The where clause is `None` when there are no premises.
    pub generics: Generics,
    /// The impl's self type as written, arguments kept: `crate::ast::Expr<S>`.
    pub ty: Path,
    /// The impl's trait as written, arguments kept: `Parse<A>`.
    pub trait_path: Path,
}

impl fmt::Debug for ImplNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let where_clause = &self.generics.where_clause;
        f.debug_struct("ImplNode")
            .field("generics", &self.generics.to_token_stream().to_string())
            .field("where_clause", &where_clause.to_token_stream().to_string())
            .field("ty", &self.ty.to_token_stream().to_string())
            .field("trait_path", &self.trait_path.to_token_stream().to_string())
            .finish()
    }
}

/// A where bound of one node that reaches another node: the target's header, with `args` for its
/// generic parameters. `Stmt<S>: Parse<Vec<A>>`, toward `impl<S2, A2> Parse<A2> for Stmt<S2>`, has
/// the arguments `[S, Vec<A>]`.
#[derive(Clone)]
pub struct BoundEdge {
    /// How the bound names the target.
    pub kind: EdgeKind,
    /// One argument for each of the target's generic parameters, in order, in the terms of the
    /// impl the bound is on. A lifetime parameter the header leaves free is `'_`.
    pub args: Vec<GenericArgument>,
}

/// How a bound names its target node.
#[derive(Clone)]
pub enum EdgeKind {
    /// The bound is on the target type itself: `Stmt<S>: Parse<A>`.
    Direct,
    /// The bound is on a type around the target. This is the whole bounded type:
    /// `Vec<Box<Stmt<S>>>` in `Vec<Box<Stmt<S>>>: Parse<A>`.
    Peeled(Path),
}

impl fmt::Debug for BoundEdge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let args: Vec<String> = self
            .args
            .iter()
            .map(|a| a.to_token_stream().to_string())
            .collect();
        f.debug_struct("BoundEdge")
            .field("kind", &self.kind)
            .field("args", &args)
            .finish()
    }
}

impl fmt::Debug for EdgeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EdgeKind::Direct => write!(f, "Direct"),
            EdgeKind::Peeled(path) => write!(f, "Peeled({})", path.to_token_stream()),
        }
    }
}

/// The graph [`analyze_items`] returns: [`ImplNode`]s and the [`BoundEdge`]s between them.
pub type Graph = VecGraph<ImplNode, BoundEdge>;

/// The obligation graph of `items`, for the traits in `traits`.
///
/// Each impl of a listed trait for a path type is an [`ImplNode`], one per (self type, trait). A trait
/// is listed when its path, as written in the impl, equals one of `traits` as a [`PathKey`]. An
/// impl whose self type is not a path (`&T`, `(A, B)`), or is one of its own type parameters
/// (`impl<T> Tr for T`), is no node.
///
/// Each where bound of a node that uses a listed trait gives a [`BoundEdge`] to every node it reaches:
/// a node whose self type is named in the bounded type, at any depth, by an equal [`PathKey`],
/// whose trait is the bound's trait, and whose header matches the bound (its generic parameters
/// can be given arguments that make its self type and trait the bound's). `Stmt<S>: Parse<A>`
/// reaches the node (`Stmt`, `Parse`) directly. `Vec<Box<Stmt<S>>>: Parse<A>` reaches it peeled.
/// A bound reaches a node whether or not that node is on a cycle. Types are matched by their full
/// path: `crate::other::Stmt` does not reach a node for `Stmt`. Every other bound is a premise:
/// it goes in the where clause of the node's `generics`.
///
/// Before matching, a leading `self::` is trimmed from each listed trait, and from every path in an
/// impl's header and generics, so the node's premises and the edges hold the trimmed paths. In a
/// qualified path it is trimmed from the trait: `<Stmt as self::Other>::Out` is
/// `<Stmt as Other>::Out`.
///
/// Bounds that reach no node, whatever they name:
/// - a bound on `Self` (or a path starting with `Self`), or on a type parameter of the impl;
/// - a bound under a `for<..>` binder, on the predicate or on the bound;
/// - a bound on a type that is not a path (`(A, Stmt): Tr`, `&Stmt: Tr`);
/// - a `?Trait` bound.
///
/// Two impls with the same self type and trait (`Tr<u8>` and `Tr<u16>` for one type) are one node,
/// with the header of the first. Their premises are appended, and the node has the edges of both;
/// a bound is matched against the first header only.
pub fn analyze_items<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    traits: &HashSet<PathKey>,
) -> Graph {
    let traits: HashSet<PathKey> = traits
        .iter()
        .map(|t| {
            let mut path = t.0.clone();
            strip_leading_self(&mut path);
            PathKey(path)
        })
        .collect();
    let traits = &traits;
    let impls: Vec<NodeImpl> = items
        .into_iter()
        .filter_map(|item| match item {
            Item::Impl(im) => NodeImpl::of(im, traits),
            _ => None,
        })
        .collect();

    let mut graph = Graph::default();
    graph.scope_mut(|mut ctx| {
        // One node per (self type, trait), in the order of first appearance.
        let mut index = HashMap::new();
        let from: Vec<_> = impls
            .iter()
            .map(|im| {
                index
                    .entry((im.ty.clone(), im.trait_path.clone()))
                    .or_insert_with(|| {
                        let ix = ctx
                            .insert_node(ImplNode {
                                generics: Generics {
                                    where_clause: None,
                                    ..im.generics.clone()
                                },
                                ty: im.ty.as_ref().clone(),
                                trait_path: im.trait_path.as_ref().clone(),
                            })
                            .expect("insertion into a VecGraph cannot fail");
                        (ix, im)
                    })
                    .0
            })
            .collect();

        let mut seen = HashSet::new();
        for (im, from) in impls.iter().zip(from) {
            let params = crate::names::type_param_idents(&im.generics);
            let source = Params::of_params(&im.generics.params);
            for pred in crate::names::where_predicates(&im.generics) {
                let pt = match pred {
                    WherePredicate::Type(pt) if pt.lifetimes.is_none() => pt,
                    _ => {
                        let premises = ctx.node_mut(from).generics.make_where_clause();
                        premises.predicates.push(pred.clone());
                        continue;
                    }
                };
                let mut premise_bounds = Punctuated::new();
                for bound in &pt.bounds {
                    let reached =
                        bound_edges(&pt.bounded_ty, bound, &params, &source, traits, &index);
                    if reached.is_empty() {
                        premise_bounds.push(bound.clone());
                    }
                    for (to, edge) in reached {
                        if seen.insert((from, to, format!("{edge:?}"))) {
                            ctx.insert_edge(edge, [from, to])
                                .expect("both endpoints are nodes");
                        }
                    }
                }
                if !premise_bounds.is_empty() {
                    let premises = ctx.node_mut(from).generics.make_where_clause();
                    premises
                        .predicates
                        .push(WherePredicate::Type(PredicateType {
                            bounds: premise_bounds,
                            ..pt.clone()
                        }));
                }
            }
        }
    });
    graph
}

/// The header of an impl of a listed trait, `self::` trimmed.
struct NodeImpl {
    ty: PathKey,
    trait_path: PathKey,
    generics: Generics,
}

impl NodeImpl {
    /// `None` unless `im` implements a listed trait (not `!Trait`) for a path type.
    fn of(im: &ItemImpl, traits: &HashSet<PathKey>) -> Option<Self> {
        let (trait_path, self_path) = node_header(im)?;
        let trait_path = PathKey::new(trait_path);
        if !traits.contains(&trait_path) {
            return None;
        }
        let mut generics = im.generics.clone();
        TrimSelf.visit_generics_mut(&mut generics);
        if self_path
            .get_ident()
            .is_some_and(|i| crate::names::type_param_idents(&generics).contains(i))
        {
            return None;
        }
        Some(NodeImpl {
            ty: PathKey::new(self_path),
            trait_path,
            generics,
        })
    }
}

/// The trait path and self-type path of a positive trait impl for a path type, `self::` trimmed.
pub(crate) fn node_header(im: &ItemImpl) -> Option<(Path, Path)> {
    let (None, trait_path, _) = im.trait_.as_ref()? else {
        return None;
    };
    let Type::Path(TypePath { qself: None, path }) = strip_parens(&im.self_ty) else {
        return None;
    };
    let (mut trait_path, mut self_path) = (trait_path.clone(), path.clone());
    TrimSelf.visit_path_mut(&mut trait_path);
    TrimSelf.visit_path_mut(&mut self_path);
    Some((trait_path, self_path))
}

/// Trims a leading `self::` from every path it visits. In a qualified path, only from the trait:
/// `<Stmt as self::Other>::Out` becomes `<Stmt as Other>::Out`.
pub(crate) struct TrimSelf;

impl TrimSelf {
    /// The path of `<qself as path..>::rest`. Its first `qself.position` segments are the trait;
    /// trimming its `self` makes the trait one segment shorter. With no trait (`<T>::Out`), the path
    /// is the projection alone, and is left as it is.
    fn visit_qualified_mut(&mut self, qself: &mut QSelf, path: &mut Path) {
        self.visit_qself_mut(qself);
        if qself.position >= 2 {
            let len = path.segments.len();
            strip_leading_self(path);
            qself.position -= len - path.segments.len();
        }
        for segment in &mut path.segments {
            self.visit_path_segment_mut(segment);
        }
    }
}

impl VisitMut for TrimSelf {
    fn visit_path_mut(&mut self, path: &mut Path) {
        strip_leading_self(path);
        syn::visit_mut::visit_path_mut(self, path);
    }

    // Each node with a `QSelf` (syn's `Pat::Path` is an `ExprPath`).

    fn visit_type_path_mut(&mut self, tp: &mut TypePath) {
        match &mut tp.qself {
            Some(qself) => self.visit_qualified_mut(qself, &mut tp.path),
            None => syn::visit_mut::visit_type_path_mut(self, tp),
        }
    }

    fn visit_expr_path_mut(&mut self, ep: &mut ExprPath) {
        let Some(qself) = &mut ep.qself else {
            return syn::visit_mut::visit_expr_path_mut(self, ep);
        };
        for attr in &mut ep.attrs {
            self.visit_attribute_mut(attr);
        }
        self.visit_qualified_mut(qself, &mut ep.path);
    }

    fn visit_expr_struct_mut(&mut self, es: &mut ExprStruct) {
        let Some(qself) = &mut es.qself else {
            return syn::visit_mut::visit_expr_struct_mut(self, es);
        };
        for attr in &mut es.attrs {
            self.visit_attribute_mut(attr);
        }
        self.visit_qualified_mut(qself, &mut es.path);
        for field in &mut es.fields {
            self.visit_field_value_mut(field);
        }
        if let Some(rest) = &mut es.rest {
            self.visit_expr_mut(rest);
        }
    }

    fn visit_pat_struct_mut(&mut self, ps: &mut PatStruct) {
        let Some(qself) = &mut ps.qself else {
            return syn::visit_mut::visit_pat_struct_mut(self, ps);
        };
        for attr in &mut ps.attrs {
            self.visit_attribute_mut(attr);
        }
        self.visit_qualified_mut(qself, &mut ps.path);
        for field in &mut ps.fields {
            self.visit_field_pat_mut(field);
        }
        if let Some(rest) = &mut ps.rest {
            self.visit_pat_rest_mut(rest);
        }
    }

    fn visit_pat_tuple_struct_mut(&mut self, pt: &mut PatTupleStruct) {
        let Some(qself) = &mut pt.qself else {
            return syn::visit_mut::visit_pat_tuple_struct_mut(self, pt);
        };
        for attr in &mut pt.attrs {
            self.visit_attribute_mut(attr);
        }
        self.visit_qualified_mut(qself, &mut pt.path);
        for elem in &mut pt.elems {
            self.visit_pat_mut(elem);
        }
    }
}

/// The nodes `bounded: bound` reaches, with the edge to each. Empty when it reaches none.
fn bound_edges<N: Copy>(
    bounded: &Type,
    bound: &TypeParamBound,
    params: &HashSet<Ident>,
    source: &Params,
    traits: &HashSet<PathKey>,
    index: &HashMap<(PathKey, PathKey), (N, &NodeImpl)>,
) -> Vec<(N, BoundEdge)> {
    let TypeParamBound::Trait(TraitBound {
        lifetimes: None,
        modifier: TraitBoundModifier::None,
        path,
        ..
    }) = bound
    else {
        return Vec::new();
    };
    let trait_path = PathKey::new(path.clone());
    if !traits.contains(&trait_path) {
        return Vec::new();
    }
    let Type::Path(head @ TypePath { qself: None, .. }) = strip_parens(bounded) else {
        return Vec::new();
    };
    let mut found = TypePaths(Vec::new());
    found.visit_type(bounded);
    let mut out: Vec<(N, BoundEdge)> = Vec::new();
    for tp in found.0 {
        let first = &tp.path.segments[0].ident;
        let names_param = tp.path.leading_colon.is_none()
            && (first == "Self" || (tp.path.segments.len() == 1 && params.contains(first)));
        if names_param {
            continue;
        }
        let key = (PathKey::new(tp.path.clone()), trait_path.clone());
        let Some(&(to, target)) = index.get(&key) else {
            continue;
        };
        let Some(args) = header_args(target, &tp.path, path, source) else {
            continue;
        };
        let kind = if std::ptr::eq(tp, head) {
            EdgeKind::Direct
        } else {
            EdgeKind::Peeled(head.path.clone())
        };
        out.push((to, BoundEdge { kind, args }));
    }
    out
}

/// The arguments for `target`'s generic parameters that make its self type `ty` and its trait
/// `trait_path`, in the terms of the impl with parameters `source`. `None` when there are none:
/// the header does not match the bound. The paths are known to be equal as [`PathKey`]s, so only
/// their arguments are matched, segment by segment.
fn header_args(
    target: &NodeImpl,
    ty: &Path,
    trait_path: &Path,
    source: &Params,
) -> Option<Vec<GenericArgument>> {
    let vars = Params::of_params(&target.generics.params);
    let mut m = Matcher::new(&vars, source, Reading::Premises);
    for (pattern, path) in [
        (target.ty.as_ref(), ty),
        (target.trait_path.as_ref(), trait_path),
    ] {
        for (p, t) in pattern.segments.iter().zip(&path.segments) {
            if !m.args(&p.arguments, &t.arguments) {
                return None;
            }
        }
    }
    target
        .generics
        .params
        .iter()
        .map(|param| match param {
            GenericParam::Lifetime(l) => Some(GenericArgument::Lifetime(
                match m.subst.get(&l.lifetime.to_string()) {
                    Some(Value::Lifetime(lt)) => lt.clone(),
                    _ => parse_quote!('_),
                },
            )),
            GenericParam::Type(TypeParam { ident, .. })
            | GenericParam::Const(ConstParam { ident, .. }) => {
                match m.subst.get(&ident.to_string())? {
                    Value::Type(t) => Some(GenericArgument::Type(t.clone())),
                    Value::Const(e) => Some(GenericArgument::Const(e.clone())),
                    Value::Lifetime(_) => None,
                }
            }
        })
        .collect()
}

/// Every path type (no qself) inside a type, outermost first, as `names::bare_named_in` visits.
struct TypePaths<'ast>(Vec<&'ast TypePath>);

impl<'ast> Visit<'ast> for TypePaths<'ast> {
    fn visit_type_path(&mut self, tp: &'ast TypePath) {
        if tp.qself.is_none() && !tp.path.segments.is_empty() {
            self.0.push(tp);
        }
        syn::visit::visit_type_path(self, tp);
    }
}
