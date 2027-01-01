//! `decycle::analysis::analyze_items`, `peel_generic_args` and `PathKey`: the nodes
//! (`in_module = true` and `in_module = false`), edges and premises of the graph.

use decycle::analysis::safegraph::graph::Graph as _;
use decycle::analysis::{analyze_items, peel_generic_args, Graph, ObligationNode, PathKey};
use quote::ToTokens;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use syn::{parse_quote, Path, Type};

/// The nodes in order, and the edges by node position.
fn decompose(g: &Graph) -> (Vec<ObligationNode>, Vec<(usize, usize)>) {
    g.scope(|ctx| {
        let order: Vec<_> = ctx.node_indices().map(|ix| ix.to_ix()).collect();
        let pos: HashMap<_, usize> = order.iter().enumerate().map(|(i, ix)| (*ix, i)).collect();
        let nodes = order.iter().map(|ix| ctx.node(*ix).clone()).collect();
        let edges = ctx
            .edge_indices()
            .map(|e| {
                let mut ends = ctx.endpoints(e.to_ix()).map(|n| pos[&n.to_ix()]);
                (ends.next().unwrap(), ends.next().unwrap())
            })
            .collect();
        (nodes, edges)
    })
}

/// The strongly connected components on a cycle, by node position: those with more than one
/// node, and single nodes with a self-edge. Each is sorted, and they are ordered by first node.
fn cyclic_components(g: &Graph) -> Vec<Vec<usize>> {
    let self_looped: HashSet<usize> = decompose(g)
        .1
        .iter()
        .filter(|(a, b)| a == b)
        .map(|(a, _)| *a)
        .collect();
    let mut out: Vec<Vec<usize>> = g.scope(|ctx| {
        let order: Vec<_> = ctx.node_indices().map(|ix| ix.to_ix()).collect();
        let pos: HashMap<_, usize> = order.iter().enumerate().map(|(i, ix)| (*ix, i)).collect();
        decycle::analysis::safegraph::algo::connectivity::tarjan_scc(ctx)
            .map(|component| {
                let mut members: Vec<usize> = component.iter().map(|ix| pos[ix]).collect();
                members.sort_unstable();
                members
            })
            .filter(|members| members.len() > 1 || self_looped.contains(&members[0]))
            .collect()
    });
    out.sort_unstable();
    out
}

fn key(path: Path) -> PathKey {
    PathKey::new(path)
}

fn hash_of(k: &PathKey) -> u64 {
    let mut h = DefaultHasher::new();
    k.hash(&mut h);
    h.finish()
}

fn traits(paths: &[Path]) -> HashSet<PathKey> {
    paths.iter().cloned().map(PathKey::from).collect()
}

fn items(module: &syn::ItemMod) -> &[syn::Item] {
    &module.content.as_ref().unwrap().1
}

fn graph(module: &syn::ItemMod, listed: &[Path]) -> Graph {
    analyze_items(items(module), &traits(listed), peel_generic_args)
}

fn tokens(t: &impl ToTokens) -> String {
    t.to_token_stream().to_string()
}

/// Each node in order, as `in_module = true ty : trait` or `in_module = false ty : trait`, with its
/// binder before the type (`in_module = false for < 'r > Sub < 'r > : Tr`).
fn nodes(g: &Graph) -> Vec<String> {
    decompose(g)
        .0
        .iter()
        .map(|n| {
            assert!(
                !n.in_module || n.binder.is_none(),
                "an impl's node has no binder"
            );
            let (in_module, ty, trait_path) = (n.in_module, tokens(&n.ty), tokens(&n.trait_path));
            let binder = n.binder.as_ref().map_or(String::new(), |b| tokens(b) + " ");
            format!("in_module = {in_module} {binder}{ty} : {trait_path}")
        })
        .collect()
}

/// The premises of the node at `i` (its where clause), as token strings.
fn premises(g: &Graph, i: usize) -> Vec<String> {
    let (nodes, _) = decompose(g);
    let Some(where_clause) = &nodes[i].generics.where_clause else {
        return Vec::new();
    };
    assert!(
        !where_clause.predicates.is_empty(),
        "an empty where clause is `None`"
    );
    where_clause.predicates.iter().map(tokens).collect()
}

/// Each edge as `from -> to`, by node position, sorted by position.
fn edges(g: &Graph) -> Vec<String> {
    let mut edges = decompose(g).1;
    edges.sort_unstable();
    edges.iter().map(|(a, b)| format!("{a} -> {b}")).collect()
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn path_key_compares_segment_names_only() {
    assert!(key(parse_quote!(Parse<A>)) == key(parse_quote!(Parse<B>)));
    assert!(key(parse_quote!(Parse<A>)) == key(parse_quote!(Parse)));
    assert_eq!(
        hash_of(&key(parse_quote!(m::Parse<A>))),
        hash_of(&key(parse_quote!(m::Parse)))
    );
    // The leading `::` counts, and so does every prefix, `self::` too.
    assert!(key(parse_quote!(::m::Tr)) != key(parse_quote!(m::Tr)));
    assert!(key(parse_quote!(crate::m::Tr)) != key(parse_quote!(Tr)));
    assert!(key(parse_quote!(self::Tr)) != key(parse_quote!(Tr)));
    // A key prints as its path is written.
    assert_eq!(
        key(parse_quote!(self::m::Tr<u8>)).to_string(),
        "self::m::Tr<u8>"
    );
    let ident: syn::Ident = parse_quote!(Tr);
    assert!(PathKey::from(ident) == key(parse_quote!(Tr)));
    // Arguments are kept, only not compared.
    assert_eq!(
        tokens(&key(parse_quote!(::syan::Parse<A>)).into_path()),
        ":: syan :: Parse < A >"
    );
}

/// A key is its path: `from_ref` / `from_mut` and `as_ref` / `as_mut` convert references without a
/// copy, and a `HashSet<PathKey>` can be asked about a `&Path`.
#[test]
fn path_key_views_a_path_in_place() {
    let path: Path = parse_quote!(m::Tr<u8>);
    let k: &PathKey = PathKey::from_ref(&path);
    assert!(std::ptr::eq(k.as_ref(), &path));
    assert!(*k == key(parse_quote!(m::Tr)));
    assert!(traits(&[parse_quote!(m::Tr)]).contains(PathKey::from_ref(&path)));

    let mut path: Path = parse_quote!(Tr);
    *PathKey::from_mut(&mut path).as_mut() = parse_quote!(Other<u8>);
    assert_eq!(tokens(&path), "Other < u8 >");
    let mut k = key(parse_quote!(Tr));
    k.as_mut().leading_colon = Some(Default::default());
    assert!(k == key(parse_quote!(::Tr)));
}

/// `peel_generic_args` gives the path types nearest inside the arguments, one level at a time.
#[test]
fn peel_generic_args_gives_the_nearest_path_types() {
    let peel = |t: Type| -> Vec<String> { peel_generic_args(&t).iter().map(tokens).collect() };
    assert_eq!(
        peel(parse_quote!(Vec<Box<Stmt>>)),
        strings(&["Box < Stmt >"])
    );
    assert_eq!(peel(parse_quote!(Box<Stmt>)), strings(&["Stmt"]));
    assert_eq!(
        peel(parse_quote!(HashMap<K, (A, &'a B)>)),
        strings(&["K", "A", "B"])
    );
    assert_eq!(peel(parse_quote!(Wrap<[Stmt; 3]>)), strings(&["Stmt"]));
    assert_eq!(
        peel(parse_quote!(
            Pair<*const [Leaf], Box<dyn Fn(Stmt) -> Expr<u8>>>
        )),
        strings(&["Leaf", "Box < dyn Fn (Stmt) -> Expr < u8 > >"])
    );
    assert_eq!(
        peel(parse_quote!(Box<dyn Fn(Stmt) -> Expr<u8>>)),
        strings(&["Stmt", "Expr < u8 >"])
    );
    // A qualified path is no path type, but its parts are searched.
    assert_eq!(
        peel(parse_quote!(Vec<<Stmt as Other<Leaf>>::Out>)),
        strings(&["Stmt", "Leaf"])
    );
    // Every segment's arguments, and associated-type constraints.
    assert_eq!(
        peel(parse_quote!(m<Leaf>::Iter<Item = Stmt>)),
        strings(&["Leaf", "Stmt"])
    );
    assert!(peel(parse_quote!(Stmt)).is_empty());
    assert!(peel(parse_quote!(crate::m::Stmt)).is_empty());
}

/// For a type that is not a path, `peel_generic_args` searches the type itself, the same way it
/// searches the arguments of a path.
#[test]
fn peel_generic_args_searches_a_type_that_is_not_a_path() {
    let peel = |t: Type| -> Vec<String> { peel_generic_args(&t).iter().map(tokens).collect() };
    assert_eq!(
        peel(parse_quote!([Box<Value<S>>; 2])),
        strings(&["Box < Value < S > >"])
    );
    assert_eq!(
        peel(parse_quote!((Stmt<S>, Leaf))),
        strings(&["Stmt < S >", "Leaf"])
    );
    assert_eq!(peel(parse_quote!(&Stmt)), strings(&["Stmt"]));
    assert_eq!(peel(parse_quote!(&'a mut [Stmt])), strings(&["Stmt"]));
    assert_eq!(peel(parse_quote!(*const (Stmt))), strings(&["Stmt"]));
    assert_eq!(
        peel(parse_quote!(dyn Fn(Stmt) -> Leaf)),
        strings(&["Stmt", "Leaf"])
    );
    // A qualified path: the type before `as`, then the arguments of the trait and of the rest.
    assert_eq!(
        peel(parse_quote!(<Wrap<Stmt> as Proj>::Y)),
        strings(&["Wrap < Stmt >"])
    );
    assert_eq!(
        peel(parse_quote!(<X as Tr<Leaf>>::Y<Stmt>)),
        strings(&["X", "Leaf", "Stmt"])
    );
    assert!(peel(parse_quote!(())).is_empty());
    assert!(peel(parse_quote!(!)).is_empty());
}

/// Nothing is trimmed: listing `self::Tr` lists `self::Tr` only, and listing `Tr` lists `Tr` only.
#[test]
fn a_listed_trait_is_compared_as_written() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for A where B: self::Tr, B: Tr {}
            impl self::Tr for B {}
        }
    };
    let g = graph(&m, &[parse_quote!(self::Tr)]);
    assert_eq!(nodes(&g), strings(&["in_module = true B : self :: Tr"]));
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(nodes(&g), strings(&["in_module = true A : Tr"]));
    assert!(edges(&g).is_empty());
    assert_eq!(premises(&g, 0), strings(&["B : self :: Tr", "B : Tr"]));
}

#[test]
fn only_impls_of_listed_traits_for_path_types_are_nodes() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Eval for A {}
            impl Size for A {}
            impl Eval for B {}
            impl Other for B {}
            impl B {}
            impl Eval for &B {}
            impl !Size for B {}
        }
    };
    assert_eq!(
        nodes(&graph(&m, &[parse_quote!(Eval), parse_quote!(Size)])),
        strings(&[
            "in_module = true A : Eval",
            "in_module = true A : Size",
            "in_module = true B : Eval"
        ])
    );
}

/// Each impl is its own node, with its own premises, even when two impls have one self type and one
/// trait. Each bound reaches the impl its header matches. `X: Tr<u16>` is spelled as the header of
/// the impl it reaches, so it is an edge to that impl's node, with no `in_module = false` node.
#[test]
fn one_node_per_impl_each_with_its_own_premises() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr<u8> for X where u8: Clone, Y: Tr<u8> {}
            impl Tr<u16> for X where u16: Clone, Y: Tr<u16> {}
            impl<T> Tr<T> for Y where X: Tr<u16> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true X : Tr < u8 >",
            "in_module = true X : Tr < u16 >",
            "in_module = true Y : Tr < T >",
            "in_module = false Y : Tr < u8 >",
            "in_module = false Y : Tr < u16 >",
        ])
    );
    assert_eq!(premises(&g, 0), strings(&["u8 : Clone"]));
    assert_eq!(premises(&g, 1), strings(&["u16 : Clone"]));
    assert!(premises(&g, 2).is_empty());
    assert_eq!(
        edges(&g),
        strings(&["0 -> 3", "1 -> 4", "2 -> 1", "3 -> 2", "4 -> 2"])
    );
    assert_eq!(cyclic_components(&g), vec![vec![1, 2, 4]]);
}

/// A bound reaches every impl whose header matches it either way: `A: Tr<V>`, with `V` a
/// parameter, reaches both impls of `Tr` for `A`. The generic parameters of each impl stay apart.
#[test]
fn a_bound_reaches_every_impl_it_matches() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<T: Clone> Tr<Vec<T>> for A where B: Tr<Vec<T>> {}
            impl<U: Copy> Tr<Option<U>> for A where U: Default {}
            impl<V> Tr<V> for B where A: Tr<V> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true A : Tr < Vec < T > >",
            "in_module = true A : Tr < Option < U > >",
            "in_module = true B : Tr < V >",
            "in_module = false B : Tr < Vec < T > >",
            "in_module = false A : Tr < V >",
        ])
    );
    assert!(premises(&g, 0).is_empty());
    assert_eq!(premises(&g, 1), strings(&["U : Default"]));
    let (all, _) = decompose(&g);
    assert_eq!(tokens(&all[0].generics), "< T : Clone >");
    assert_eq!(tokens(&all[1].generics), "< U : Copy >");
    assert_eq!(
        edges(&g),
        strings(&["0 -> 3", "2 -> 4", "3 -> 2", "4 -> 0", "4 -> 1"])
    );
    assert_eq!(cyclic_components(&g), vec![vec![0, 2, 3, 4]]);
}

/// `A: Eval` needs `B: Eval`, which needs nothing; `B: Size` needs `A: Size`, which needs nothing.
/// Over types alone this is a cycle `A <-> B`; over (type, trait) pairs it is none.
#[test]
fn two_traits_through_two_types_are_no_cycle() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Eval for A where B: Eval {}
            impl Eval for B {}
            impl Size for B where A: Size {}
            impl Size for A {}
        }
    };
    let g = graph(&m, &[parse_quote!(Eval), parse_quote!(Size)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true A : Eval",
            "in_module = true B : Eval",
            "in_module = true B : Size",
            "in_module = true A : Size",
        ])
    );
    assert_eq!(edges(&g), strings(&["0 -> 1", "2 -> 3"]));
    assert!(cyclic_components(&g).is_empty());
}

#[test]
fn a_cross_trait_cycle_is_a_cycle() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<T> Eval<T> for Expr where Term: Size<T> {}
            impl<U> Size<U> for Term where Expr: Eval<U> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Eval), parse_quote!(Size)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr : Eval < T >",
            "in_module = true Term : Size < U >",
            "in_module = false Term : Size < T >",
            "in_module = false Expr : Eval < U >",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 2", "1 -> 3", "2 -> 1", "3 -> 0"])
    );
    assert_eq!(cyclic_components(&g), vec![vec![0, 1, 2, 3]]);
}

/// A bound spelled as the header of the one `in_module = true` node it reaches, token for token,
/// with nothing peeled below it, is no `in_module = false` node: the edge goes straight to the
/// `in_module = true` node.
#[test]
fn a_bound_spelled_as_the_header_it_reaches_is_trimmed() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Stmt: Tr {}
            impl Tr for Stmt {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&["in_module = true Expr : Tr", "in_module = true Stmt : Tr"])
    );
    assert_eq!(edges(&g), strings(&["0 -> 1"]));
    assert!(premises(&g, 0).is_empty());
}

/// A bound spelled otherwise than the header it reaches keeps its `in_module = false` node, even
/// when the two mean the same: other parameter names, or an argument for a parameter.
#[test]
fn a_bound_spelled_otherwise_than_the_header_is_kept() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<S, A> Parse<A> for Expr<S> where Stmt<S>: Parse<A>, List<u8>: Parse<A> {}
            impl<S2, A2> Parse<A2> for Stmt<S2> {}
            impl<T, A> Parse<A> for List<T> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Parse)]);
    assert_eq!(
        nodes(&g)[3..],
        strings(&[
            "in_module = false Stmt < S > : Parse < A >",
            "in_module = false List < u8 > : Parse < A >",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 3", "0 -> 4", "3 -> 1", "4 -> 2"])
    );
}

/// A trait's default argument may be written on one side only (`trait Tr<A = u8>`): `Stmt: Tr`
/// reaches `impl Tr<u8> for Stmt`, and `Expr: Tr<u8>` reaches `impl Tr for Expr`. When the two have
/// another number of arguments, the ones both have are compared, since defaults can only be the
/// last parameters. It used to be no match, and the cycle was missed (`E0275`). The bounds are kept
/// as written, spelled otherwise than their headers.
#[test]
fn a_default_argument_on_one_side_still_reaches() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Stmt: Tr {}
            impl Tr<u8> for Stmt where Expr: Tr<u8> {}
            impl<A> Tr<A, u16> for Leaf where Expr: Tr<u16>, Stmt: Tr<u8, u32> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g)[3..],
        strings(&[
            "in_module = false Stmt : Tr",
            "in_module = false Expr : Tr < u8 >",
            "in_module = false Expr : Tr < u16 >",
            "in_module = false Stmt : Tr < u8 , u32 >",
        ])
    );
    // With no argument on one side, any argument on the other reaches (`Expr: Tr<u16>` toward
    // `impl Tr for Expr`): the graph cannot see the default. The arguments both have must match:
    // `Stmt: Tr<u8, u32>` reaches `impl Tr<u8> for Stmt`, but not `impl Tr<u16> for Stmt` (below).
    assert_eq!(
        edges(&g),
        strings(&["0 -> 3", "1 -> 4", "2 -> 5", "2 -> 6", "3 -> 1", "4 -> 0", "5 -> 0", "6 -> 1"])
    );
    assert_eq!(cyclic_components(&g), vec![vec![0, 1, 3, 4]]);
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr<u16> for Stmt {}
            impl Tr for Expr where Stmt: Tr<u8, u32> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(premises(&g, 1), strings(&["Stmt : Tr < u8 , u32 >"]));
}

/// A bound that reaches two `in_module = true` nodes keeps its `in_module = false` node, with an
/// edge to each. It does even when it is spelled as one of the two headers (`A: Tr<V>` and
/// `impl<V> Tr<V> for A`; the two impls of `C` overlap, but only the headers are read).
#[test]
fn a_bound_that_reaches_two_impls_is_kept() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<T> Tr<Vec<T>> for A {}
            impl<U> Tr<Option<U>> for A {}
            impl<V> Tr<V> for B where A: Tr<V>, C: Tr<V> {}
            impl<V> Tr<V> for C {}
            impl Tr<u8> for C {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g)[5..],
        strings(&[
            "in_module = false A : Tr < V >",
            "in_module = false C : Tr < V >"
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["2 -> 5", "2 -> 6", "5 -> 0", "5 -> 1", "6 -> 3", "6 -> 4"])
    );
}

/// A bound reaches a header when the two unify: one substitution of both impls' parameters makes
/// them equal. `Stmt<S, u8>: Tr<A>` reaches `impl<T, B> Tr<Vec<B>> for Stmt<u16, T>` with
/// `S = u16`, `T = u8` and `A = Vec<B>`. Neither side alone can be given arguments that make it the
/// other, which is all the graph used to ask, so this was no edge. A bound that the two sides
/// cannot be made equal by any substitution reaches nothing: `Pair<U, Vec<U>>` would need
/// `U = Vec<U>` toward `impl<T> Tr for Pair<T, T>`. And `A: Tr<V>` still reaches both
/// `impl<T> Tr<Vec<T>> for A` and `impl<U> Tr<Option<U>> for A`.
#[test]
fn a_bound_reaches_a_header_it_unifies_with() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<S, A> Tr<A> for Expr where Stmt<S, u8>: Tr<A>, Pair<S, Vec<S>>: Tr<A> {}
            impl<T, B> Tr<Vec<B>> for Stmt<u16, T> {}
            impl<T, B> Tr<B> for Pair<T, T> {}
            impl<T> Tr<Vec<T>> for A {}
            impl<U> Tr<Option<U>> for A {}
            impl<V> Tr<V> for Leaf where A: Tr<V> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g)[6..],
        strings(&[
            "in_module = false Stmt < S , u8 > : Tr < A >",
            "in_module = false A : Tr < V >",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 6", "5 -> 7", "6 -> 1", "7 -> 3", "7 -> 4"])
    );
    assert_eq!(
        premises(&g, 0),
        strings(&["Pair < S , Vec < S > > : Tr < A >"])
    );
    // One substitution for both paths: `S = u16` from the type cannot also be `u8` in the trait.
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<S> Tr<S> for Expr where Stmt<S>: Tr<S> {}
            impl Tr<u8> for Stmt<u16> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(premises(&g, 0), strings(&["Stmt < S > : Tr < S >"]));
}

/// `Box<Stmt>: Tr` keeps its `in_module = false` node, since its part `Stmt: Tr` reaches an
/// `in_module = true` node. The part is spelled as that impl's header, so it is trimmed: the
/// wrapper's node has the edge to the `in_module = true` node.
#[test]
fn a_peeled_part_spelled_as_the_header_is_trimmed() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Box<Stmt>: Tr, Vec<Box<Stmt>>: Tr {}
            impl Tr for Stmt {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr : Tr",
            "in_module = true Stmt : Tr",
            "in_module = false Box < Stmt > : Tr",
            "in_module = false Vec < Box < Stmt > > : Tr",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 2", "0 -> 3", "2 -> 1", "3 -> 2"])
    );
}

/// An associated-type constraint is part of the bound's spelling, and the header has none, so the
/// bound keeps its `in_module = false` node.
#[test]
fn a_bound_with_an_associated_type_constraint_is_kept() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Stmt: Tr<Out = u8> {}
            impl Tr for Stmt {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g)[2..],
        strings(&["in_module = false Stmt : Tr < Out = u8 >"])
    );
    assert_eq!(edges(&g), strings(&["0 -> 2", "2 -> 1"]));
}

/// An impl whose bound is spelled as its own header has an edge to itself.
#[test]
fn a_bound_spelled_as_its_own_impls_header_is_a_self_loop() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<T> Tr for List<T> where List<T>: Tr, T: Clone {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(nodes(&g), strings(&["in_module = true List < T > : Tr"]));
    assert_eq!(edges(&g), strings(&["0 -> 0"]));
    assert_eq!(premises(&g, 0), strings(&["T : Clone"]));
    assert_eq!(cyclic_components(&g), vec![vec![0]]);
}

/// An `in_module = false` node that is left can have exactly the header of an `in_module = true`
/// node: `Wrap<Stmt>: Tr` reaches `impl Tr for Wrap<Stmt>`, and `Stmt` by peeling, so it is kept,
/// with the generics (none), self type and trait of that impl. Only `in_module` tells the two nodes
/// apart.
#[test]
fn an_in_module_false_node_can_have_an_in_module_true_nodes_header() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Wrap<Stmt> {}
            impl Tr for Stmt {}
            impl Tr for Expr where Wrap<Stmt>: Tr {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Wrap < Stmt > : Tr",
            "in_module = true Stmt : Tr",
            "in_module = true Expr : Tr",
            "in_module = false Wrap < Stmt > : Tr",
        ])
    );
    assert_eq!(edges(&g), strings(&["2 -> 3", "3 -> 0", "3 -> 1"]));
    let (all, _) = decompose(&g);
    let header = |n: &ObligationNode| {
        (
            tokens(&n.generics),
            tokens(&n.generics.where_clause),
            tokens(&n.ty),
            tokens(&n.trait_path),
        )
    };
    assert_eq!(header(&all[3]), header(&all[0]));
    assert_eq!((all[0].in_module, all[3].in_module), (true, false));
}

/// A bound on a wrapper is peeled into a chain of `in_module = false` nodes, one per path type on
/// the way down, each with the bound's trait and the generics of the impl the bound is on. A bound
/// directly on a node type is one `in_module = false` node. No part here is spelled as the header
/// it reaches (`S`, `A` against `S2`, `A2`), so none is trimmed.
#[test]
fn a_bound_is_peeled_into_a_chain() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<S, A> Parse<A> for Expr<S> where Vec<Box<Stmt<S>>>: Parse<A> {}
            impl<S2, A2> Parse<A2> for Stmt<S2> {}
            impl<T, B> Parse<B> for Item<T> where Expr<T>: Parse<Vec<B>> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Parse)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr < S > : Parse < A >",
            "in_module = true Stmt < S2 > : Parse < A2 >",
            "in_module = true Item < T > : Parse < B >",
            "in_module = false Vec < Box < Stmt < S > > > : Parse < A >",
            "in_module = false Box < Stmt < S > > : Parse < A >",
            "in_module = false Stmt < S > : Parse < A >",
            "in_module = false Expr < T > : Parse < Vec < B > >",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 3", "2 -> 6", "3 -> 4", "4 -> 5", "5 -> 1", "6 -> 0"])
    );
    let (all, _) = decompose(&g);
    for bound in &all[3..6] {
        assert!(!bound.in_module);
        assert_eq!(tokens(&bound.generics), "< S , A >");
        assert!(bound.generics.where_clause.is_none());
    }
    assert_eq!(tokens(&all[6].generics), "< T , B >");
    assert!(premises(&g, 0).is_empty());
}

/// The examples in the docs of `analyze_items` and of the `analysis` module: the part spelled as
/// the impl's header is trimmed, the rest of the chain is kept.
#[test]
fn the_doc_examples() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<S, A> Parse<A> for Expr<S> where Vec<Box<Stmt<S>>>: Parse<A> {}
            impl<S, A> Parse<A> for Stmt<S> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Parse)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr < S > : Parse < A >",
            "in_module = true Stmt < S > : Parse < A >",
            "in_module = false Vec < Box < Stmt < S > > > : Parse < A >",
            "in_module = false Box < Stmt < S > > : Parse < A >",
        ])
    );
    assert_eq!(edges(&g), strings(&["0 -> 2", "2 -> 3", "3 -> 1"]));

    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle] pub trait Tr<A> { fn f(&self); }
            impl<A> crate::ast::Tr<A> for Expr where Vec<Box<Stmt>>: crate::ast::Tr<A> {}
            impl<A> crate::ast::Tr<A> for Stmt where Expr: crate::ast::Tr<Vec<A>>, Expr: Clone {}
        }
    };
    let g = graph(&m, &[parse_quote!(crate::ast::Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr : crate :: ast :: Tr < A >",
            "in_module = true Stmt : crate :: ast :: Tr < A >",
            "in_module = false Vec < Box < Stmt > > : crate :: ast :: Tr < A >",
            "in_module = false Box < Stmt > : crate :: ast :: Tr < A >",
            "in_module = false Expr : crate :: ast :: Tr < Vec < A > >",
        ])
    );
    assert_eq!(premises(&g, 1), strings(&["Expr : Clone"]));
    assert_eq!(
        edges(&g),
        strings(&["0 -> 2", "1 -> 4", "2 -> 3", "3 -> 1", "4 -> 0"])
    );
}

/// Within one impl, one obligation is one `in_module = false` node, whether it is a whole bound or
/// a peeled part, and an edge is made once. Another impl's `in_module = false` nodes are its own.
/// `Stmt<S>: Tr` is spelled as the header of `impl<S> Tr for Stmt<S>`, so in both impls it is
/// trimmed to an edge to that impl's node; in `Stmt<S>`'s own impl the edge goes to itself.
#[test]
fn one_obligation_is_one_in_module_false_node_within_an_impl() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<S> Tr for Expr<S>
            where
                Vec<Stmt<S>>: Tr,
                Stmt<S>: Tr,
                Pair<Stmt<S>, Box<Stmt<S>>>: Tr,
                Stmt<S>: Tr,
            {}
            impl<S> Tr for Stmt<S> where Stmt<S>: Tr, Vec<Stmt<S>>: Tr {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr < S > : Tr",
            "in_module = true Stmt < S > : Tr",
            "in_module = false Vec < Stmt < S > > : Tr",
            "in_module = false Pair < Stmt < S > , Box < Stmt < S > > > : Tr",
            "in_module = false Box < Stmt < S > > : Tr",
            "in_module = false Vec < Stmt < S > > : Tr",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&[
            "0 -> 1", "0 -> 2", "0 -> 3", "1 -> 1", "1 -> 5", "2 -> 1", "3 -> 1", "3 -> 4",
            "4 -> 1", "5 -> 1",
        ])
    );
}

/// A bound reaches every node it names, and a candidate that reaches is still peeled:
/// `Wrap<Stmt>: Tr`, where `Wrap` is a node too, reaches `Wrap` and, through the part `Stmt: Tr`,
/// `Stmt`. A node off every cycle is still reached. `Stmt: Tr` and `Leaf: Tr` are spelled as the
/// headers they reach, so they are trimmed to edges to those `in_module = true` nodes.
#[test]
fn a_bound_reaches_every_node_it_names() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Wrap<Stmt>: Tr, Leaf: Tr {}
            impl<T> Tr for Wrap<T> {}
            impl Tr for Stmt {}
            impl Tr for Leaf {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g)[4..],
        strings(&["in_module = false Wrap < Stmt > : Tr"])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 3", "0 -> 4", "4 -> 1", "4 -> 2"])
    );
}

#[test]
fn a_nested_type_reaches_only_its_impl_of_the_bounds_trait() {
    // `Stmt` implements `Size` only, so `Vec<Stmt>: Eval` reaches no node.
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Eval for Expr where Vec<Stmt>: Eval, Vec<Stmt>: Size {}
            impl Size for Stmt {}
        }
    };
    let g = graph(&m, &[parse_quote!(Eval), parse_quote!(Size)]);
    assert_eq!(
        nodes(&g)[2..],
        strings(&["in_module = false Vec < Stmt > : Size"])
    );
    assert_eq!(edges(&g), strings(&["0 -> 2", "2 -> 1"]));
    assert_eq!(premises(&g, 0), strings(&["Vec < Stmt > : Eval"]));
}

#[test]
fn a_predicate_is_split_into_in_module_false_node_and_premise() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<T> Tr for Expr where Stmt: Tr + Clone + Other<T>, Stmt: Tr {}
            impl Tr for Stmt {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(premises(&g, 0), strings(&["Stmt : Clone + Other < T >"]));
    // The repeated `Stmt: Tr` is one edge, to the `in_module = true` node it is spelled as.
    assert_eq!(nodes(&g).len(), 2);
    assert_eq!(edges(&g), strings(&["0 -> 1"]));
}

/// A type that is not a path, a qualified path, a type parameter and a projection (`Self::Out`
/// too) reach nothing themselves, and here none of their parts does either: `Stmt` is a type
/// parameter.
#[test]
fn bounds_that_reach_no_node_are_premises() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<'a, 'b, T, Stmt> Tr for Expr<'a, T, Stmt>
            where
                'a: 'b,
                Self::Out: Tr,
                Box<Self::Out>: Tr,
                T: Tr,
                Vec<T::Out>: Tr,
                Stmt: Tr,
                for<'x> Leaf: for<'y> Tr,
                (Stmt, u8): Tr,
                &'a Stmt: Tr,
                Leaf: ?Sized,
                <Stmt as Other>::Out: Tr,
                Leaf: Unlisted,
            {}
            impl Tr for Leaf {}
            impl Tr for Stmt {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        premises(&g, 0),
        strings(&[
            "'a : 'b",
            "Self :: Out : Tr",
            "Box < Self :: Out > : Tr",
            "T : Tr",
            "Vec < T :: Out > : Tr",
            "Stmt : Tr",
            "for < 'x > Leaf : for < 'y > Tr",
            "(Stmt , u8) : Tr",
            "& 'a Stmt : Tr",
            "Leaf : ? Sized",
            "< Stmt as Other > :: Out : Tr",
            "Leaf : Unlisted",
        ])
    );
    assert!(edges(&g).is_empty());
    assert_eq!(nodes(&g).len(), 3);
}

/// A bound under `for<..>` on the predicate is looked at as any other: `for<'r> Sub<'r>: Tr<A>`
/// reaches `impl<'r, A> Tr<A> for Sub<'r>` and closes the cycle (the example in the doc of
/// `analyze_items`). Its node holds the binder and the generics of the impl it is on, and is kept,
/// though it is spelled as that header. The predicate's other bound stays a premise, under the
/// binder.
#[test]
fn a_bound_under_for_on_the_predicate_reaches() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<A> Tr<A> for List where for<'r> Sub<'r>: Tr<A> + Clone {}
            impl<'r, A> Tr<A> for Sub<'r> where List: Tr<A> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true List : Tr < A >",
            "in_module = true Sub < 'r > : Tr < A >",
            "in_module = false for < 'r > Sub < 'r > : Tr < A >",
        ])
    );
    assert_eq!(edges(&g), strings(&["0 -> 2", "1 -> 0", "2 -> 1"]));
    assert_eq!(cyclic_components(&g), vec![vec![0, 1, 2]]);
    assert_eq!(premises(&g, 0), strings(&["for < 'r > Sub < 'r > : Clone"]));
    let (all, _) = decompose(&g);
    assert_eq!(tokens(&all[2].binder), "for < 'r >");
    assert_eq!(tokens(&all[2].generics), "< A >");
}

/// A `for<..>` on the bound is held as one on the predicate: `Leaf: for<'r> Tr<&'r u8>` is the
/// node `for<'r> Leaf: Tr<&'r u8>`, and reaches `impl<'a> Tr<&'a u8> for Leaf`.
#[test]
fn a_bound_under_for_on_the_bound_reaches() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr<u8> for List where Leaf: for<'r> Tr<&'r u8> {}
            impl<'a> Tr<&'a u8> for Leaf where List: Tr<u8> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true List : Tr < u8 >",
            "in_module = true Leaf : Tr < & 'a u8 >",
            "in_module = false for < 'r > Leaf : Tr < & 'r u8 >",
        ])
    );
    assert_eq!(edges(&g), strings(&["0 -> 2", "1 -> 0", "2 -> 1"]));
    assert!(premises(&g, 0).is_empty());
}

/// A bound with a `for<..>` on both the predicate and the bound (`E0316` in rustc) is a premise,
/// though either binder alone would reach `impl<'a> Tr<&'a u8> for Leaf`.
#[test]
fn a_bound_under_two_fors_is_a_premise() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr<u8> for List where for<'s> Leaf: for<'r> Tr<&'r u8> {}
            impl<'a> Tr<&'a u8> for Leaf {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        premises(&g, 0),
        strings(&["for < 's > Leaf : for < 'r > Tr < & 'r u8 >"])
    );
    assert!(edges(&g).is_empty());
    assert_eq!(nodes(&g).len(), 2);
}

/// Each part peeled from a bound under `for<..>` holds the binder too:
/// `for<'r> Box<Sub<'r>>: Tr<A>` -> `for<'r> Sub<'r>: Tr<A>` -> the node of the `Sub` impl.
#[test]
fn the_parts_of_a_bound_under_for_hold_its_binder() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<A> Tr<A> for List where for<'r> Box<Sub<'r>>: Tr<A> {}
            impl<'r, A> Tr<A> for Sub<'r> where List: Tr<A> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true List : Tr < A >",
            "in_module = true Sub < 'r > : Tr < A >",
            "in_module = false for < 'r > Box < Sub < 'r > > : Tr < A >",
            "in_module = false for < 'r > Sub < 'r > : Tr < A >",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 2", "1 -> 0", "2 -> 3", "3 -> 1"])
    );
    assert_eq!(cyclic_components(&g), vec![vec![0, 1, 2, 3]]);
}

/// The lifetimes of a `for<..>` are read as fixed names: `for<'r> Sub<'r>` does not reach
/// `impl<A> Tr<A> for Sub<'static>`, so it is a premise.
#[test]
fn a_bound_under_for_does_not_reach_a_static_impl() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<A> Tr<A> for List where for<'r> Sub<'r>: Tr<A> {}
            impl<A> Tr<A> for Sub<'static> where List: Tr<A> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        premises(&g, 0),
        strings(&["for < 'r > Sub < 'r > : Tr < A >"])
    );
    assert_eq!(edges(&g), strings(&["1 -> 0"]));
    assert_eq!(nodes(&g).len(), 2);
}

/// A node with a binder is never trimmed, though it is spelled as the header it reaches: trimmed,
/// it would be written back without the binder. The binder on the predicate and on the bound is
/// one node.
#[test]
fn a_node_with_a_binder_is_never_trimmed() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where for<'x> Leaf: Tr, Leaf: for<'x> Tr {}
            impl Tr for Leaf {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr : Tr",
            "in_module = true Leaf : Tr",
            "in_module = false for < 'x > Leaf : Tr",
        ])
    );
    assert_eq!(edges(&g), strings(&["0 -> 2", "2 -> 1"]));
}

/// The binder is part of the obligation: in one impl, `Box<Leaf>: Tr` and `for<'x> Box<Leaf>: Tr`
/// are two nodes, and so are their parts `Leaf: Tr`. Only the part with no binder is trimmed.
#[test]
fn a_node_with_a_binder_and_one_without_are_two_nodes() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Box<Leaf>: Tr, for<'x> Box<Leaf>: Tr {}
            impl Tr for Leaf {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr : Tr",
            "in_module = true Leaf : Tr",
            "in_module = false Box < Leaf > : Tr",
            "in_module = false for < 'x > Box < Leaf > : Tr",
            "in_module = false for < 'x > Leaf : Tr",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 2", "0 -> 3", "2 -> 1", "3 -> 4", "4 -> 1"])
    );
}

/// `Self` in a bound is the impl's self type, wherever it is in the bounded type: the bound is read
/// and kept with that type in its place. So `Box<Self>: Tr` in `impl Tr for List` is the node
/// `Box<List>: Tr`, whose part `List: Tr` is spelled as the header and trimmed. A whole
/// `Self: Tr` is `List: Tr`: an edge from the impl's node to itself.
#[test]
fn self_in_a_bound_is_the_impls_type() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for List where Box<Self>: Tr, Self: Tr {}
            impl<T> Tr for Tree<T> where Vec<Box<Self>>: Tr {}
            impl Tr for Leaf where Vec<Self>: Tr {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true List : Tr",
            "in_module = true Tree < T > : Tr",
            "in_module = true Leaf : Tr",
            "in_module = false Box < List > : Tr",
            "in_module = false Vec < Box < Tree < T > > > : Tr",
            "in_module = false Box < Tree < T > > : Tr",
            "in_module = false Vec < Leaf > : Tr",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 0", "0 -> 3", "1 -> 4", "2 -> 6", "3 -> 0", "4 -> 5", "5 -> 1", "6 -> 2"])
    );
    assert!(premises(&g, 0).is_empty());
}

/// `Self` in the trait's arguments is the impl's self type too. `Stmt: Tr<Self>` in
/// `impl Tr<Stmt> for Expr` is `Stmt: Tr<Expr>`, so it reaches `impl Tr<Expr> for Stmt`, and the
/// two impls are a cycle. It used to reach nothing: `Self` was compared as written.
#[test]
fn self_in_the_traits_arguments_is_the_impls_type() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr<Expr> for Stmt where Expr: Tr<Stmt> {}
            impl Tr<Stmt> for Expr where Stmt: Tr<Self> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Stmt : Tr < Expr >",
            "in_module = true Expr : Tr < Stmt >"
        ])
    );
    assert_eq!(edges(&g), strings(&["0 -> 1", "1 -> 0"]));
    assert_eq!(cyclic_components(&g), vec![vec![0, 1]]);
}

/// `Self` in a header's trait arguments is that header's self type: `impl Tr<Self> for Stmt` is
/// `Stmt: Tr<Stmt>`. So `Stmt: Tr<Self>` in `impl Tr<Stmt> for Expr` (`Stmt: Tr<Expr>`) does not
/// reach it. It used to, as the two `Tr<Self>` were spelled alike, and the edge made a cycle out of
/// two impls that are none.
#[test]
fn self_in_a_headers_arguments_is_its_own_type() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr<Self> for Stmt where Expr: Tr<Stmt> {}
            impl Tr<Stmt> for Expr where Stmt: Tr<Self> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(edges(&g), strings(&["0 -> 1"]));
    assert!(cyclic_components(&g).is_empty());
    // As a premise, the bound stays as written, in its own impl.
    assert_eq!(premises(&g, 1), strings(&["Stmt : Tr < Self >"]));
    // `Self::Out` is this impl's projection, not the target's: `impl Tr<Self::Out> for Leaf`
    // means `Leaf::Out`, and a bound with `Expr`'s `Self::Out` does not reach it.
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr<Self::Out> for Leaf {}
            impl<T> Tr<T> for Stmt {}
            impl Tr<u8> for Expr where Leaf: Tr<Self::Out>, Stmt: Tr<Self::Out> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(premises(&g, 2), strings(&["Leaf : Tr < Self :: Out >"]));
    assert_eq!(
        nodes(&g)[3..],
        strings(&["in_module = false Stmt : Tr < Self :: Out >"])
    );
    assert_eq!(edges(&g), strings(&["2 -> 3", "3 -> 1"]));
}

/// A `Self` inside another type reaches a header that spells the impl's type there:
/// `Wrap<Self>: Tr` in `impl Tr for Expr` is `Wrap<Expr>: Tr`, which reaches
/// `impl Tr for Wrap<Expr>`. It used to reach only `Expr`, through its part `Self`.
#[test]
fn self_inside_a_type_reaches_a_header_with_the_impls_type() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Wrap<Self>: Tr {}
            impl Tr for Wrap<Expr> where Expr: Tr {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    // Trimmed: `Wrap<Expr>: Tr` is spelled as the header it reaches, and a peel of only `Box`
    // gives nothing below it.
    let only_box = |ty: &Type| match ty {
        Type::Path(tp) if tp.path.segments.last().is_some_and(|s| s.ident == "Box") => {
            peel_generic_args(ty)
        }
        _ => Vec::new(),
    };
    let boxed = analyze_items(items(&m), &traits(&[parse_quote!(Tr)]), only_box);
    assert_eq!(edges(&boxed), strings(&["0 -> 1", "1 -> 0"]));
    // With every part peeled, `Wrap<Expr>` also reaches `Expr` through its part.
    assert_eq!(
        nodes(&g)[2..],
        strings(&["in_module = false Wrap < Expr > : Tr"])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 2", "1 -> 0", "2 -> 0", "2 -> 1"])
    );
}

/// A whole `Self: TrB` in `impl TrA for Expr` is `Expr: TrB`, a candidate like any other: it
/// reaches `impl TrB for Expr`, and the two impls are a cycle through two traits. It used to be a
/// premise.
#[test]
fn a_whole_self_bound_reaches_the_impls_of_its_trait() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl TrA for Expr where Self: TrB {}
            impl TrB for Expr where Self: TrA {}
        }
    };
    let g = graph(&m, &[parse_quote!(TrA), parse_quote!(TrB)]);
    assert_eq!(nodes(&g).len(), 2);
    assert_eq!(edges(&g), strings(&["0 -> 1", "1 -> 0"]));
    assert!(premises(&g, 0).is_empty());
}

/// A bound on an array reaches through its parts: `[Box<Value<S>>; 2]` reaches nothing itself, but
/// it is peeled to `Box<Value<S>>`, and that to `Value<S>`. So it is an `in_module = false` node,
/// not a premise. The part `Value<S>: Parse<A>` is spelled as the header it reaches, so it is
/// trimmed.
#[test]
fn a_bound_on_an_array_reaches_through_its_parts() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<S, A> Parse<A> for Expr<S> where [Box<Value<S>>; 2]: Parse<A> {}
            impl<S, A> Parse<A> for Value<S> where Expr<S>: Parse<A> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Parse)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr < S > : Parse < A >",
            "in_module = true Value < S > : Parse < A >",
            "in_module = false [Box < Value < S > > ; 2] : Parse < A >",
            "in_module = false Box < Value < S > > : Parse < A >",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 2", "1 -> 0", "2 -> 3", "3 -> 1"])
    );
    assert_eq!(cyclic_components(&g), vec![vec![0, 1, 2, 3]]);
    assert!(premises(&g, 0).is_empty());
    let (all, _) = decompose(&g);
    assert!(matches!(all[0].ty, Type::Path(_)));
    assert!(matches!(all[2].ty, Type::Array(_)));
}

/// A bound on a tuple reaches every node its parts reach: `(Stmt<S>, Leaf)` reaches both `Stmt`
/// and `Leaf`. A part that reaches nothing (`u8`) is no node.
#[test]
fn a_bound_on_a_tuple_reaches_through_its_parts() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<S, A> Parse<A> for Expr<S>
            where
                (Stmt<S>, Leaf): Parse<A>,
                (u8, Stmt<S>): Parse<A>,
            {}
            impl<S, A> Parse<A> for Stmt<S> where Expr<S>: Parse<A> {}
            impl<A> Parse<A> for Leaf {}
        }
    };
    let g = graph(&m, &[parse_quote!(Parse)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr < S > : Parse < A >",
            "in_module = true Stmt < S > : Parse < A >",
            "in_module = true Leaf : Parse < A >",
            "in_module = false (Stmt < S > , Leaf) : Parse < A >",
            "in_module = false (u8 , Stmt < S >) : Parse < A >",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 3", "0 -> 4", "1 -> 0", "3 -> 1", "3 -> 2", "4 -> 1"])
    );
    assert_eq!(cyclic_components(&g), vec![vec![0, 1, 3, 4]]);
    assert!(premises(&g, 0).is_empty());
}

/// A bound on a reference, or on a slice behind one, reaches through what it points to. A `Self`
/// inside it is the impl's type, as in any bounded type, so `Expr<'a>: Tr` is trimmed.
#[test]
fn a_bound_on_a_reference_reaches_through_its_parts() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<'a> Tr for Expr<'a> where &'a Stmt: Tr, &'a mut [Self]: Tr {}
            impl Tr for Stmt {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr < 'a > : Tr",
            "in_module = true Stmt : Tr",
            "in_module = false & 'a Stmt : Tr",
            "in_module = false & 'a mut [Expr < 'a >] : Tr",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 2", "0 -> 3", "2 -> 1", "3 -> 0"])
    );
    assert!(premises(&g, 0).is_empty());
}

/// A bound on a qualified path reaches through its parts: `<Wrap<Stmt> as Proj>::Y` is peeled to
/// the type before `as`, `Wrap<Stmt>`, and that to `Stmt`. `Wrap<Stmt>` reaches nothing, but it is
/// on the way down to `Stmt`, so it is a node.
#[test]
fn a_bound_on_a_qualified_path_reaches_through_its_parts() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where <Wrap<Stmt> as Proj>::Y: Tr {}
            impl Tr for Stmt where Expr: Tr {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr : Tr",
            "in_module = true Stmt : Tr",
            "in_module = false < Wrap < Stmt > as Proj > :: Y : Tr",
            "in_module = false Wrap < Stmt > : Tr",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 2", "1 -> 0", "2 -> 3", "3 -> 1"])
    );
    assert_eq!(cyclic_components(&g), vec![vec![0, 1, 2, 3]]);
}

/// `peel` gets each candidate's type, a qualified path too, so a `peel` that knows what a
/// projection is can say so: here `<Alias as Proj>::Y` is `Stmt`. With `peel_generic_args` the
/// bound gives `Alias`, which reaches nothing, so it is a premise.
#[test]
fn a_peel_can_give_the_type_a_qualified_path_stands_for() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where <Alias as Proj>::Y: Tr {}
            impl Tr for Stmt where Expr: Tr {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(premises(&g, 0), strings(&["< Alias as Proj > :: Y : Tr"]));
    assert_eq!(edges(&g), strings(&["1 -> 0"]));

    let mut calls: Vec<String> = Vec::new();
    let proj = |ty: &Type| -> Vec<Type> {
        calls.push(tokens(ty));
        if tokens(ty) == "< Alias as Proj > :: Y" {
            vec![parse_quote!(Stmt)]
        } else {
            peel_generic_args(ty)
        }
    };
    let g = analyze_items(items(&m), &traits(&[parse_quote!(Tr)]), proj);
    assert_eq!(calls, strings(&["< Alias as Proj > :: Y", "Stmt", "Expr"]));
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr : Tr",
            "in_module = true Stmt : Tr",
            "in_module = false < Alias as Proj > :: Y : Tr",
        ])
    );
    assert_eq!(edges(&g), strings(&["0 -> 2", "1 -> 0", "2 -> 1"]));
    assert!(premises(&g, 0).is_empty());
}

/// A bound on a type that is not a path, or on a qualified path, is a premise when no part of it
/// reaches a node: `Leaf` has no impl of `Tr` here.
#[test]
fn a_bound_on_a_type_that_is_not_a_path_is_a_premise_when_no_part_reaches() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr
            where
                [Leaf; 2]: Tr,
                (Leaf, u8): Tr,
                &'static Leaf: Tr,
                <Leaf as Other>::Out: Tr,
                [Stmt; 2]: Clone,
            {}
            impl Tr for Stmt {}
            impl Other for Leaf {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        premises(&g, 0),
        strings(&[
            "[Leaf ; 2] : Tr",
            "(Leaf , u8) : Tr",
            "& 'static Leaf : Tr",
            "< Leaf as Other > :: Out : Tr",
            "[Stmt ; 2] : Clone",
        ])
    );
    assert!(edges(&g).is_empty());
    assert_eq!(nodes(&g).len(), 2);
}

/// A bound on a type that is not a path can be under `for<..>`: each of its nodes, its parts too,
/// holds the binder, and none is trimmed. Within one impl, the part `for<'r> Sub<'r>: Tr<A>` of
/// both bounds is one node.
#[test]
fn a_bound_on_a_type_that_is_not_a_path_under_for_reaches() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<A> Tr<A> for List where for<'r> &'r Sub<'r>: Tr<A>, for<'r> (Sub<'r>, u8): Tr<A> {}
            impl<'r, A> Tr<A> for Sub<'r> where List: Tr<A> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true List : Tr < A >",
            "in_module = true Sub < 'r > : Tr < A >",
            "in_module = false for < 'r > & 'r Sub < 'r > : Tr < A >",
            "in_module = false for < 'r > Sub < 'r > : Tr < A >",
            "in_module = false for < 'r > (Sub < 'r > , u8) : Tr < A >",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 2", "0 -> 4", "1 -> 0", "2 -> 3", "3 -> 1", "4 -> 3"])
    );
    assert_eq!(cyclic_components(&g), vec![vec![0, 1, 2, 3, 4]]);
    assert!(premises(&g, 0).is_empty());
}

/// Types and traits are matched by full path, as written: `self::Stmt` is not `Stmt`.
#[test]
fn paths_are_matched_in_full() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl crate::m::Tr for Expr
            where
                crate::other::Stmt: crate::m::Tr,
                self::Stmt: crate::m::Tr,
                Stmt: crate::m::Tr,
                crate::m::Stmt: crate::m::Tr,
                Leaf: Tr,
                self::Leaf: self::Clone,
            {}
            impl crate::m::Tr for Stmt {}
            impl crate::m::Tr for crate::m::Stmt {}
            impl Tr for Leaf {}
        }
    };
    let g = graph(&m, &[parse_quote!(crate::m::Tr)]);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr : crate :: m :: Tr",
            "in_module = true Stmt : crate :: m :: Tr",
            "in_module = true crate :: m :: Stmt : crate :: m :: Tr",
        ])
    );
    assert_eq!(edges(&g), strings(&["0 -> 1", "0 -> 2"]));
    assert_eq!(
        premises(&g, 0),
        strings(&[
            "crate :: other :: Stmt : crate :: m :: Tr",
            "self :: Stmt : crate :: m :: Tr",
            "Leaf : Tr",
            "self :: Leaf : self :: Clone",
        ])
    );
}

#[test]
fn premises_hold_no_bound_that_made_an_in_module_false_node() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<A> Parse<A> for Expr
            where
                Box<Expr>: Parse<A> + Send,
                Vec<Stmt>: Parse<A>,
                Stmt: Parse<A> + Parse<u8>,
                crate::lexer::Integer: Parse<A>,
                A: Clone,
            {}
            impl<A> Parse<A> for Stmt where Expr: Parse<A>, A: Default {}
        }
    };
    let g = graph(&m, &[parse_quote!(Parse)]);
    assert_eq!(
        premises(&g, 0),
        strings(&[
            "Box < Expr > : Send",
            "crate :: lexer :: Integer : Parse < A >",
            "A : Clone",
        ])
    );
    assert_eq!(premises(&g, 1), strings(&["A : Default"]));
    // `Expr: Parse<A>` and `Stmt: Parse<A>` are spelled as the headers they reach, so they are
    // trimmed; `Stmt: Parse<u8>` is not.
    assert_eq!(
        nodes(&g)[2..],
        strings(&[
            "in_module = false Box < Expr > : Parse < A >",
            "in_module = false Vec < Stmt > : Parse < A >",
            "in_module = false Stmt : Parse < u8 >",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 1", "0 -> 2", "0 -> 3", "0 -> 4", "1 -> 0", "2 -> 0", "3 -> 1", "4 -> 1",])
    );
}

/// An `in_module = true` node holds the impl's header: its generic parameters (inline bounds kept),
/// self type and trait, arguments and all.
#[test]
fn an_in_module_true_node_holds_its_impls_header() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<'a, S: Clone, const N: usize> self::Parse<&'a [S; N]> for crate::ast::Expr<'a, S> {}
        }
    };
    let g = graph(&m, &[parse_quote!(self::Parse)]);
    let node = &decompose(&g).0[0];
    assert!(node.in_module);
    assert_eq!(
        tokens(&node.generics),
        "< 'a , S : Clone , const N : usize >"
    );
    assert!(node.generics.where_clause.is_none());
    assert_eq!(tokens(&node.ty), "crate :: ast :: Expr < 'a , S >");
    assert_eq!(tokens(&node.trait_path), "self :: Parse < & 'a [S ; N] >");
}

/// An `in_module = false` node holds the bound as written: lifetimes, consts and associated-type
/// constraints in its arguments are kept, whatever the target's header says.
#[test]
fn an_in_module_false_node_holds_the_bound_as_written() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<'x, T> crate::m::Tr<T> for Expr<'x>
            where
                Arr<'x, Vec<T>, 4>: crate::m::Tr<Vec<T>, Out = u8>,
                Vec<Leaf>: crate::m::Tr<T, Out = u8>,
                Stmt<'x>: crate::m::Tr<T>,
            {}
            impl<'a, U, const N: usize> crate::m::Tr<U> for Arr<'a, U, N> {}
            impl<'free, U> crate::m::Tr<U> for Leaf {}
            impl<U> crate::m::Tr<U> for Stmt<'_> {}
        }
    };
    let g = graph(&m, &[parse_quote!(crate::m::Tr)]);
    assert_eq!(
        nodes(&g)[4..],
        strings(&[
            "in_module = false Arr < 'x , Vec < T > , 4 > : crate :: m :: Tr < Vec < T > , \
             Out = u8 >",
            "in_module = false Vec < Leaf > : crate :: m :: Tr < T , Out = u8 >",
            "in_module = false Leaf : crate :: m :: Tr < T , Out = u8 >",
            "in_module = false Stmt < 'x > : crate :: m :: Tr < T >",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 4", "0 -> 5", "0 -> 7", "4 -> 1", "5 -> 6", "6 -> 2", "7 -> 3"])
    );
}

/// A bound reaches a node only when the headers match: `Stmt<u8>: Tr` does not reach
/// `impl Tr for Stmt<u16>`, so it is a premise.
#[test]
fn a_bound_the_header_does_not_match_is_a_premise() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Stmt<u8>: Tr, Stmt<u16>: Tr, Pair<u8, u16>: Tr {}
            impl Tr for Stmt<u16> {}
            impl<T> Tr for Pair<T, T> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(nodes(&g).len(), 3);
    assert_eq!(edges(&g), strings(&["0 -> 1"]));
    assert_eq!(
        premises(&g, 0),
        strings(&["Stmt < u8 > : Tr", "Pair < u8 , u16 > : Tr"])
    );
}

/// A blanket impl (`impl<T> Tr for T`) is no node: its self type is its own parameter.
#[test]
fn a_blanket_impl_is_no_node() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<T: Other> Tr for T {}
            impl Tr for Expr {}
        }
    };
    assert_eq!(
        nodes(&graph(&m, &[parse_quote!(Tr)])),
        strings(&["in_module = true Expr : Tr"])
    );
}

/// A qualified path is kept as written, `self::` and all.
#[test]
fn a_qualified_path_is_kept_as_written() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<T: Iterator<Item = <Stmt as self::Other>::Out>> Tr for Expr<T, { <Leaf as self::Other>::N }>
            where
                <Stmt as self::Other>::Out: Clone,
                <self::Stmt as self::a::Other>::Out: Clone,
                <Stmt>::Out: Clone,
            {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    let node = &decompose(&g).0[0];
    assert_eq!(
        tokens(&node.generics.params),
        "T : Iterator < Item = < Stmt as self :: Other > :: Out >"
    );
    assert_eq!(
        tokens(&node.ty),
        "Expr < T , { < Leaf as self :: Other > :: N } >"
    );
    assert_eq!(
        premises(&g, 0),
        strings(&[
            "< Stmt as self :: Other > :: Out : Clone",
            "< self :: Stmt as self :: a :: Other > :: Out : Clone",
            "< Stmt > :: Out : Clone",
        ])
    );
}

/// A `peel` that peels nothing looks at the bounded type alone: `Vec<Stmt>: Tr` is a premise.
#[test]
fn a_peel_that_peels_nothing_keeps_only_direct_bounds() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Vec<Stmt>: Tr, Stmt: Tr {}
            impl Tr for Stmt {}
        }
    };
    let g = analyze_items(items(&m), &traits(&[parse_quote!(Tr)]), |_: &Type| {
        Vec::new()
    });
    assert_eq!(
        nodes(&g),
        strings(&["in_module = true Expr : Tr", "in_module = true Stmt : Tr"])
    );
    assert_eq!(edges(&g), strings(&["0 -> 1"]));
    assert_eq!(premises(&g, 0), strings(&["Vec < Stmt > : Tr"]));
}

/// A `peel` that peels `Box` only: `Box<Stmt>: Tr` reaches `Stmt`, `Vec<Stmt>: Tr` does not, and
/// neither does `Box<Vec<Stmt>>: Tr`, which stops at `Vec<Stmt>`.
#[test]
fn a_peel_that_peels_some_wrappers() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Box<Stmt>: Tr, Vec<Stmt>: Tr, Box<Vec<Stmt>>: Tr {}
            impl Tr for Stmt {}
        }
    };
    let only_box = |ty: &Type| match ty {
        Type::Path(tp) if tp.path.segments.last().unwrap().ident == "Box" => peel_generic_args(ty),
        _ => Vec::new(),
    };
    let g = analyze_items(items(&m), &traits(&[parse_quote!(Tr)]), only_box);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr : Tr",
            "in_module = true Stmt : Tr",
            "in_module = false Box < Stmt > : Tr"
        ])
    );
    assert_eq!(edges(&g), strings(&["0 -> 2", "2 -> 1"]));
    assert_eq!(
        premises(&g, 0),
        strings(&["Vec < Stmt > : Tr", "Box < Vec < Stmt > > : Tr"])
    );
}

/// `peel` decides what a type stands for, even a path not written in it: here `Ast` (an alias, say)
/// peels to `Stmt`.
#[test]
fn the_peel_closure_decides() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Ast: Tr {}
            impl Tr for Stmt {}
        }
    };
    let alias = |ty: &Type| -> Vec<Type> {
        if tokens(ty) == "Ast" {
            vec![parse_quote!(Stmt)]
        } else {
            peel_generic_args(ty)
        }
    };
    let g = analyze_items(items(&m), &traits(&[parse_quote!(Tr)]), alias);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Expr : Tr",
            "in_module = true Stmt : Tr",
            "in_module = false Ast : Tr"
        ])
    );
    assert_eq!(edges(&g), strings(&["0 -> 2", "2 -> 1"]));
    assert!(premises(&g, 0).is_empty());
}

/// A `peel` that gives a type back, with its parts, gives the graph `peel_generic_args` gives: an
/// edge from a part to itself, or to a part on its way down from the bounded type, would only close
/// a loop, which says nothing about a proof, so it is dropped. Such a `peel` used to give each
/// `in_module = false` node an edge to itself.
#[test]
fn a_peel_that_gives_its_input_back_makes_no_loops() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Vec<Box<Stmt>>: Tr {}
            impl Tr for Stmt where Expr: Tr, Wrap<Wrap<Expr>>: Tr {}
        }
    };
    let again = |ty: &Type| -> Vec<Type> {
        let mut out = vec![ty.clone()];
        out.extend(peel_generic_args(ty));
        // And back up, to the bounded type.
        if tokens(ty) == "Expr" {
            out.push(parse_quote!(Wrap<Wrap<Expr>>));
        }
        out
    };
    let looped = analyze_items(items(&m), &traits(&[parse_quote!(Tr)]), again);
    let plain = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(nodes(&looped), nodes(&plain));
    assert_eq!(edges(&looped), edges(&plain));
    assert!(decompose(&looped).1.iter().all(|(a, b)| a != b || *a < 2));
}

/// Within one impl, `peel` is called once per path, and a path it returns again is not looked at
/// again, so a `peel` that goes round in a circle still ends. An edge back to a part on the way
/// down from the bounded type is dropped: `Ring<B>` gives `Ring<A>`, but below `Ring<A>: Tr` that
/// is no edge (it used to be `5 -> 4`). A path with no segments is left out.
#[test]
fn peel_is_called_once_per_path_within_an_impl() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Expr where Ring<A>: Tr, Ring<A>: Other, Ring<B>: Tr {}
            impl Tr for Leaf where Ring<A>: Tr {}
            impl Tr for Stmt {}
            impl Other for Stmt {}
        }
    };
    let mut calls: Vec<String> = Vec::new();
    // `Ring<A>` -> `Ring<B>` -> `Ring<A>`, and `Ring<B>` -> `Stmt`.
    let ring = |ty: &Type| -> Vec<Type> {
        calls.push(tokens(ty));
        match tokens(ty).as_str() {
            "Ring < A >" => vec![
                parse_quote!(Ring<B>),
                Type::Path(syn::TypePath {
                    qself: None,
                    path: Path {
                        leading_colon: None,
                        segments: Default::default(),
                    },
                }),
            ],
            "Ring < B >" => vec![parse_quote!(Ring<A>), parse_quote!(Stmt)],
            _ => Vec::new(),
        }
    };
    let g = analyze_items(
        items(&m),
        &traits(&[parse_quote!(Tr), parse_quote!(Other)]),
        ring,
    );
    assert_eq!(
        calls,
        strings(&[
            // Expr's impl.
            "Ring < A >",
            "Ring < B >",
            "Stmt",
            // Leaf's impl.
            "Ring < A >",
            "Ring < B >",
            "Stmt",
        ])
    );
    assert_eq!(
        nodes(&g)[4..],
        strings(&[
            "in_module = false Ring < A > : Tr",
            "in_module = false Ring < B > : Tr",
            "in_module = false Ring < A > : Other",
            "in_module = false Ring < B > : Other",
            "in_module = false Ring < A > : Tr",
            "in_module = false Ring < B > : Tr",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&[
            "0 -> 4", "0 -> 5", "0 -> 6", "1 -> 8", "4 -> 5", "5 -> 2", "6 -> 7", "7 -> 3",
            "8 -> 9", "9 -> 2",
        ])
    );
}
