//! Unit tests of `analyze_items` and `PathKey`.

use super::{analyze_items, Graph, PathKey};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use syn::{parse_quote, Path};
use template_quote::ToTokens;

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

/// `(ident, trait)` of each node, in order.
fn nodes(g: &Graph) -> Vec<(String, String)> {
    crate::graph::decompose(g)
        .0
        .iter()
        .map(|n| (n.ident.to_string(), n.trait_path.to_string()))
        .collect()
}

/// The premises of the node at `i`, as token strings.
fn premises(g: &Graph, i: usize) -> Vec<String> {
    crate::graph::decompose(g).0[i]
        .premises
        .iter()
        .map(|p| p.to_token_stream().to_string())
        .collect()
}

/// `from -> to: edge`, by node position, sorted.
fn edges(g: &Graph) -> Vec<String> {
    let mut out: Vec<String> = crate::graph::decompose(g)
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
    // The leading `::` counts, and so does any prefix but `self::`.
    assert!(key(parse_quote!(::m::Tr)) != key(parse_quote!(m::Tr)));
    assert!(key(parse_quote!(crate::m::Tr)) != key(parse_quote!(Tr)));
    assert!(key(parse_quote!(self::Tr)) == key(parse_quote!(Tr)));
    assert!(key(parse_quote!(self::m::Tr)) == key(parse_quote!(m::Tr)));
    assert_eq!(
        key(parse_quote!(self::m::Tr<u8>)).to_string(),
        "m :: Tr < u8 >"
    );
    // `self` alone is not a prefix.
    assert_eq!(key(parse_quote!(self)).to_string(), "self");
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
            r#"0 -> 1: BoundEdge { kind: Direct(), trait_args: "" }"#,
            r#"2 -> 3: BoundEdge { kind: Direct(), trait_args: "" }"#,
        ]
    );
    assert!(crate::graph::cyclic_components(&g).is_empty());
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
            r#"0 -> 1: BoundEdge { kind: Direct(), trait_args: "< T >" }"#,
            r#"1 -> 0: BoundEdge { kind: Direct(), trait_args: "< U >" }"#,
        ]
    );
    assert_eq!(crate::graph::cyclic_components(&g), vec![vec![0, 1]]);
}

#[test]
fn direct_and_peeled_edges_keep_the_arguments() {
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
            r#"0 -> 1: BoundEdge { kind: Direct(< S >), trait_args: "< A >" }"#,
            r#"0 -> 1: BoundEdge { kind: Peeled(Vec < Box < Stmt < S > > >), trait_args: "< Vec < A > >" }"#,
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
            r#"0 -> 1: BoundEdge { kind: Direct(< Stmt >), trait_args: "" }"#,
            r#"0 -> 2: BoundEdge { kind: Peeled(Wrap < Stmt >), trait_args: "" }"#,
            r#"0 -> 3: BoundEdge { kind: Direct(), trait_args: "" }"#,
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
        vec![r#"0 -> 1: BoundEdge { kind: Peeled(Vec < Stmt >), trait_args: "" }"#]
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
        vec![r#"0 -> 1: BoundEdge { kind: Direct(), trait_args: "" }"#]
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
            ("Stmt".into(), "crate :: m :: Tr".into()),
        ]
    );
    assert_eq!(
        edges(&g),
        vec![
            r#"0 -> 1: BoundEdge { kind: Direct(), trait_args: "" }"#,
            r#"0 -> 2: BoundEdge { kind: Direct(), trait_args: "" }"#,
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
            r#"0 -> 0: BoundEdge { kind: Peeled(Box < Expr >), trait_args: "< A >" }"#,
            r#"0 -> 1: BoundEdge { kind: Direct(), trait_args: "< A >" }"#,
            r#"0 -> 1: BoundEdge { kind: Direct(), trait_args: "< u8 >" }"#,
            r#"0 -> 1: BoundEdge { kind: Peeled(Vec < Stmt >), trait_args: "< A >" }"#,
            r#"1 -> 0: BoundEdge { kind: Direct(), trait_args: "< A >" }"#,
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
