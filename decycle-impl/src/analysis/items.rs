//! [`analyze_items`]: the obligation graph of impls a caller hands over, matched by full path.

use crate::names::strip_parens;
use crate::unify::{Matcher, Params, Reading};
use proc_macro2::{Ident, TokenStream};
use safegraph::graph::Graph as _;
use safegraph::VecGraph;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{
    GenericArgument, Generics, Item, ItemImpl, Path, PathArguments, PredicateType, TraitBound,
    TraitBoundModifier, Type, TypeParamBound, TypePath, WherePredicate,
};
use template_quote::ToTokens;

/// A path compared by its segment names only.
///
/// Two keys are equal when both have a leading `::` or both have none, and their segments have
/// the same idents. Generic arguments are kept, but not compared: `Parse<A>` equals `Parse<B>` and
/// `Parse`. Every prefix counts: `crate::m::Tr`, `::m::Tr`, `self::Tr` and `Tr` are four different
/// keys. [`analyze_items`] and `process_module_with_graph` compare paths as written: they trim no
/// prefix, so `self::Stmt` and `Stmt` are different types to them.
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

/// One node of the graph [`analyze_items`] returns: an impl of a listed trait, or an obligation that
/// a where bound of such an impl asks for.
///
/// An [`Impl`](NodeKind::Impl) node is one impl. Its `generics`, `ty` and `trait_path` are the
/// impl's header as written: `impl<S, A: Copy> Parse<A> for crate::ast::Expr<S>`. The where clause
/// of its `generics` holds the impl's premises.
///
/// A [`Bound`](NodeKind::Bound) node is one obligation, `ty: trait_path`: a whole bound as written
/// (`Vec<Box<Stmt<S>>>: Parse<A>`), or a part peeled from one with the bound's trait
/// (`Stmt<S>: Parse<A>`). Its `generics` are those of the impl the bound is on, so the names in it
/// can be read. An obligation with the `ty` and `trait_path` of the one impl node it leads to, and
/// no other edge, is no node: [`analyze_items`] trims it, and the edge goes to that impl node.
///
/// A bound node that is left can still have exactly an impl node's header: the same generic
/// parameters, `ty` and `trait_path`. So only `kind` says which nodes are impls. See [`NodeKind`].
#[derive(Clone)]
pub struct ObligationNode {
    /// Whether the node is an impl or a bound. The header alone does not tell: see [`NodeKind`].
    pub kind: NodeKind,
    /// The generic parameters, inline bounds kept: an impl node's own (`<S, A: Copy>`), or those of
    /// the impl that a bound node's bound is on.
    ///
    /// An impl node's where clause holds the impl's premises: the where predicates that are not
    /// part of the cycle, that is every bound that reaches no impl node. A predicate with both
    /// kinds of bound keeps only the others: in `B: Tr + Clone`, where `B: Tr` reaches an impl
    /// node, the premise is `B: Clone`. The where clause is `None` when there are no premises. A
    /// bound node's where clause is always `None`.
    pub generics: Generics,
    /// The self type, arguments kept. An impl node's is the impl's, as written
    /// (`crate::ast::Expr<S>`). A bound node's is the bounded type as the bound spells it
    /// (`Vec<Box<Stmt<S>>>`), or a part that `peel` returned below it (`Stmt<S>`, `Self`).
    pub ty: Path,
    /// The trait, arguments kept. An impl node's is the impl's, as written (`Parse<A>`). A bound
    /// node's is the bound's, as written, associated-type constraints too (`Parse<A, Out = u8>`).
    pub trait_path: Path,
}

/// What an [`ObligationNode`] stands for.
///
/// The header does not tell an impl node from a bound node. A bound node spelled as an impl node's
/// type and trait is trimmed when it leads to that impl node alone. One that also leads on, through
/// a part peeled from it, is kept. Its generics are those of the impl the bound is on, so when
/// those are the target impl's too (here both have none), it has exactly the impl node's header:
///
/// ```text
/// impl Tr for Wrap<Stmt> {}
/// impl Tr for Stmt {}
/// impl Tr for Expr where Wrap<Stmt>: Tr {}
///
/// 0: impl   Wrap<Stmt>: Tr
/// 1: impl   Stmt: Tr
/// 2: impl   Expr: Tr
/// 3: bound  Wrap<Stmt>: Tr   (reaches 0, and 1 through its part `Stmt: Tr`, so it is kept)
/// edges: 2 -> 3, 3 -> 0, 3 -> 1
/// ```
///
/// Nodes 0 and 3 are both `impl Tr for Wrap<Stmt>`. `process_module_with_graph` finds each impl
/// node's impl by its header, so it takes the impl nodes by `kind`: were node 3 taken as an impl,
/// the impl `Wrap<Stmt>: Tr` would get node 3's edges as its where clause, or the two nodes would
/// be two impl nodes with one header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// An impl of a listed trait.
    Impl,
    /// An obligation that a where bound of an impl asks for: the whole bound, or a part peeled
    /// from it.
    Bound,
}

impl fmt::Debug for ObligationNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let where_clause = &self.generics.where_clause;
        f.debug_struct("ObligationNode")
            .field("kind", &self.kind)
            .field("generics", &self.generics.to_token_stream().to_string())
            .field("where_clause", &where_clause.to_token_stream().to_string())
            .field("ty", &self.ty.to_token_stream().to_string())
            .field("trait_path", &self.trait_path.to_token_stream().to_string())
            .finish()
    }
}

/// The graph [`analyze_items`] returns: [`ObligationNode`]s, and edges with no data. An edge
/// `a -> b` says that `a` needs `b`.
pub type Graph = VecGraph<ObligationNode, ()>;

/// The obligation graph of `items`, for the traits in `traits`, peeling bounded types with `peel`.
///
/// Each impl of a listed trait for a path type is an [`Impl`](NodeKind::Impl) node, one per impl.
/// So two impls of one trait for one type (`Tr<Vec<T>>` and `Tr<Option<U>>` for `A`) are two
/// nodes, each with its own premises. A trait is listed when its path, as written in the impl,
/// equals one of `traits` as a [`PathKey`]. An impl whose self type is not a path (`&T`,
/// `(A, B)`), or is one of its own type parameters (`impl<T> Tr for T`), is no node. A negative
/// impl (`impl !Tr for A`) is no node either.
///
/// Each where bound of an impl node that reaches an impl node becomes a chain of
/// [`Bound`](NodeKind::Bound) nodes. `peel` decides which types a bound looks at. The candidates
/// of a bound are the path of its bounded type, then the paths `peel` returns for it, then the
/// paths `peel` returns for each of those, and so on. [`peel_generic_args`] gives the path types
/// inside the generic arguments, at any depth: `Vec<Box<Stmt<S>>>`, then `Box<Stmt<S>>`, then
/// `Stmt<S>` and `S`.
///
/// A candidate reaches an impl node when its path equals the node's self type as a [`PathKey`],
/// the bound's trait equals the node's trait, and the two headers match: the generic parameters
/// of one side can be given arguments that make its self type and trait the other side's. So
/// `Stmt<S>: Parse<A>` reaches `impl<T, B> Parse<B> for Stmt<T>`, and `A: Tr<V>` reaches both
/// `impl<T> Tr<Vec<T>> for A` and `impl<U> Tr<Option<U>> for A`. A bare `Self` below the bounded
/// type (`Box<Self>: Tr`) stands for the impl's own self type here. A candidate that reaches an
/// impl node is still peeled: `Wrap<Stmt>: Tr` can reach both `Wrap` and `Stmt`.
///
/// When some candidates reach, there is a bound node for the bounded type, and one for each
/// candidate on the way down to each candidate that reaches. All of them have the bound's trait.
/// The edges go from the impl node to the bounded type's bound node, from each bound node to the
/// bound nodes of the parts `peel` returned for it on such a way, and from each candidate that
/// reaches to every impl node it reaches.
///
/// Then a bound node is trimmed, since an edge to an impl node says the same, when all of these
/// hold:
/// - it reaches exactly one impl node;
/// - its `ty` and `trait_path` are that impl node's, token for token;
/// - no part peeled below it reaches anything, so that its only edge is the one to the impl node.
///
/// Each edge into a trimmed node goes to the impl node instead. The rule looks at all the edges of
/// the node, from every bound of the impl that makes it. So, with `impl Tr for Stmt`:
/// - `impl Tr for Expr where Stmt: Tr` has an edge to the impl node `Stmt: Tr`, and no bound node;
/// - `impl Tr for Expr where Box<Stmt>: Tr` has an edge to the bound node `Box<Stmt>: Tr`, and
///   that node has an edge to the impl node `Stmt: Tr`: only the part `Stmt: Tr` is trimmed;
/// - `Stmt: Tr<Out = u8>` is kept: the impl's trait has no `Out = u8`.
///
/// A bound spelled otherwise than the impl's self type and trait is kept too, even when the two
/// mean the same: `Stmt<S>: Parse<A>` toward `impl<S2, A2> Parse<A2> for Stmt<S2>`, `List<u8>: Tr`
/// toward `impl<T> Tr for List<T>`, and a part `Self` (`Self` is not the impl's type as written).
/// So is `A: Tr<V>`, which reaches both `impl<T> Tr<Vec<T>> for A` and
/// `impl<U> Tr<Option<U>> for A`, with an edge to each, and `Wrap<Stmt>: Tr` toward
/// `impl Tr for Wrap<Stmt>` when it also reaches `impl Tr for Stmt` through its part `Stmt`. An
/// impl with a bound spelled as its own self type and trait
/// (`impl<T> Tr for List<T> where List<T>: Tr`) gets an edge to itself.
///
/// ```text
/// impl<S, A> Parse<A> for Expr<S> where Vec<Box<Stmt<S>>>: Parse<A>
/// impl<S, A> Parse<A> for Stmt<S>
///
/// Expr<S>: Parse<A>  (impl)
///   -> Vec<Box<Stmt<S>>>: Parse<A>  (bound)
///   -> Box<Stmt<S>>: Parse<A>  (bound)
///   -> Stmt<S>: Parse<A>  (impl, from `impl<S, A> Parse<A> for Stmt<S>`)
/// ```
///
/// The part `Stmt<S>: Parse<A>` has the self type and trait of the impl it reaches, so it is
/// trimmed. Were that impl `impl<S2, A2> Parse<A2> for Stmt<S2>`, the part would be kept, as a
/// bound node between `Box<Stmt<S>>: Parse<A>` and the impl node.
///
/// Within one impl, one obligation (the same `ty` and `trait_path`) is at most one bound node, and
/// an edge is never made twice. Bound nodes of different impls are never shared. The impl nodes
/// come first, in item order, then the bound nodes that are kept, in the order they are made. A
/// bound node or an edge is made whether or not it is on a cycle.
///
/// Every other bound is a premise: it goes in the where clause of the impl node's `generics`.
/// Types are matched by their full path, so `crate::other::Stmt` does not reach a node for `Stmt`.
/// These reach no node, whatever they name:
/// - `Self` as the whole bounded type (`Self: Tr`), a type parameter of the impl, and a projection
///   (`Self::Out`, `T::Out`). They are still peeled;
/// - a bound under a `for<..>` binder, on the predicate or on the bound;
/// - a bound on a type that is not a path (`(A, Stmt): Tr`, `&Stmt: Tr`);
/// - a `?Trait` bound.
///
/// Bounds in one predicate are taken one by one: in `B: Tr + Clone`, `B: Tr` may become a bound
/// node and `B: Clone` a premise.
///
/// `peel` gets each candidate's path as the bound spells it (`Self` included).
/// Within one impl, it is called at most once per path (compared by tokens). Within one bound, each
/// path is looked at once, so a `peel` that comes back to a path it gave before still ends. A path
/// with no segments is left out. `peel` should return parts of its input: one that keeps returning
/// new, larger paths makes `analyze_items` run forever.
///
/// Paths are compared as written, and the nodes hold them as written: no prefix is trimmed. So
/// `self::Stmt` does not reach a node for `Stmt`, and listing `self::Tr` does not list `Tr`. Spell
/// each type and trait one way in `items` and `traits`.
pub fn analyze_items<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    traits: &HashSet<PathKey>,
    mut peel: impl FnMut(&Path) -> Vec<Path>,
) -> Graph {
    let impls: Vec<NodeImpl> = items
        .into_iter()
        .filter_map(|item| match item {
            Item::Impl(im) => NodeImpl::of(im, traits),
            _ => None,
        })
        .collect();
    let mut index: HashMap<(&PathKey, &PathKey), Vec<(usize, &NodeImpl)>> = HashMap::new();
    for (i, im) in impls.iter().enumerate() {
        index
            .entry((&im.ty, &im.trait_path))
            .or_default()
            .push((i, im));
    }

    // First every bound node and edge, before any is trimmed: each impl's premises, the bound
    // nodes in the order they are made (with the position of the impl they are on), and the edges,
    // each once.
    let mut premises: Vec<Vec<WherePredicate>> = Vec::with_capacity(impls.len());
    let mut bounds: Vec<(usize, Path, Path)> = Vec::new();
    let mut edges: Vec<(End, End)> = Vec::new();
    let mut seen = HashSet::new();
    for (i, im) in impls.iter().enumerate() {
        let mut source = Source::of(im, &mut peel);
        // This impl's bound nodes, by the tokens of their `ty` and `trait_path`.
        let mut bound_ixs = HashMap::new();
        let mut own: Vec<WherePredicate> = Vec::new();
        for pred in crate::names::where_predicates(&im.generics) {
            let pt = match pred {
                WherePredicate::Type(pt) if pt.lifetimes.is_none() => pt,
                _ => {
                    own.push(pred.clone());
                    continue;
                }
            };
            let mut premise_bounds = Punctuated::new();
            for bound in &pt.bounds {
                let Some((trait_path, parts)) = source.parts(&pt.bounded_ty, bound, traits, &index)
                else {
                    premise_bounds.push(bound.clone());
                    continue;
                };
                let trait_key = trait_path.to_token_stream().to_string();
                let part_ixs: Vec<End> = parts
                    .iter()
                    .map(|part| {
                        let key = (part.ty.to_token_stream().to_string(), trait_key.clone());
                        *bound_ixs.entry(key).or_insert_with(|| {
                            bounds.push((i, part.ty.clone(), trait_path.clone()));
                            End::Bound(bounds.len() - 1)
                        })
                    })
                    .collect();
                let mut pairs = vec![(End::Impl(i), part_ixs[0])];
                for (part, &ix) in parts.iter().zip(&part_ixs) {
                    pairs.extend(part.inside.iter().map(|&p| (ix, part_ixs[p])));
                    pairs.extend(part.reaches.iter().map(|&to| (ix, End::Impl(to))));
                }
                edges.extend(pairs.into_iter().filter(|&pair| seen.insert(pair)));
            }
            if !premise_bounds.is_empty() {
                own.push(WherePredicate::Type(PredicateType {
                    bounds: premise_bounds,
                    ..pt.clone()
                }));
            }
        }
        premises.push(own);
    }

    // The impl node each trimmed bound node gives its place to: the one node it has an edge to,
    // when that is an impl node with its `ty` and `trait_path`, token for token.
    let mut out: Vec<Vec<End>> = vec![Vec::new(); bounds.len()];
    for &(from, to) in &edges {
        if let End::Bound(b) = from {
            out[b].push(to);
        }
    }
    let trimmed: Vec<Option<usize>> = bounds
        .iter()
        .zip(&out)
        .map(|((_, ty, trait_path), out)| match out[..] {
            [End::Impl(t)]
                if same_tokens(ty, impls[t].ty.as_ref())
                    && same_tokens(trait_path, impls[t].trait_path.as_ref()) =>
            {
                Some(t)
            }
            _ => None,
        })
        .collect();

    let mut graph = Graph::default();
    graph.scope_mut(|mut ctx| {
        // One impl node per impl, in item order, then the bound nodes that are left.
        let impl_ixs: Vec<_> = impls
            .iter()
            .zip(premises)
            .map(|(im, premises)| {
                let mut generics = Generics {
                    where_clause: None,
                    ..im.generics.clone()
                };
                if !premises.is_empty() {
                    generics.make_where_clause().predicates.extend(premises);
                }
                ctx.insert_node(ObligationNode {
                    kind: NodeKind::Impl,
                    generics,
                    ty: im.ty.as_ref().clone(),
                    trait_path: im.trait_path.as_ref().clone(),
                })
                .expect("insertion into a VecGraph cannot fail")
            })
            .collect();
        let bound_ixs: Vec<_> = bounds
            .into_iter()
            .zip(&trimmed)
            .map(|((i, ty, trait_path), trimmed)| {
                trimmed.is_none().then(|| {
                    ctx.insert_node(ObligationNode {
                        kind: NodeKind::Bound,
                        generics: Generics {
                            where_clause: None,
                            ..impls[i].generics.clone()
                        },
                        ty,
                        trait_path,
                    })
                    .expect("insertion into a VecGraph cannot fail")
                })
            })
            .collect();
        let node = |end: End| match end {
            End::Impl(i) => impl_ixs[i],
            End::Bound(b) => match trimmed[b] {
                Some(t) => impl_ixs[t],
                None => bound_ixs[b].expect("a bound node that is not trimmed is made"),
            },
        };

        let mut made = HashSet::new();
        for (from, to) in edges {
            // A trimmed node's one edge, to the impl node that takes its place.
            if matches!(from, End::Bound(b) if trimmed[b].is_some()) {
                continue;
            }
            let ends = [node(from), node(to)];
            if made.insert(ends) {
                ctx.insert_edge((), ends).expect("both endpoints are nodes");
            }
        }
    });
    graph
}

/// An end of an edge of [`analyze_items`], before bound nodes are trimmed: an impl, or a bound
/// node, by position.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum End {
    Impl(usize),
    Bound(usize),
}

/// Whether `a` and `b` are the same tokens.
fn same_tokens(a: &Path, b: &Path) -> bool {
    a.to_token_stream().to_string() == b.to_token_stream().to_string()
}

/// The path types nearest inside the generic arguments of `ty`: one level of peeling, for
/// [`analyze_items`].
///
/// The arguments of every segment are searched, through references, pointers, slices, arrays,
/// tuples, parentheses, qualified paths, trait objects, function types and associated-type
/// constraints. A path type that is found is not searched further: its own arguments are the next
/// level. A qualified path (`<T as Tr>::Out`) is no path type here, but its parts are searched.
///
/// | `ty`                         | `peel_generic_args(ty)` |
/// |------------------------------|-------------------------|
/// | `Vec<Box<Stmt>>`             | `Box<Stmt>`             |
/// | `Box<Stmt>`                  | `Stmt`                  |
/// | `HashMap<K, (A, &B)>`        | `K`, `A`, `B`           |
/// | `Wrap<[Stmt; 3]>`            | `Stmt`                  |
/// | `Stmt`                       | nothing                 |
///
/// Peeling with it again and again gives every path type inside a type, at any depth.
pub fn peel_generic_args(ty: &Path) -> Vec<Path> {
    let mut found = NearestPaths(Vec::new());
    for segment in &ty.segments {
        found.visit_path_arguments(&segment.arguments);
    }
    found.0
}

/// The header of an impl of a listed trait.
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
        let generics = im.generics.clone();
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

/// The trait path and self-type path of a positive trait impl for a path type.
pub(crate) fn node_header(im: &ItemImpl) -> Option<(Path, Path)> {
    let (None, trait_path, _) = im.trait_.as_ref()? else {
        return None;
    };
    let Type::Path(TypePath { qself: None, path }) = strip_parens(&im.self_ty) else {
        return None;
    };
    Some((trait_path.clone(), path.clone()))
}

/// The impl a bound is on, with the `peel` of [`analyze_items`] and what it returned in this impl.
struct Source<'a> {
    im: &'a NodeImpl,
    params: Params,
    type_params: HashSet<Ident>,
    peel: &'a mut dyn FnMut(&Path) -> Vec<Path>,
    /// What `peel` returned for each path, by its tokens: it is called once per path.
    peeled: HashMap<String, Vec<Path>>,
}

/// A part of a bound that becomes a bound node, unless it is trimmed: the bounded type, or a path
/// below it.
struct Part<N> {
    /// The part as the bound spells it.
    ty: Path,
    /// The positions, among the parts, of the parts `peel` returned for this one.
    inside: Vec<usize>,
    /// The impl nodes this part reaches.
    reaches: Vec<N>,
}

impl<'a> Source<'a> {
    fn of(im: &'a NodeImpl, peel: &'a mut dyn FnMut(&Path) -> Vec<Path>) -> Self {
        Source {
            im,
            params: Params::of_params(&im.generics.params),
            type_params: crate::names::type_param_idents(&im.generics),
            peel,
            peeled: HashMap::new(),
        }
    }

    /// The trait of `bounded: bound`, and its parts that become bound nodes (some are trimmed
    /// later), outermost first: the bounded type, and each candidate on the way down to each
    /// candidate that reaches an impl node. `None` when no candidate reaches one: the bound is a
    /// premise.
    fn parts<N: Copy>(
        &mut self,
        bounded: &Type,
        bound: &TypeParamBound,
        traits: &HashSet<PathKey>,
        index: &HashMap<(&PathKey, &PathKey), Vec<(N, &NodeImpl)>>,
    ) -> Option<(Path, Vec<Part<N>>)> {
        let TypeParamBound::Trait(TraitBound {
            lifetimes: None,
            modifier: TraitBoundModifier::None,
            path: trait_path,
            ..
        }) = bound
        else {
            return None;
        };
        if !traits.contains(PathKey::from_ref(trait_path)) {
            return None;
        }
        let Type::Path(TypePath {
            qself: None,
            path: root,
        }) = strip_parens(bounded)
        else {
            return None;
        };

        // Each candidate once, depth first from the bounded type, with the keys of those `peel`
        // returned for it.
        let mut ids: HashMap<String, usize> = HashMap::new();
        let mut found: Vec<(Path, Vec<String>)> = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(path) = stack.pop() {
            let key = path.to_token_stream().to_string();
            if ids.contains_key(&key) {
                continue;
            }
            ids.insert(key.clone(), found.len());
            let peel = &mut *self.peel;
            let inside = self.peeled.entry(key).or_insert_with(|| {
                let mut inside = peel(&path);
                inside.retain(|p| !p.segments.is_empty());
                inside
            });
            let keys = inside
                .iter()
                .map(|p| p.to_token_stream().to_string())
                .collect();
            stack.extend(inside.iter().rev().cloned());
            found.push((path, keys));
        }
        // Every key returned was put on the stack, so it has an id.
        let inside: Vec<Vec<usize>> = found
            .iter()
            .map(|(_, keys)| keys.iter().map(|k| ids[k]).collect())
            .collect();
        let reaches: Vec<Vec<N>> = found
            .iter()
            .enumerate()
            .map(|(i, (path, _))| self.reached(path, i == 0, trait_path, index))
            .collect();

        // Keep the candidates that reach, and those on the way down to them.
        let mut kept: Vec<bool> = reaches.iter().map(|r| !r.is_empty()).collect();
        let mut around: Vec<Vec<usize>> = vec![Vec::new(); found.len()];
        for (i, inner) in inside.iter().enumerate() {
            for &j in inner {
                around[j].push(i);
            }
        }
        let mut work: Vec<usize> = (0..found.len()).filter(|&i| kept[i]).collect();
        while let Some(j) = work.pop() {
            for &i in &around[j] {
                if !kept[i] {
                    kept[i] = true;
                    work.push(i);
                }
            }
        }
        if !kept[0] {
            return None;
        }

        let mut position = vec![None; found.len()];
        for (count, i) in (0..found.len()).filter(|&i| kept[i]).enumerate() {
            position[i] = Some(count);
        }
        let parts = found
            .into_iter()
            .zip(inside)
            .zip(reaches)
            .enumerate()
            .filter(|(i, _)| kept[*i])
            .map(|(_, (((ty, _), inside), reaches))| Part {
                ty,
                inside: inside.iter().filter_map(|&j| position[j]).collect(),
                reaches,
            })
            .collect();
        Some((trait_path.clone(), parts))
    }

    /// The impl nodes the candidate `path` of a bound with trait `trait_path` reaches. `whole`
    /// says it is the bounded type itself.
    fn reached<N: Copy>(
        &self,
        path: &Path,
        whole: bool,
        trait_path: &Path,
        index: &HashMap<(&PathKey, &PathKey), Vec<(N, &NodeImpl)>>,
    ) -> Vec<N> {
        let Some(ty) = self.stands_for(path, whole) else {
            return Vec::new();
        };
        let key = (PathKey::from_ref(ty), PathKey::from_ref(trait_path));
        index
            .get(&key)
            .into_iter()
            .flatten()
            .filter(|(_, target)| header_matches(target, ty, trait_path, &self.params))
            .map(|&(ix, _)| ix)
            .collect()
    }

    /// The type that the candidate `path` stands for, to match it against the impl nodes. A bare
    /// `Self` below the bounded type stands for the impl's self type. `None` when it reaches no
    /// node: `Self` as the whole bounded type (`whole`), a type parameter of the impl, or a
    /// projection (`Self::Out`, `T::Out`).
    fn stands_for<'p>(&'p self, path: &'p Path, whole: bool) -> Option<&'p Path> {
        if path.leading_colon.is_some() {
            return Some(path);
        }
        let first = path.segments.first()?;
        if first.ident == "Self" {
            let bare = path.segments.len() == 1 && first.arguments.is_none();
            return (bare && !whole).then(|| self.im.ty.as_ref());
        }
        if self.type_params.contains(&first.ident) {
            return None;
        }
        Some(path)
    }
}

/// Whether `target`'s header and the obligation `ty: trait_path`, in the terms of the impl with
/// parameters `source`, match: the generic parameters of one side can be given arguments that make
/// it the other. The paths are known to be equal as [`PathKey`]s, so only their arguments are
/// matched, segment by segment. Associated-type constraints (`Out = u8`) select no impl, and are
/// left out.
fn header_matches(target: &NodeImpl, ty: &Path, trait_path: &Path, source: &Params) -> bool {
    let vars = Params::of_params(&target.generics.params);
    let trait_path = without_constraints(trait_path);
    let header = [target.ty.as_ref(), target.trait_path.as_ref()];
    let bound = [ty, &trait_path];
    instance(&vars, source, header, bound) || instance(source, &vars, bound, header)
}

/// Whether `pattern`, with the parameters `vars` as variables, can be made `target`, in the terms of
/// the impl with parameters `receiver`. Each pattern path and its target are equal as
/// [`PathKey`]s.
fn instance(vars: &Params, receiver: &Params, pattern: [&Path; 2], target: [&Path; 2]) -> bool {
    let mut m = Matcher::new(vars, receiver, Reading::Premises);
    pattern.iter().zip(&target).all(|(p, t)| {
        p.segments
            .iter()
            .zip(&t.segments)
            .all(|(p, t)| m.args(&p.arguments, &t.arguments))
    })
}

/// `path` without its associated-item constraints: `Tr<A, Out = u8>` is `Tr<A>`.
fn without_constraints(path: &Path) -> Path {
    let mut path = path.clone();
    for segment in &mut path.segments {
        if let PathArguments::AngleBracketed(args) = &mut segment.arguments {
            args.args = std::mem::take(&mut args.args)
                .into_iter()
                .filter(|a| {
                    matches!(
                        a,
                        GenericArgument::Lifetime(_)
                            | GenericArgument::Type(_)
                            | GenericArgument::Const(_)
                    )
                })
                .collect();
            if args.args.is_empty() {
                segment.arguments = PathArguments::None;
            }
        }
    }
    path
}

/// The path types (no qself) it visits, without going into one it found: [`peel_generic_args`].
struct NearestPaths(Vec<Path>);

impl<'ast> Visit<'ast> for NearestPaths {
    fn visit_type_path(&mut self, tp: &'ast TypePath) {
        if tp.qself.is_none() && !tp.path.segments.is_empty() {
            self.0.push(tp.path.clone());
        } else {
            syn::visit::visit_type_path(self, tp);
        }
    }
}
