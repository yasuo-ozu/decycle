//! [`analyze_items`]: the obligation graph of impls a caller hands over, matched by full path.

use crate::names::strip_parens;
use crate::written::written;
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
    BoundLifetimes, Expr, GenericArgument, GenericParam, Generics, Item, ItemImpl, Lifetime,
    LifetimeParam, ParenthesizedGenericArguments, Path, PathArguments, PredicateType, Token,
    TraitBound, TraitBoundModifier, Type, TypeBareFn, TypeParamBound, TypePath, TypeReference,
    WherePredicate,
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

/// The path as written, arguments too: `crate::m::Tr<A>`.
impl fmt::Display for PathKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&written(&self.0))
    }
}

impl fmt::Debug for PathKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PathKey({self})")
    }
}

/// One node of the graph [`analyze_items`] or [`analyze_announced`](super::analyze_announced)
/// returns: an impl of a listed trait, or an obligation that a where bound of such an impl asks
/// for.
///
/// A node with `in_module = true` is one impl of the module. Its `generics`, `ty` and `trait_path`
/// are the impl's header as written: `impl<S, A: Copy> Parse<A> for crate::ast::Expr<S>`. Its `ty`
/// is always a path type. The where clause of its `generics` holds the impl's premises.
///
/// A node with `in_module = false` is one obligation, `ty: trait_path`: a whole bound as written
/// (`Vec<Box<Stmt<S>>>: Parse<A>`, `[Box<Value<S>>; 2]: Parse<A>`), or a part peeled from one with
/// the bound's trait (`Stmt<S>: Parse<A>`). Its `ty` can be any type, as the bound spells it. Its
/// `generics` are those of the impl the bound is on, and its `binder` is
/// the bound's `for<..>`, so the names in it can be read (`'r` in `for<'r> Sub<'r>: Tr<A>`). An
/// obligation with no binder, the `ty` and `trait_path` of the one `in_module = true` node it leads
/// to, and no other edge, is no node: [`analyze_items`] trims it, and the edge goes to that
/// `in_module = true` node.
///
/// An `in_module = false` node that is left can still have exactly the header of an
/// `in_module = true` node. One spelled as the type and trait of an `in_module = true` node, with
/// no binder, is trimmed when it leads to that node alone, but one that also leads on, through a
/// part peeled from it, is kept. Its generics are those of the impl the bound is on, so when those
/// are the target impl's too (here both have none), its generic parameters, `ty` and `trait_path`
/// are all the target node's:
///
/// ```text
/// impl Tr for Wrap<Stmt> {}
/// impl Tr for Stmt {}
/// impl Tr for Expr where Wrap<Stmt>: Tr {}
///
/// 0: in_module = true   Wrap<Stmt>: Tr
/// 1: in_module = true   Stmt: Tr
/// 2: in_module = true   Expr: Tr
/// 3: in_module = false  Wrap<Stmt>: Tr   (kept: reaches 0, and 1 through its part `Stmt: Tr`)
/// edges: 2 -> 3, 3 -> 0, 3 -> 1
/// ```
///
/// Nodes 0 and 3 are both `impl Tr for Wrap<Stmt>`. So only `in_module` says which nodes are impls.
/// `process_module_with_graph` finds the impl of each `in_module = true` node by its header, so it
/// picks those nodes by `in_module`: were node 3 taken as an impl, the impl `Wrap<Stmt>: Tr` would
/// get node 3's edges as its where clause, or the graph would have two `in_module = true` nodes
/// with one header.
#[derive(Clone)]
pub struct ObligationNode {
    /// `true`: the node is an impl in the module. `false`: the node is an obligation that a where
    /// bound of such an impl asks for. The header alone does not tell the two apart (see above).
    pub in_module: bool,
    /// The generic parameters, inline bounds kept. With `in_module = true`, the impl's own
    /// (`<S, A: Copy>`); with `in_module = false`, those of the impl that the bound is on.
    ///
    /// With `in_module = true`, the where clause holds the impl's premises: the where predicates
    /// that are not part of the cycle, that is every bound that reaches no `in_module = true` node.
    /// A predicate with both kinds of bound keeps only the others: in `B: Tr + Clone`, where
    /// `B: Tr` reaches one, the premise is `B: Clone`. The where clause is `None` when there are no
    /// premises. With `in_module = false`, the where clause is `None` in a graph of
    /// [`analyze_items`]. In one of [`analyze_announced`](super::analyze_announced), it holds the
    /// leaves that the obligation's resolution needs (`Stmt: Clone` for `Wrap<Stmt>: Tr` through
    /// `impl<T: Clone> Tr for Wrap<T>`): it is empty when there are none, and `None` when they are
    /// not known.
    pub generics: Generics,
    /// The self type, arguments kept. With `in_module = true`, the impl's, as written
    /// (`crate::ast::Expr<S>`): always a path type, with no `<X as T>`. With `in_module = false`,
    /// the bounded type as the bound spells it, whatever kind of type it is (`Vec<Box<Stmt<S>>>`,
    /// `[Box<Value<S>>; 2]`, `(Stmt<S>, Leaf)`, `<X as T>::Y`), or a part that `peel` returned
    /// below it (`Stmt<S>`). A `Self` in it is the impl's self type, written in its place
    /// (`Box<List>` for `Box<Self>` in `impl Tr for List`), unless that type leaves a lifetime out
    /// (`Sub<'_>`, `Leaf<&u8>`): then it stays `Self` (`Box<Self>`), since a where clause cannot
    /// have `'_` or a bare `&`.
    pub ty: Type,
    /// The trait, arguments kept. With `in_module = true`, the impl's, as written (`Parse<A>`).
    /// With `in_module = false`, the bound's, as written, associated-type constraints too
    /// (`Parse<A, Out = u8>`).
    pub trait_path: Path,
    /// With `in_module = false`, the `for<..>` of the bound the node comes from, written on the
    /// predicate (`for<'r> Sub<'r>: Tr<A>`) or on the bound (`Leaf: for<'r> Tr<&'r u8>`), or `None`
    /// when the bound has none. Each part peeled from the bound has it too. Its lifetimes are
    /// declared nowhere else, so `process_module_with_graph` writes it back, on the predicate:
    /// `for<'r> Sub<'r>: Tr<A>`. With `in_module = true`, always `None`: the impl's own lifetimes
    /// are in its `generics`.
    pub binder: Option<BoundLifetimes>,
}

impl fmt::Debug for ObligationNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let where_clause = &self.generics.where_clause;
        f.debug_struct("ObligationNode")
            .field("in_module", &self.in_module)
            .field("generics", &written(&self.generics))
            .field("where_clause", &written(where_clause))
            .field("ty", &written(&self.ty))
            .field("trait_path", &written(&self.trait_path))
            .field("binder", &written(&self.binder))
            .finish()
    }
}

/// The graph [`analyze_items`] and [`analyze_announced`](super::analyze_announced) return:
/// [`ObligationNode`]s, and edges with no data. An edge `a -> b` says that `a` needs `b`.
pub type Graph = VecGraph<ObligationNode, ()>;

/// The obligation graph of `items` for the traits in `traits`, with bounded types peeled by `peel`.
///
/// # `in_module = true` nodes
///
/// Each impl of a listed trait for a path type is one node with `in_module = true`, in item order.
/// A trait is listed when its path, as written, equals an entry of `traits` as a [`PathKey`]. An
/// impl for a type that is not a path (`&T`, `(A, B)`, `<X as T>::Y`), an impl for one of its own
/// type parameters (`impl<T> Tr for T`), and a negative impl (`impl !Tr for A`) are no nodes. So
/// the `ty` of an `in_module = true` node is always a path type.
///
/// # Bounds
///
/// Each bound of a where predicate is looked at on its own: `B: Tr + Clone` is `B: Tr` and
/// `B: Clone`. Its candidates are the bounded type, then the types `peel` returns for it, then the
/// types `peel` returns for those, and so on. A candidate reaches an `in_module = true` node when
/// it is a path type, its path and the bound's trait are the node's type and trait as [`PathKey`]s,
/// and the two unify: one substitution of the generic parameters of both impls, renamed apart
/// first, makes the candidate and the bound's trait the node's self type and trait. So
/// `Stmt<S>: Parse<A>` reaches `impl<T, B> Parse<B> for Stmt<T>`, `A: Tr<V>` reaches both
/// `impl<T> Tr<Vec<T>> for A` and `impl<U> Tr<Option<U>> for A`, and `Stmt<S, u8>: Tr<A>` reaches
/// `impl<T, B> Tr<Vec<B>> for Stmt<u16, T>` (`S = u16`, `T = u8`, `A = Vec<B>`), though neither
/// side alone can be made the other. Type, const and lifetime parameters are variables, with an
/// occurs check: `Pair<U, Vec<U>>` does not reach `impl<T> Tr for Pair<T, T>`. `'_` and an elided
/// lifetime unify with any lifetime, and other lifetimes only with themselves. References,
/// pointers, slices, arrays and tuples are taken apart. Any other type (`_`, `impl Trait`,
/// `dyn Trait`, a function type, a qualified path, a projection like `T::Out`) unifies only with a
/// type spelled alike that names no parameter, and a macro with nothing. When the two traits have
/// another number of type and const arguments, only the first ones, which both have, are compared:
/// a trait can have defaults only for its last parameters, so `Stmt: Tr` reaches
/// `impl Tr<u8> for Stmt` (`trait Tr<A = u8>`). The graph cannot see the default, so
/// `Expr: Tr<u16>` reaches `impl Tr for Expr` too. A candidate that reaches is still peeled:
/// `Wrap<Stmt>: Tr` can reach both `Wrap` and `Stmt`.
///
/// `Self` in a bound is the impl's self type, wherever it is: in the bounded type, as a whole
/// (`Self: TrB`) or inside it (`Box<Self>`, `Wrap<Self>`), and in the trait's arguments
/// (`Stmt: Tr<Self>`). The bound is read, and its nodes kept, with that type in its place: in
/// `impl Tr<Stmt> for Expr`, `Stmt: Tr<Self>` is `Stmt: Tr<Expr>`, and `Self: TrB` is `Expr: TrB`,
/// which reaches `impl TrB for Expr`. A `Self` in a target's trait arguments is that target's self
/// type: `impl Tr<Self> for Stmt` is `Stmt: Tr<Stmt>`. The `Self` of a projection (`Self::Out`) is
/// left as written, so `Self::Out: Tr` reaches nothing, and in the trait's arguments it is this
/// impl's projection, matched against a target's only by a parameter of the target.
///
/// A self type that leaves a lifetime out (`impl Tr for Sub<'_>`, `impl Tr for Leaf<&u8>`) cannot
/// be written in a where clause, where `'_` and a bare `&` are not allowed. Then `Self` is read as
/// that type with each such lifetime named, `'__decycle_self_0`, `'__decycle_self_1`, and so on
/// (`Sub<'__decycle_self_0>`), a lifetime parameter of the impl when matching, and `peel` gets it
/// so. The nodes keep `Self` where the bound has it: `Box<Self>: Tr`, and its part `Self: Tr`. Such
/// a node is never trimmed, since the edge in its place would write the header's `Sub<'_>`.
///
/// A bound that reaches nothing is a premise: it goes in the where clause of the impl's node. These
/// never reach anything: a `?Trait` bound, and a bound under two `for<..>` (see below). These
/// candidates reach nothing, but are still peeled: a type that is not a path
/// (`[Box<Value<S>>; 2]`, `(Stmt<S>, Leaf)`, `&Stmt`), a qualified path (`<X as T>::Y`), a type
/// parameter of the impl, and a projection (`T::Out`, `Self::Out`).
/// So `[Box<Value<S>>; 2]: Parse<A>` reaches `impl<S, A> Parse<A> for Value<S>` through its part
/// `Box<Value<S>>`, and `(Leaf, u8): Tr` is a premise unless `Leaf` or `u8` reaches a node.
///
/// A bound can be under one `for<..>`, on the predicate (`for<'r> Sub<'r>: Tr<A>`) or on the bound
/// (`Leaf: for<'r> Tr<&'r u8>`). It is looked at as any other, its lifetimes read as fixed names:
/// `for<'r> Sub<'r>: Tr<A>` reaches `impl<'r, A> Tr<A> for Sub<'r>`, but not
/// `impl<A> Tr<A> for Sub<'static>`. A bound with a `for<..>` on both (`E0316` in rustc) is a
/// premise.
///
/// # `in_module = false` nodes and edges
///
/// A bound that reaches has a node with `in_module = false`, and so does each candidate on the way
/// down to one that reaches. The edges go from the impl's node to the bound's node, from each
/// `in_module = false` node to its parts on that way (never back up it: see `peel` below), and from
/// each candidate that reaches to every `in_module = true` node it reaches:
///
/// ```text
/// impl<S, A> Parse<A> for Expr<S> where Vec<Box<Stmt<S>>>: Parse<A>
/// impl<S, A> Parse<A> for Stmt<S>
///
/// Expr<S>: Parse<A>  (in_module = true)
///   -> Vec<Box<Stmt<S>>>: Parse<A>  (in_module = false)
///   -> Box<Stmt<S>>: Parse<A>  (in_module = false)
///   -> Stmt<S>: Parse<A>  (in_module = true)
/// ```
///
/// The type of an `in_module = false` node need not be a path: `[Box<Value<S>>; 2]: Parse<A>` is a
/// node, with an edge to its part `Box<Value<S>>: Parse<A>`.
///
/// An `in_module = false` node whose only edge goes to an `in_module = true` node with the same
/// `ty` and `trait_path`, token for token, is trimmed: the edges into it go to that node. Above,
/// the part `Stmt<S>: Parse<A>` is trimmed; toward `impl<S2, A2> Parse<A2> for Stmt<S2>` it would
/// be kept. An `in_module = false` node is kept too when it is spelled otherwise (`List<u8>` toward
/// `List<T>`, `Tr<Out = u8>`), when it reaches two `in_module = true` nodes, and when a part of it
/// reaches an `in_module = true` node too. A bound spelled as its own impl's header
/// (`impl<T> Tr for List<T> where List<T>: Tr`, or `Self: Tr`) gives an edge from the impl's node
/// to itself.
///
/// Each `in_module = false` node of a bound under `for<..>`, its parts too, holds the `for<..>` in
/// [`binder`](ObligationNode::binder), and is never trimmed. Trimmed, it would be written back
/// without the binder, its lifetimes undeclared (`E0261`):
///
/// ```text
/// impl<A> Tr<A> for List where for<'r> Sub<'r>: Tr<A>
/// impl<'r, A> Tr<A> for Sub<'r> where List: Tr<A>
///
/// List: Tr<A>  (in_module = true)
///   -> for<'r> Sub<'r>: Tr<A>  (in_module = false)
///   -> Sub<'r>: Tr<A>  (in_module = true)
///   -> List: Tr<A>  (in_module = true)
/// ```
///
/// Within one impl, one obligation (`binder`, `ty` and `trait_path`) is one `in_module = false`
/// node, and each edge is made once. So `for<'r> Leaf: Tr` and `Leaf: for<'r> Tr` are one node,
/// and `Leaf: Tr` is another. Different impls never share an `in_module = false` node. The
/// `in_module = false` nodes come after the `in_module = true` nodes, in the order they are made.
/// Nodes and edges are made whether or not they are on a cycle.
///
/// # `peel`
///
/// `peel` gets each candidate's type as the bound spells it, `Self` read as the impl's type (with
/// the lifetimes it leaves out named, see above), `[Box<Value<S>>; 2]` and `<X as T>::Y` included,
/// at most once per type within one impl.
/// [`peel_generic_args`] gives the path types in the generic arguments, one level at a time:
/// `Vec<Box<Stmt<S>>>` gives `Box<Stmt<S>>`, which gives `Stmt<S>`, which gives `S`. For a type
/// that is not a path, it gives the path types in the type itself: `[Box<Value<S>>; 2]` gives
/// `Box<Value<S>>`, and `<Wrap<Stmt> as Proj>::Y` gives `Wrap<Stmt>`. A closure can give other
/// types: one that knows that `<Wrap<Stmt> as Proj>::Y` is `Stmt` can give `Stmt`. A path type with
/// no segments is skipped. A type `peel` gives again within one bound is the candidate it already
/// is: it is not peeled again, and it gets an edge from each candidate that gives it, except from
/// itself and from a candidate below it on the way down from the bounded type. Such an edge would
/// only close a loop among the bound's parts, which says nothing about a proof, so it is dropped: a
/// `peel` that gives its input back, or goes round in a circle, ends, and makes no loop of its own.
/// One that keeps giving larger types never ends.
///
/// Paths are compared as written: no prefix is trimmed. So `self::Stmt` does not reach a node for
/// `Stmt`, and listing `self::Tr` does not list `Tr`.
pub fn analyze_items<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    traits: &HashSet<PathKey>,
    mut peel: impl FnMut(&Type) -> Vec<Type>,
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

    // First every `in_module = false` node and edge, before any is trimmed: each impl's premises,
    // the `in_module = false` nodes in the order they are made (with the position of the impl they
    // are on), and the edges, each once.
    let mut premises: Vec<Vec<WherePredicate>> = Vec::with_capacity(impls.len());
    let mut bounds: Vec<(usize, Option<BoundLifetimes>, Type, Path)> = Vec::new();
    let mut edges: Vec<(End, End)> = Vec::new();
    let mut seen = HashSet::new();
    for (i, im) in impls.iter().enumerate() {
        let mut source = Source::of(im, &mut peel);
        // This impl's `in_module = false` nodes, by the tokens of their `binder`, `ty` and
        // `trait_path`.
        let mut bound_ixs = HashMap::new();
        let mut own: Vec<WherePredicate> = Vec::new();
        for pred in crate::names::where_predicates(&im.generics) {
            let WherePredicate::Type(pt) = pred else {
                own.push(pred.clone());
                continue;
            };
            let mut premise_bounds = Punctuated::new();
            for bound in &pt.bounds {
                let Some((binder, trait_path, parts)) = source.parts(pt, bound, traits, &index)
                else {
                    premise_bounds.push(bound.clone());
                    continue;
                };
                let binder_key = binder.to_token_stream().to_string();
                let trait_key = trait_path.to_token_stream().to_string();
                let part_ixs: Vec<End> = parts
                    .iter()
                    .map(|part| {
                        let ty_key = part.ty.to_token_stream().to_string();
                        let key = (binder_key.clone(), ty_key, trait_key.clone());
                        *bound_ixs.entry(key).or_insert_with(|| {
                            bounds.push((i, binder.clone(), part.ty.clone(), trait_path.clone()));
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

    // The `in_module = true` node each trimmed `in_module = false` node gives its place to: the one
    // node it has an edge to, when that is an `in_module = true` node with its `ty` and
    // `trait_path`, token for token. A node with a binder is kept: an edge to the impl's node would
    // write it back without the binder, its lifetimes undeclared.
    let mut out: Vec<Vec<End>> = vec![Vec::new(); bounds.len()];
    for &(from, to) in &edges {
        if let End::Bound(b) = from {
            out[b].push(to);
        }
    }
    let trimmed: Vec<Option<usize>> = bounds
        .iter()
        .zip(&out)
        .map(|((_, binder, ty, trait_path), out)| match out[..] {
            [End::Impl(t)]
                if binder.is_none()
                    && !type_mentions_self(ty)
                    && !path_mentions_self(trait_path)
                    && same_tokens(ty, impls[t].ty.as_ref())
                    && same_tokens(trait_path, impls[t].trait_path.as_ref()) =>
            {
                Some(t)
            }
            _ => None,
        })
        .collect();

    let mut graph = Graph::default();
    graph.scope_mut(|mut ctx| {
        // One `in_module = true` node per impl, in item order, then the `in_module = false` nodes
        // that are left.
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
                    in_module: true,
                    generics,
                    ty: Type::Path(TypePath {
                        qself: None,
                        path: im.ty.as_ref().clone(),
                    }),
                    trait_path: im.trait_path.as_ref().clone(),
                    binder: None,
                })
                .expect("insertion into a VecGraph cannot fail")
            })
            .collect();
        let bound_ixs: Vec<_> = bounds
            .into_iter()
            .zip(&trimmed)
            .map(|((i, binder, ty, trait_path), trimmed)| {
                trimmed.is_none().then(|| {
                    ctx.insert_node(ObligationNode {
                        in_module: false,
                        generics: Generics {
                            where_clause: None,
                            ..impls[i].generics.clone()
                        },
                        ty,
                        trait_path,
                        binder,
                    })
                    .expect("insertion into a VecGraph cannot fail")
                })
            })
            .collect();
        let node = |end: End| match end {
            End::Impl(i) => impl_ixs[i],
            End::Bound(b) => match trimmed[b] {
                Some(t) => impl_ixs[t],
                None => bound_ixs[b].expect("an `in_module = false` node that is kept is made"),
            },
        };

        let mut made = HashSet::new();
        for (from, to) in edges {
            // A trimmed node's one edge, to the `in_module = true` node that takes its place.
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

/// An end of an edge of [`analyze_items`], before any `in_module = false` node is trimmed: an impl
/// (`in_module = true`), or an obligation (`in_module = false`), by position.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum End {
    Impl(usize),
    Bound(usize),
}

/// Whether `a` and `b` are the same tokens.
pub(crate) fn same_tokens(a: &impl ToTokens, b: &impl ToTokens) -> bool {
    a.to_token_stream().to_string() == b.to_token_stream().to_string()
}

/// The path types nearest inside `ty`: one level of peeling, for [`analyze_items`].
///
/// For a path type, the generic arguments of every segment are searched. For any other type,
/// the type itself is searched. The search goes through references, pointers, slices, arrays,
/// tuples, parentheses, qualified paths, trait objects, function types and associated-type
/// constraints. A path type that is found is not searched further: its own arguments are the next
/// level. A qualified path (`<T as Tr>::Out`) is no path type here, but its parts are searched:
/// the type before `as`, and the arguments of the trait and of the rest of the path.
///
/// | `ty`                         | `peel_generic_args(ty)` |
/// |------------------------------|-------------------------|
/// | `Vec<Box<Stmt>>`             | `Box<Stmt>`             |
/// | `Box<Stmt>`                  | `Stmt`                  |
/// | `HashMap<K, (A, &B)>`        | `K`, `A`, `B`           |
/// | `Wrap<[Stmt; 3]>`            | `Stmt`                  |
/// | `Stmt`                       | nothing                 |
/// | `[Box<Value<S>>; 2]`         | `Box<Value<S>>`         |
/// | `(Stmt<S>, Leaf)`            | `Stmt<S>`, `Leaf`       |
/// | `&Stmt`                      | `Stmt`                  |
/// | `<X as Tr<Leaf>>::Y<Stmt>`   | `X`, `Leaf`, `Stmt`     |
///
/// Peeling with it again and again gives every path type inside a type, at any depth.
pub fn peel_generic_args(ty: &Type) -> Vec<Type> {
    let mut found = NearestPaths(Vec::new());
    match ty {
        Type::Path(TypePath { qself: None, path }) => {
            for segment in &path.segments {
                found.visit_path_arguments(&segment.arguments);
            }
        }
        ty => found.visit_type(ty),
    }
    found.0
}

/// Whether `ty` is a path type with no segments, which [`analyze_items`] skips.
fn is_empty_path(ty: &Type) -> bool {
    matches!(ty, Type::Path(TypePath { path, .. }) if path.segments.is_empty())
}

/// The header of an impl of a listed trait.
pub(crate) struct NodeImpl {
    pub(crate) ty: PathKey,
    pub(crate) trait_path: PathKey,
    /// The trait with each `Self` in its arguments read as the self type (`Tr<Self>` in
    /// `impl Tr<Self> for Stmt` is `Tr<Stmt>`), for matching. `trait_path` stays as written.
    matched_trait: Path,
    pub(crate) generics: Generics,
    /// The self type that `Self` in a bound is read as: `ty`, with each lifetime it leaves out
    /// named (`Sub<'__decycle_self_0>` for `Sub<'_>`).
    self_read: Path,
    /// `generics`' parameters, and the lifetimes named in `self_read`: the parameters of the
    /// bounds as they are read, for matching.
    read_params: Punctuated<GenericParam, Token![,]>,
    /// Whether `ty` leaves a lifetime out, so that a `Self` in a bound is kept as `Self`: written
    /// out, the type would have a `'_` or a bare `&` in a where clause (`E0637`).
    keeps_self: bool,
}

impl NodeImpl {
    /// `None` unless `im` implements a listed trait (not `!Trait`) for a path type.
    pub(crate) fn of(im: &ItemImpl, traits: &HashSet<PathKey>) -> Option<Self> {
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
        let mut matched_trait = trait_path.as_ref().clone();
        SelfIs::matching(&self_path).visit_path_mut(&mut matched_trait);
        let mut self_read = self_path.clone();
        let named = name_left_out_lifetimes(&mut self_read);
        let mut read_generics = generics.clone();
        let keeps_self = !named.is_empty();
        add_lifetime_params(&mut read_generics, named);
        Some(NodeImpl {
            ty: PathKey::new(self_path),
            trait_path,
            matched_trait,
            generics,
            self_read,
            read_params: read_generics.params,
            keeps_self,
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
    type_params: HashSet<Ident>,
    peel: &'a mut dyn FnMut(&Type) -> Vec<Type>,
    /// What `peel` returned for each type, by its tokens: it is called once per type.
    peeled: HashMap<String, Vec<Type>>,
}

/// A part of a bound that becomes an `in_module = false` node, unless it is trimmed: the bounded
/// type, or a type below it.
struct Part<N> {
    /// The part as the bound spells it, `Self` read as the impl's self type, except when that
    /// type leaves a lifetime out: then `Self` is kept.
    ty: Type,
    /// The positions, among the parts, of the parts `peel` returned for this one.
    inside: Vec<usize>,
    /// The `in_module = true` nodes this part reaches.
    reaches: Vec<N>,
}

impl<'a> Source<'a> {
    fn of(im: &'a NodeImpl, peel: &'a mut dyn FnMut(&Type) -> Vec<Type>) -> Self {
        Source {
            im,
            type_params: crate::names::type_param_idents(&im.generics),
            peel,
            peeled: HashMap::new(),
        }
    }

    /// The `for<..>` binder and the trait of `bound`, one of the bounds of `pred`, and its parts
    /// that become `in_module = false` nodes (some are trimmed later), outermost first: the
    /// bounded type, and each candidate on the way down to each candidate that reaches an
    /// `in_module = true` node. The binder is the predicate's or the bound's. `None` when no
    /// candidate reaches one, or when both have a binder (`E0316`): the bound is a premise.
    fn parts<N: Copy>(
        &mut self,
        pred: &PredicateType,
        bound: &TypeParamBound,
        traits: &HashSet<PathKey>,
        index: &HashMap<(&PathKey, &PathKey), Vec<(N, &NodeImpl)>>,
    ) -> Option<(Option<BoundLifetimes>, Path, Vec<Part<N>>)> {
        let TypeParamBound::Trait(TraitBound {
            lifetimes: bound_binder,
            modifier: TraitBoundModifier::None,
            path: trait_path,
            ..
        }) = bound
        else {
            return None;
        };
        let binder = match (&pred.lifetimes, bound_binder) {
            (Some(_), Some(_)) => return None,
            (binder, None) | (None, binder) => binder.clone(),
        };
        if !traits.contains(PathKey::from_ref(trait_path)) {
            return None;
        }
        // `Self` is the impl's self type, in the bounded type and in the trait's arguments: the
        // bound is read, and kept, with that type in its place, unless the type leaves a lifetime
        // out. Then it is read with those lifetimes named, and kept as `Self` (see `Part::ty`).
        // Any type is a candidate, not only a path: `[Box<Value<S>>; 2]` reaches no node itself,
        // but its parts can.
        let mut self_is = SelfIs::written(&self.im.self_read);
        let mut root = strip_parens(&pred.bounded_ty).clone();
        self_is.visit_type_mut(&mut root);
        let mut trait_path = trait_path.clone();
        self_is.visit_path_mut(&mut trait_path);
        let trait_path = &trait_path;

        // Each candidate once, depth first from the bounded type, with the positions of those
        // `peel` returned for it. An edge back to the candidate itself, or to one on its way down
        // from the bounded type, would only close a loop among the parts, which says nothing about
        // a proof: it is dropped.
        let mut ids: HashMap<String, usize> = HashMap::new();
        let mut found: Vec<Type> = Vec::new();
        let mut inside: Vec<Vec<usize>> = Vec::new();
        let mut on_the_way: Vec<bool> = Vec::new();
        ids.insert(root.to_token_stream().to_string(), 0);
        let below = self.peeled(&root);
        found.push(root);
        inside.push(Vec::new());
        on_the_way.push(true);
        // The candidates on the way down, each with what `peel` returned for it and how many of
        // those are looked at.
        let mut way: Vec<(usize, Vec<Type>, usize)> = vec![(0, below, 0)];
        while let Some((at, below, looked)) = way.last_mut() {
            let (at, ty) = match below.get(*looked) {
                Some(ty) => {
                    *looked += 1;
                    (*at, ty.clone())
                }
                None => {
                    on_the_way[*at] = false;
                    way.pop();
                    continue;
                }
            };
            let key = ty.to_token_stream().to_string();
            let part = match ids.get(&key) {
                Some(&part) if on_the_way[part] => continue,
                Some(&part) => part,
                None => {
                    let part = found.len();
                    ids.insert(key, part);
                    let below = self.peeled(&ty);
                    found.push(ty);
                    inside.push(Vec::new());
                    on_the_way.push(true);
                    way.push((part, below, 0));
                    part
                }
            };
            if !inside[at].contains(&part) {
                inside[at].push(part);
            }
        }
        let reaches: Vec<Vec<N>> = found
            .iter()
            .map(|ty| self.reached(ty, trait_path, index))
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
        // A type that leaves a lifetime out is put back as `Self`, where it was read in: written
        // out, it cannot be in a where clause. Its named lifetimes are in no other type.
        let mut self_back = self.im.keeps_self.then(|| SelfBack::of(&self.im.self_read));
        let mut kept_as = |mut ty: Type| {
            if let Some(back) = &mut self_back {
                back.visit_type_mut(&mut ty);
            }
            ty
        };
        let parts = found
            .into_iter()
            .zip(inside)
            .zip(reaches)
            .enumerate()
            .filter(|(i, _)| kept[*i])
            .map(|(_, ((ty, inside), reaches))| Part {
                ty: kept_as(ty),
                inside: inside.iter().filter_map(|&j| position[j]).collect(),
                reaches,
            })
            .collect();
        let mut trait_path = trait_path.clone();
        if let Some(back) = &mut self_back {
            back.visit_path_mut(&mut trait_path);
        }
        Some((binder, trait_path, parts))
    }

    /// What `peel` returns for `ty`, path types with no segments left out. `peel` is called once
    /// per type.
    fn peeled(&mut self, ty: &Type) -> Vec<Type> {
        let peel = &mut *self.peel;
        self.peeled
            .entry(ty.to_token_stream().to_string())
            .or_insert_with(|| {
                let mut inside = peel(ty);
                inside.retain(|t| !is_empty_path(t));
                inside
            })
            .clone()
    }

    /// The `in_module = true` nodes the candidate `ty` of a bound with trait `trait_path` reaches.
    /// Both have a bare `Self` read as the impl's self type already.
    fn reached<N: Copy>(
        &self,
        ty: &Type,
        trait_path: &Path,
        index: &HashMap<(&PathKey, &PathKey), Vec<(N, &NodeImpl)>>,
    ) -> Vec<N> {
        let Some(ty) = self.stands_for(ty) else {
            return Vec::new();
        };
        let key = (PathKey::from_ref(ty), PathKey::from_ref(trait_path));
        // `Self::Out` in the trait's arguments is this impl's, not the target's.
        let mut trait_path = trait_path.clone();
        SelfIs::matching(&self.im.self_read).visit_path_mut(&mut trait_path);
        index
            .get(&key)
            .into_iter()
            .flatten()
            .filter(|(_, target)| header_matches(target, ty, &trait_path, &self.im.read_params))
            .map(|&(ix, _)| ix)
            .collect()
    }

    /// The path that the candidate `ty` stands for, to match it against the `in_module = true`
    /// nodes. `None` when it reaches no node: a type that is not a path (`[Stmt; 2]`, `(A, B)`,
    /// `&Stmt`), a qualified path (`<X as T>::Y`), a type parameter of the impl, or a projection
    /// (`Self::Out`, `T::Out`).
    fn stands_for<'p>(&'p self, ty: &'p Type) -> Option<&'p Path> {
        let Type::Path(TypePath { qself: None, path }) = ty else {
            return None;
        };
        if path.leading_colon.is_some() {
            return Some(path);
        }
        let first = path.segments.first()?;
        if first.ident == "Self" || self.type_params.contains(&first.ident) {
            return None;
        }
        Some(path)
    }
}

/// Whether `target`'s header and the obligation `ty: trait_path` of the impl with generic
/// parameters `source` unify: one substitution of both impls' parameters, renamed apart, makes
/// them equal ([`crate::unify::unify_paths`]). The paths are known to be equal as [`PathKey`]s, so
/// it is their arguments that decide. Associated-type constraints (`Out = u8`) select no impl, and
/// are left out. When the two traits have another number of type and const arguments, only the ones
/// both have are unified (`Tr` and `Tr<u8>`, for `trait Tr<A = u8>`): a trait's defaults can only
/// be its last parameters.
pub(crate) fn header_matches(
    target: &NodeImpl,
    ty: &Path,
    trait_path: &Path,
    source: &Punctuated<GenericParam, Token![,]>,
) -> bool {
    let mut trait_path = without_constraints(trait_path);
    let mut header_trait = target.matched_trait.clone();
    common_arguments(&mut header_trait, &mut trait_path);
    crate::unify::unify_paths(
        source,
        &[ty, &trait_path],
        &target.generics.params,
        &[target.ty.as_ref(), &header_trait],
    )
}

/// Cut the type and const arguments of the last segments of `a` and `b` to the ones both have, the
/// first ones. Lifetimes are left as they are.
fn common_arguments(a: &mut Path, b: &mut Path) {
    fn count(path: &Path) -> usize {
        match path.segments.last().map(|s| &s.arguments) {
            Some(PathArguments::AngleBracketed(args)) => args
                .args
                .iter()
                .filter(|a| matches!(a, GenericArgument::Type(_) | GenericArgument::Const(_)))
                .count(),
            _ => 0,
        }
    }
    fn cut(path: &mut Path, keep: usize) {
        let Some(segment) = path.segments.last_mut() else {
            return;
        };
        let PathArguments::AngleBracketed(args) = &mut segment.arguments else {
            return;
        };
        let mut kept = 0;
        args.args = std::mem::take(&mut args.args)
            .into_iter()
            .filter(|a| match a {
                GenericArgument::Type(_) | GenericArgument::Const(_) => {
                    kept += 1;
                    kept <= keep
                }
                _ => true,
            })
            .collect();
        if args.args.is_empty() {
            segment.arguments = PathArguments::None;
        }
    }
    let keep = count(a).min(count(b));
    cut(a, keep);
    cut(b, keep);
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

/// Reads `Self` as an impl's self type: a bare `Self` type becomes that type, wherever it is. With
/// `projections`, the `Self` of a projection (`Self::Out`) becomes it too, which is no Rust type
/// (`Expr::Out`), but tells this impl's projection from another's when matching.
pub(crate) struct SelfIs<'a> {
    self_path: &'a Path,
    projections: bool,
}

impl<'a> SelfIs<'a> {
    /// For a bound as it is kept: only a bare `Self`.
    pub(crate) fn written(self_path: &'a Path) -> Self {
        SelfIs {
            self_path,
            projections: false,
        }
    }

    /// For matching: a projection's `Self` too.
    pub(crate) fn matching(self_path: &'a Path) -> Self {
        SelfIs {
            self_path,
            projections: true,
        }
    }
}

impl VisitMut for SelfIs<'_> {
    fn visit_type_mut(&mut self, ty: &mut Type) {
        if let Type::Path(TypePath { qself: None, path }) = ty {
            let first = path.segments.first();
            if path.leading_colon.is_none()
                && first.is_some_and(|s| s.ident == "Self" && s.arguments.is_none())
            {
                if path.segments.len() == 1 {
                    *ty = Type::Path(TypePath {
                        qself: None,
                        path: self.self_path.clone(),
                    });
                    return;
                }
                if self.projections {
                    let rest: Vec<_> = path.segments.iter().skip(1).cloned().collect();
                    *path = self.self_path.clone();
                    path.segments.extend(rest);
                }
            }
        }
        syn::visit_mut::visit_type_mut(self, ty);
    }
}

/// Puts `Self` back where a type that leaves a lifetime out was read in: each type that is that
/// type, with its lifetimes named, token for token, becomes `Self`. The names are reserved, so only
/// a type read in from `Self` has them.
struct SelfBack(String);

impl SelfBack {
    fn of(self_read: &Path) -> Self {
        SelfBack(self_read.to_token_stream().to_string())
    }
}

impl VisitMut for SelfBack {
    fn visit_type_mut(&mut self, ty: &mut Type) {
        if let Type::Path(TypePath { qself: None, path }) = ty {
            if path.to_token_stream().to_string() == self.0 {
                *ty = Type::Path(TypePath {
                    qself: None,
                    path: Path::from(Ident::new("Self", proc_macro2::Span::call_site())),
                });
                return;
            }
        }
        syn::visit_mut::visit_type_mut(self, ty);
    }
}

/// Finds `Self` as a whole type: `Self`, `Box<Self>`, `Tr<Self>`. The `Self` of a projection
/// (`Self::Out`) does not count. Visit a node with it, then read `.0`.
#[derive(Default)]
pub(crate) struct FindsSelf(pub(crate) bool);

impl<'ast> Visit<'ast> for FindsSelf {
    fn visit_type_path(&mut self, tp: &'ast TypePath) {
        if tp.qself.is_none() && tp.path.leading_colon.is_none() && tp.path.is_ident("Self") {
            self.0 = true;
        }
        syn::visit::visit_type_path(self, tp);
    }
}

/// Whether `Self` is a whole type somewhere in `ty` ([`FindsSelf`]).
fn type_mentions_self(ty: &Type) -> bool {
    let mut finds = FindsSelf::default();
    finds.visit_type(ty);
    finds.0
}

/// Whether `Self` is a whole type somewhere in the arguments of `path` ([`FindsSelf`]).
pub(crate) fn path_mentions_self(path: &Path) -> bool {
    let mut finds = FindsSelf::default();
    finds.visit_path(path);
    finds.0
}

/// The prefix of the names [`name_left_out_lifetimes`] gives.
pub(crate) const LEFT_OUT: &str = "__decycle_self_";

/// Names each lifetime that `path` leaves out where a where clause cannot: a `'_`, and the lifetime
/// of a reference written without one (`&u8`), `'__decycle_self_0`, `'__decycle_self_1`, and so on
/// in order, and returns the names. One left out in a function pointer type or in the `Fn(..)`
/// sugar is that type's own, and is left as it is. An impl header can leave these out, and then
/// each is a lifetime parameter of the impl of its own.
pub(crate) fn name_left_out_lifetimes(path: &mut Path) -> Vec<Lifetime> {
    struct Namer(Vec<Lifetime>);
    impl Namer {
        fn fresh(&mut self, span: proc_macro2::Span) -> Lifetime {
            let lifetime = Lifetime::new(&format!("'{LEFT_OUT}{}", self.0.len()), span);
            self.0.push(lifetime.clone());
            lifetime
        }
    }
    impl VisitMut for Namer {
        fn visit_type_reference_mut(&mut self, r: &mut TypeReference) {
            if r.lifetime.is_none() {
                r.lifetime = Some(self.fresh(r.and_token.span));
            }
            syn::visit_mut::visit_type_reference_mut(self, r);
        }
        fn visit_lifetime_mut(&mut self, l: &mut Lifetime) {
            if l.ident == "_" {
                *l = self.fresh(l.ident.span());
            }
        }
        fn visit_type_bare_fn_mut(&mut self, _: &mut TypeBareFn) {}
        fn visit_parenthesized_generic_arguments_mut(
            &mut self,
            _: &mut ParenthesizedGenericArguments,
        ) {
        }
        fn visit_expr_mut(&mut self, _: &mut Expr) {}
    }
    let mut namer = Namer(Vec::new());
    namer.visit_path_mut(path);
    namer.0
}

/// Declares `lifetimes` in `generics`, after the lifetimes it declares and before its other
/// parameters.
pub(crate) fn add_lifetime_params(generics: &mut Generics, lifetimes: Vec<Lifetime>) {
    if lifetimes.is_empty() {
        return;
    }
    let at = generics
        .params
        .iter()
        .take_while(|p| matches!(p, GenericParam::Lifetime(_)))
        .count();
    let mut params: Vec<GenericParam> = std::mem::take(&mut generics.params).into_iter().collect();
    for (i, lifetime) in lifetimes.into_iter().enumerate() {
        params.insert(at + i, GenericParam::Lifetime(LifetimeParam::new(lifetime)));
    }
    generics.params = params.into_iter().collect();
    if generics.lt_token.is_none() {
        generics.lt_token = Some(Default::default());
        generics.gt_token = Some(Default::default());
    }
}

/// The path types (no qself) it visits, without going into one it found: [`peel_generic_args`].
struct NearestPaths(Vec<Type>);

impl<'ast> Visit<'ast> for NearestPaths {
    fn visit_type_path(&mut self, tp: &'ast TypePath) {
        if tp.qself.is_none() && !tp.path.segments.is_empty() {
            self.0.push(Type::Path(tp.clone()));
        } else {
            syn::visit::visit_type_path(self, tp);
        }
    }
}
