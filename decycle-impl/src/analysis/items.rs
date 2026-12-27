//! [`analyze_items`]: the obligation graph of impls a caller hands over, matched by full path.

use crate::names::{strip_leading_self, strip_parens};
use crate::unify::{Matcher, Params, Reading};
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
    ExprPath, ExprStruct, GenericArgument, Generics, Item, ItemImpl, PatStruct, PatTupleStruct,
    Path, PathArguments, PredicateType, QSelf, TraitBound, TraitBoundModifier, Type,
    TypeParamBound, TypePath, WherePredicate,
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
/// can be read.
#[derive(Clone)]
pub struct ObligationNode {
    /// Whether the node is an impl or a bound.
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
/// reaches to every impl node it reaches:
///
/// ```text
/// impl<S, A> Parse<A> for Expr<S> where Vec<Box<Stmt<S>>>: Parse<A>
///
/// Expr<S>: Parse<A>  (impl)
///   -> Vec<Box<Stmt<S>>>: Parse<A>  (bound)
///   -> Box<Stmt<S>>: Parse<A>  (bound)
///   -> Stmt<S>: Parse<A>  (bound)
///   -> Stmt<S2>: Parse<A2>  (impl, from `impl<S2, A2> Parse<A2> for Stmt<S2>`)
/// ```
///
/// Within one impl, one obligation (the same `ty` and `trait_path`) is one bound node, and an edge
/// is never made twice. Bound nodes of different impls are never shared. The impl nodes come first,
/// in item order, then the bound nodes, in the order they are made. A bound node or an edge is made
/// whether or not it is on a cycle.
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
/// `peel` gets each candidate's path as the bound spells it (`self::` trimmed, `Self` as written).
/// Within one impl, it is called at most once per path (compared by tokens). Within one bound, each
/// path is looked at once, so a `peel` that comes back to a path it gave before still ends. A path
/// with no segments is left out. `peel` should return parts of its input: one that keeps returning
/// new, larger paths makes `analyze_items` run forever.
///
/// Before matching, a leading `self::` is trimmed from each listed trait, and from every path in
/// an impl's header and generics, so the nodes hold the trimmed paths. In a qualified path it is
/// trimmed from the trait: `<Stmt as self::Other>::Out` is `<Stmt as Other>::Out`.
pub fn analyze_items<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    traits: &HashSet<PathKey>,
    mut peel: impl FnMut(&Path) -> Vec<Path>,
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
        // One impl node per impl, in item order.
        let impl_ixs: Vec<_> = impls
            .iter()
            .map(|im| {
                ctx.insert_node(ObligationNode {
                    kind: NodeKind::Impl,
                    generics: Generics {
                        where_clause: None,
                        ..im.generics.clone()
                    },
                    ty: im.ty.as_ref().clone(),
                    trait_path: im.trait_path.as_ref().clone(),
                })
                .expect("insertion into a VecGraph cannot fail")
            })
            .collect();
        let mut index: HashMap<(&PathKey, &PathKey), Vec<_>> = HashMap::new();
        for (im, &ix) in impls.iter().zip(&impl_ixs) {
            index
                .entry((&im.ty, &im.trait_path))
                .or_default()
                .push((ix, im));
        }

        let mut edges = HashSet::new();
        for (im, &from) in impls.iter().zip(&impl_ixs) {
            let mut source = Source::of(im, &mut peel);
            // This impl's bound nodes, by the tokens of their `ty` and `trait_path`.
            let mut bound_ixs = HashMap::new();
            let mut premises: Vec<WherePredicate> = Vec::new();
            for pred in crate::names::where_predicates(&im.generics) {
                let pt = match pred {
                    WherePredicate::Type(pt) if pt.lifetimes.is_none() => pt,
                    _ => {
                        premises.push(pred.clone());
                        continue;
                    }
                };
                let mut premise_bounds = Punctuated::new();
                for bound in &pt.bounds {
                    let Some((trait_path, parts)) =
                        source.parts(&pt.bounded_ty, bound, traits, &index)
                    else {
                        premise_bounds.push(bound.clone());
                        continue;
                    };
                    let trait_key = trait_path.to_token_stream().to_string();
                    let part_ixs: Vec<_> = parts
                        .iter()
                        .map(|part| {
                            let key = (part.ty.to_token_stream().to_string(), trait_key.clone());
                            *bound_ixs.entry(key).or_insert_with(|| {
                                ctx.insert_node(ObligationNode {
                                    kind: NodeKind::Bound,
                                    generics: Generics {
                                        where_clause: None,
                                        ..im.generics.clone()
                                    },
                                    ty: part.ty.clone(),
                                    trait_path: trait_path.clone(),
                                })
                                .expect("insertion into a VecGraph cannot fail")
                            })
                        })
                        .collect();
                    let mut pairs = vec![(from, part_ixs[0])];
                    for (part, &ix) in parts.iter().zip(&part_ixs) {
                        pairs.extend(part.inside.iter().map(|&p| (ix, part_ixs[p])));
                        pairs.extend(part.reaches.iter().map(|&to| (ix, to)));
                    }
                    for (a, b) in pairs {
                        if edges.insert((a, b)) {
                            ctx.insert_edge((), [a, b])
                                .expect("both endpoints are nodes");
                        }
                    }
                }
                if !premise_bounds.is_empty() {
                    premises.push(WherePredicate::Type(PredicateType {
                        bounds: premise_bounds,
                        ..pt.clone()
                    }));
                }
            }
            if !premises.is_empty() {
                let where_clause = ctx.node_mut(from).generics.make_where_clause();
                where_clause.predicates.extend(premises);
            }
        }
    });
    graph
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

/// The impl a bound is on, with the `peel` of [`analyze_items`] and what it returned in this impl.
struct Source<'a> {
    im: &'a NodeImpl,
    params: Params,
    type_params: HashSet<Ident>,
    peel: &'a mut dyn FnMut(&Path) -> Vec<Path>,
    /// What `peel` returned for each path, by its tokens: it is called once per path.
    peeled: HashMap<String, Vec<Path>>,
}

/// A part of a bound that becomes a bound node: the bounded type, or a path below it.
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

    /// The trait of `bounded: bound`, and its parts that become bound nodes, outermost first: the
    /// bounded type, and each candidate on the way down to each candidate that reaches an impl
    /// node. `None` when no candidate reaches one: the bound is a premise.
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
