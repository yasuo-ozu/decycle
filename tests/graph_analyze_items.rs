//! `decycle::analysis::analyze_items` and `PathKey`: the nodes, edges and premises of the graph.

use decycle::analysis::safegraph::graph::Graph as _;
use decycle::analysis::{analyze_items, BoundEdge, Graph, ImplNode, PathKey};
use quote::ToTokens;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use syn::{parse_quote, Path};

/// The nodes in order, and the edges by node position.
fn decompose(g: &Graph) -> (Vec<ImplNode>, Vec<(usize, usize, BoundEdge)>) {
    g.scope(|ctx| {
        let order: Vec<_> = ctx.node_indices().map(|ix| ix.to_ix()).collect();
        let pos: HashMap<_, usize> = order.iter().enumerate().map(|(i, ix)| (*ix, i)).collect();
        let nodes = order.iter().map(|ix| ctx.node(*ix).clone()).collect();
        let edges = ctx
            .edge_indices()
            .map(|e| {
                let e = e.to_ix();
                let mut ends = ctx.endpoints(e).map(|n| pos[&n.to_ix()]);
                let (a, b) = (ends.next().unwrap(), ends.next().unwrap());
                (a, b, ctx.edge(e).clone())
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
        .filter(|(a, b, _)| a == b)
        .map(|(a, _, _)| *a)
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

fn graph(module: &syn::ItemMod, listed: &[Path]) -> Graph {
    let items = &module.content.as_ref().unwrap().1;
    analyze_items(items, &traits(listed))
}

/// `(self type, trait)` of each node, in order.
fn nodes(g: &Graph) -> Vec<(String, String)> {
    decompose(g)
        .0
        .iter()
        .map(|n| {
            (
                n.ty.to_token_stream().to_string(),
                n.trait_path.to_token_stream().to_string(),
            )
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
    where_clause
        .predicates
        .iter()
        .map(|p| p.to_token_stream().to_string())
        .collect()
}

/// `from -> to: edge`, by node position, sorted.
fn edges(g: &Graph) -> Vec<String> {
    let mut out: Vec<String> = decompose(g)
        .1
        .iter()
        .map(|(a, b, e)| format!("{a} -> {b}: {e:?}"))
        .collect();
    out.sort();
    out
}

#[test]
fn path_key_compares_segment_names_only() {
    assert!(key(parse_quote!(Parse<A>)) == key(parse_quote!(Parse<B>)));
    assert!(key(parse_quote!(Parse<A>)) == key(parse_quote!(Parse)));
    assert_eq!(
        hash_of(&key(parse_quote!(m::Parse<A>))),
        hash_of(&key(parse_quote!(m::Parse)))
    );
    // The leading `::` counts, and so does every prefix, `self::` too: `analyze_items` trims
    // `self::` from what it reads, not the key.
    assert!(key(parse_quote!(::m::Tr)) != key(parse_quote!(m::Tr)));
    assert!(key(parse_quote!(crate::m::Tr)) != key(parse_quote!(Tr)));
    assert!(key(parse_quote!(self::Tr)) != key(parse_quote!(Tr)));
    assert_eq!(
        key(parse_quote!(self::m::Tr<u8>)).to_string(),
        "self :: m :: Tr < u8 >"
    );
    let ident: syn::Ident = parse_quote!(Tr);
    assert!(PathKey::from(ident) == key(parse_quote!(Tr)));
    // Arguments are kept, only not compared.
    assert_eq!(
        key(parse_quote!(::syan::Parse<A>))
            .into_path()
            .to_token_stream()
            .to_string(),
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
    assert_eq!(path.to_token_stream().to_string(), "Other < u8 >");
    let mut k = key(parse_quote!(Tr));
    k.as_mut().leading_colon = Some(Default::default());
    assert!(k == key(parse_quote!(::Tr)));
}

/// `analyze_items` trims `self::` from the listed traits too, so `self::Tr` lists `Tr`.
#[test]
fn a_listed_trait_is_trimmed_of_self() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for A where B: self::Tr {}
            impl self::Tr for B {}
        }
    };
    let g = graph(&m, &[parse_quote!(self::Tr)]);
    assert_eq!(
        nodes(&g),
        vec![("A".into(), "Tr".into()), ("B".into(), "Tr".into())]
    );
    assert_eq!(
        edges(&g),
        vec![r#"0 -> 1: BoundEdge { kind: Direct, args: [] }"#]
    );
}

#[test]
fn one_node_per_type_and_trait() {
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
        vec![
            ("A".into(), "Eval".into()),
            ("A".into(), "Size".into()),
            ("B".into(), "Eval".into()),
        ]
    );
}

/// `A: Eval` needs `B: Eval`, which needs nothing; `B: Size` needs `A: Size`, which needs nothing.
/// Over types alone this is a cycle `A <-> B`; over (type, trait) nodes it is none.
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
        vec![
            ("A".into(), "Eval".into()),
            ("B".into(), "Eval".into()),
            ("B".into(), "Size".into()),
            ("A".into(), "Size".into()),
        ]
    );
    assert_eq!(
        edges(&g),
        vec![
            r#"0 -> 1: BoundEdge { kind: Direct, args: [] }"#,
            r#"2 -> 3: BoundEdge { kind: Direct, args: [] }"#,
        ]
    );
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
        edges(&g),
        vec![
            r#"0 -> 1: BoundEdge { kind: Direct, args: ["T"] }"#,
            r#"1 -> 0: BoundEdge { kind: Direct, args: ["U"] }"#,
        ]
    );
    assert_eq!(cyclic_components(&g), vec![vec![0, 1]]);
}

#[test]
fn edges_give_the_targets_parameters_their_arguments() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<S, A> Parse<A> for Expr<S>
            where
                Stmt<S>: Parse<A>,
                Vec<Box<Stmt<S>>>: Parse<Vec<A>>,
            {}
            impl<S, A> Parse<A> for Stmt<S> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Parse)]);
    assert_eq!(
        edges(&g),
        vec![
            r#"0 -> 1: BoundEdge { kind: Direct, args: ["S", "A"] }"#,
            r#"0 -> 1: BoundEdge { kind: Peeled(Vec < Box < Stmt < S > > >), args: ["S", "Vec < A >"] }"#,
        ]
    );
    assert!(premises(&g, 0).is_empty());
}

/// A bound reaches every node it names: `Wrap<Stmt>: Tr`, where `Wrap` is a node too, is a direct
/// edge to `Wrap` and a peeled one to `Stmt`. A node off every cycle is still reached.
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
        edges(&g),
        vec![
            r#"0 -> 1: BoundEdge { kind: Direct, args: ["Stmt"] }"#,
            r#"0 -> 2: BoundEdge { kind: Peeled(Wrap < Stmt >), args: [] }"#,
            r#"0 -> 3: BoundEdge { kind: Direct, args: [] }"#,
        ]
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
        edges(&g),
        vec![r#"0 -> 1: BoundEdge { kind: Peeled(Vec < Stmt >), args: [] }"#]
    );
    assert_eq!(premises(&g, 0), vec!["Vec < Stmt > : Eval"]);
}

#[test]
fn a_predicate_is_split_into_edge_and_premise() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<T> Tr for Expr where Stmt: Tr + Clone + Other<T>, Stmt: Tr {}
            impl Tr for Stmt {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(premises(&g, 0), vec!["Stmt : Clone + Other < T >"]);
    // The repeated `Stmt: Tr` gives one edge.
    assert_eq!(
        edges(&g),
        vec![r#"0 -> 1: BoundEdge { kind: Direct, args: [] }"#]
    );
}

#[test]
fn bounds_that_reach_no_node_are_premises() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<'a, 'b, T, Stmt> Tr for Expr<'a, T, Stmt>
            where
                'a: 'b,
                Self: Tr,
                Self::Out: Tr,
                T: Tr,
                Stmt: Tr,
                for<'x> Leaf: Tr,
                Leaf: for<'x> Tr,
                (Leaf, u8): Tr,
                &'a Leaf: Tr,
                Leaf: ?Sized,
                <Leaf as Other>::Out: Tr,
                Leaf: Unlisted,
            {}
            impl Tr for Leaf {}
            impl Tr for Stmt {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        premises(&g, 0),
        vec![
            "'a : 'b",
            "Self : Tr",
            "Self :: Out : Tr",
            "T : Tr",
            "Stmt : Tr",
            "for < 'x > Leaf : Tr",
            "Leaf : for < 'x > Tr",
            "(Leaf , u8) : Tr",
            "& 'a Leaf : Tr",
            "Leaf : ? Sized",
            "< Leaf as Other > :: Out : Tr",
            "Leaf : Unlisted",
        ]
    );
    assert!(edges(&g).is_empty());
}

/// Types and traits are matched by full path; only a leading `self::` is ignored, and it is
/// trimmed in what the graph holds.
#[test]
fn paths_are_matched_in_full() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl crate::m::Tr for Expr
            where
                crate::other::Stmt: crate::m::Tr,
                self::Stmt: crate::m::Tr,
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
        vec![
            ("Expr".into(), "crate :: m :: Tr".into()),
            ("Stmt".into(), "crate :: m :: Tr".into()),
            ("crate :: m :: Stmt".into(), "crate :: m :: Tr".into()),
        ]
    );
    assert_eq!(
        edges(&g),
        vec![
            r#"0 -> 1: BoundEdge { kind: Direct, args: [] }"#,
            r#"0 -> 2: BoundEdge { kind: Direct, args: [] }"#,
        ]
    );
    assert_eq!(
        premises(&g, 0),
        vec![
            "crate :: other :: Stmt : crate :: m :: Tr",
            "Leaf : Tr",
            "Leaf : Clone",
        ]
    );
}

#[test]
fn premises_hold_no_bound_that_made_an_edge() {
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
        vec![
            "Box < Expr > : Send",
            "crate :: lexer :: Integer : Parse < A >",
            "A : Clone",
        ]
    );
    assert_eq!(premises(&g, 1), vec!["A : Default"]);
    for p in premises(&g, 0).iter().chain(&premises(&g, 1)) {
        assert!(!p.starts_with("Box < Expr > : Parse"), "{p}");
        assert!(!p.starts_with("Vec < Stmt >"), "{p}");
        assert!(!p.starts_with("Stmt"), "{p}");
        assert!(!p.starts_with("Expr"), "{p}");
    }
    assert_eq!(
        edges(&g),
        vec![
            r#"0 -> 0: BoundEdge { kind: Peeled(Box < Expr >), args: ["A"] }"#,
            r#"0 -> 1: BoundEdge { kind: Direct, args: ["A"] }"#,
            r#"0 -> 1: BoundEdge { kind: Direct, args: ["u8"] }"#,
            r#"0 -> 1: BoundEdge { kind: Peeled(Vec < Stmt >), args: ["A"] }"#,
            r#"1 -> 0: BoundEdge { kind: Direct, args: ["A"] }"#,
        ]
    );
}

#[test]
fn two_impls_with_one_key_are_one_node() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr<u8> for X where u8: Clone, Y: Tr<u8> {}
            impl Tr<u16> for X where u16: Clone, Y: Tr<u16> {}
            impl<T> Tr<T> for Y {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        nodes(&g),
        vec![
            ("X".into(), "Tr < u8 >".into()),
            ("Y".into(), "Tr < T >".into())
        ]
    );
    assert_eq!(premises(&g, 0), vec!["u8 : Clone", "u16 : Clone"]);
    assert_eq!(edges(&g).len(), 2);
}

/// The node holds the impl's header: its generic parameters (inline bounds kept), self type and
/// trait, arguments and all.
#[test]
fn a_node_holds_its_impls_header() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<'a, S: Clone, const N: usize> self::Parse<&'a [S; N]> for crate::ast::Expr<'a, S> {}
        }
    };
    let g = graph(&m, &[parse_quote!(Parse)]);
    let node = &decompose(&g).0[0];
    assert_eq!(
        node.generics.to_token_stream().to_string(),
        "< 'a , S : Clone , const N : usize >"
    );
    assert!(node.generics.where_clause.is_none());
    assert_eq!(
        node.ty.to_token_stream().to_string(),
        "crate :: ast :: Expr < 'a , S >"
    );
    assert_eq!(
        node.trait_path.to_token_stream().to_string(),
        "Parse < & 'a [S ; N] >"
    );
}

/// An edge holds one argument per generic parameter of its target, lifetimes and consts too. A
/// lifetime the target's header leaves free is `'_`.
#[test]
fn edge_arguments_cover_every_parameter() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl<'x, T> Tr<T> for Expr<'x> where Arr<'x, Vec<T>, 4>: Tr<Vec<T>>, Leaf: Tr<T> {}
            impl<'a, U, const N: usize> Tr<U> for Arr<'a, U, N> {}
            impl<'free, U> Tr<U> for Leaf {}
        }
    };
    let g = graph(&m, &[parse_quote!(Tr)]);
    assert_eq!(
        edges(&g),
        vec![
            r#"0 -> 1: BoundEdge { kind: Direct, args: ["'x", "Vec < T >", "4"] }"#,
            r#"0 -> 2: BoundEdge { kind: Direct, args: ["'_", "T"] }"#,
        ]
    );
}

/// A bound reaches a node only when the node's header matches it: `Stmt<u8>: Tr` does not reach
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
    assert_eq!(
        edges(&g),
        vec![r#"0 -> 1: BoundEdge { kind: Direct, args: [] }"#]
    );
    assert_eq!(
        premises(&g, 0),
        vec!["Stmt < u8 > : Tr", "Pair < u8 , u16 > : Tr"]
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
        vec![("Expr".into(), "Tr".into())]
    );
}

/// Trimming `self::` from a qualified path trims it from the trait, and keeps the path's split
/// between trait and projection: `<Stmt as self::Other>::Out` is `<Stmt as Other>::Out`.
#[test]
fn self_is_trimmed_from_the_trait_of_a_qualified_path() {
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
        node.generics.params.to_token_stream().to_string(),
        "T : Iterator < Item = < Stmt as Other > :: Out >"
    );
    assert_eq!(
        node.ty.to_token_stream().to_string(),
        "Expr < T , { < Leaf as Other > :: N } >"
    );
    assert_eq!(
        premises(&g, 0),
        vec![
            "< Stmt as Other > :: Out : Clone",
            "< Stmt as a :: Other > :: Out : Clone",
            "< Stmt > :: Out : Clone",
        ]
    );
}
