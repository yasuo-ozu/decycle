//! [`analyze_items`]: the obligation graph of impls a caller hands over, matched by full path.

use crate::names::{strip_leading_self, strip_parens};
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
    Generics, Item, ItemImpl, Path, PathArguments, PredicateType, TraitBound, TraitBoundModifier,
    Type, TypeParamBound, TypePath, WherePredicate,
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

    /// The last segment's ident. A parsed path always has one.
    pub(crate) fn last_ident(&self) -> Option<&Ident> {
        self.0.segments.last().map(|s| &s.ident)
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

/// One impl of a listed trait: a (self type, trait) pair.
#[derive(Clone)]
pub struct ImplNode {
    /// The last segment of the impl's self type: `Expr` in `impl Parse<A> for crate::ast::Expr<S>`.
    pub ident: Ident,
    /// The impl's trait as written, arguments kept: `Parse<A>`.
    pub trait_path: PathKey,
    /// The impl's where predicates that are not part of the cycle: every bound that reaches no
    /// node. A predicate with both kinds of bound keeps only the others: in `B: Tr + Clone`, where
    /// `B: Tr` reaches a node, the premise is `B: Clone`. Bounds inline on a type parameter
    /// (`impl<T: Clone>`) stay on the impl's generics and are not copied here.
    pub premises: Vec<WherePredicate>,
}

impl fmt::Debug for ImplNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let premises: Vec<String> = self
            .premises
            .iter()
            .map(|p| p.to_token_stream().to_string())
            .collect();
        f.debug_struct("ImplNode")
            .field("ident", &self.ident)
            .field("trait_path", &self.trait_path)
            .field("premises", &premises)
            .finish()
    }
}

/// A where bound of one node that reaches another node. Its trait is the target node's trait.
#[derive(Clone)]
pub struct BoundEdge {
    /// How the bound names the target.
    pub kind: EdgeKind,
    /// The bound's trait arguments: `<A>` in `Stmt<S>: Parse<A>`.
    pub trait_args: PathArguments,
}

/// How a bound names its target node.
#[derive(Clone)]
pub enum EdgeKind {
    /// The bound is on the target type itself. These are the type's arguments in the bound: `<S>`
    /// in `Stmt<S>: Parse<A>`.
    Direct(PathArguments),
    /// The bound is on a type around the target. This is the whole bounded type:
    /// `Vec<Box<Stmt<S>>>` in `Vec<Box<Stmt<S>>>: Parse<A>`.
    Peeled(Path),
}

impl fmt::Debug for BoundEdge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let trait_args = self.trait_args.to_token_stream().to_string();
        f.debug_struct("BoundEdge")
            .field("kind", &self.kind)
            .field("trait_args", &trait_args)
            .finish()
    }
}

impl fmt::Debug for EdgeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EdgeKind::Direct(args) => write!(f, "Direct({})", args.to_token_stream()),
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
/// impl whose self type is not a path (`&T`, `(A, B)`) is no node.
///
/// Each where bound of a node that uses a listed trait gives a [`BoundEdge`] to every node it reaches:
/// a node whose self type is named in the bounded type, at any depth, by an equal [`PathKey`], and
/// whose trait is the bound's trait. `Stmt<S>: Parse<A>` reaches the node (`Stmt`, `Parse`)
/// directly. `Vec<Box<Stmt<S>>>: Parse<A>` reaches it peeled. A bound reaches a node whether or not
/// that node is on a cycle. Types are matched by their full path: `crate::other::Stmt` does not
/// reach a node for `Stmt`. Every other bound is one of the node's premises.
///
/// Before matching, a leading `self::` is trimmed from each listed trait, and from every path in an
/// impl's header and generics, so the node's premises and the edges hold the trimmed paths.
///
/// Bounds that reach no node, whatever they name:
/// - a bound on `Self` (or a path starting with `Self`), or on a type parameter of the impl;
/// - a bound under a `for<..>` binder, on the predicate or on the bound;
/// - a bound on a type that is not a path (`(A, Stmt): Tr`, `&Stmt: Tr`);
/// - a `?Trait` bound.
///
/// Two impls with the same self type and trait (`Tr<u8>` and `Tr<u16>` for one type) are one node.
/// Their premises are appended, and the node has the edges of both.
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
                *index
                    .entry((im.ty.clone(), im.trait_path.clone()))
                    .or_insert_with(|| {
                        ctx.insert_node(ImplNode {
                            ident: im.ident.clone(),
                            trait_path: im.trait_path.clone(),
                            premises: Vec::new(),
                        })
                        .expect("insertion into a VecGraph cannot fail")
                    })
            })
            .collect();

        let mut seen = HashSet::new();
        for (im, from) in impls.iter().zip(from) {
            let params = crate::names::type_param_idents(&im.generics);
            for pred in crate::names::where_predicates(&im.generics) {
                let pt = match pred {
                    WherePredicate::Type(pt) if pt.lifetimes.is_none() => pt,
                    _ => {
                        ctx.node_mut(from).premises.push(pred.clone());
                        continue;
                    }
                };
                let mut premise_bounds = Punctuated::new();
                for bound in &pt.bounds {
                    let reached = bound_edges(&pt.bounded_ty, bound, &params, traits, &index);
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
                    ctx.node_mut(from)
                        .premises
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
    ident: Ident,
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
        let ty = PathKey::new(self_path);
        Some(NodeImpl {
            ident: ty.last_ident()?.clone(),
            ty,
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

/// Trims a leading `self::` from every path it visits.
pub(crate) struct TrimSelf;

impl VisitMut for TrimSelf {
    fn visit_path_mut(&mut self, path: &mut Path) {
        strip_leading_self(path);
        syn::visit_mut::visit_path_mut(self, path);
    }
}

/// The nodes `bounded: bound` reaches, with the edge to each. Empty when it reaches none.
fn bound_edges<N: Copy>(
    bounded: &Type,
    bound: &TypeParamBound,
    params: &HashSet<Ident>,
    traits: &HashSet<PathKey>,
    index: &HashMap<(PathKey, PathKey), N>,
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
    let trait_args = path
        .segments
        .last()
        .map_or(PathArguments::None, |s| s.arguments.clone());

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
        let Some(&to) = index.get(&key) else {
            continue;
        };
        let kind = if std::ptr::eq(tp, head) {
            EdgeKind::Direct(
                tp.path
                    .segments
                    .last()
                    .map_or(PathArguments::None, |s| s.arguments.clone()),
            )
        } else {
            EdgeKind::Peeled(head.path.clone())
        };
        out.push((
            to,
            BoundEdge {
                kind,
                trait_args: trait_args.clone(),
            },
        ));
    }
    out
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
