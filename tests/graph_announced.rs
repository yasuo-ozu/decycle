//! `decycle::analysis::analyze_announced`: the graph of `analyze_items`, with each bound followed
//! through the impls of the module, the rules of the traits and the impls of announced types, the
//! way `#[decycle(flatten_bounds)]` follows it.

use decycle::analysis::safegraph::graph::Graph as _;
use decycle::analysis::{
    analyze_announced, Announced, AnnouncedTrait, AnnouncedType, Graph, ObligationNode, PathKey,
    Rule,
};
use quote::{quote, ToTokens};
use std::collections::{HashMap, HashSet};
use syn::{parse_quote, Ident, Path};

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

/// The strongly connected components on a cycle, by node position, each sorted.
fn cycles(g: &Graph) -> Vec<Vec<usize>> {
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

fn tokens(t: &impl ToTokens) -> String {
    t.to_token_stream().to_string()
}

/// Each node in order, as `in_module = true ty : trait`, its binder before the type.
fn nodes(g: &Graph) -> Vec<String> {
    decompose(g)
        .0
        .iter()
        .map(|n| {
            let binder = n.binder.as_ref().map_or(String::new(), |b| tokens(b) + " ");
            format!(
                "in_module = {} {binder}{} : {}",
                n.in_module,
                tokens(&n.ty),
                tokens(&n.trait_path)
            )
        })
        .collect()
}

/// Each edge as `from -> to`, sorted.
fn edges(g: &Graph) -> Vec<String> {
    let mut edges = decompose(g).1;
    edges.sort_unstable();
    edges.iter().map(|(a, b)| format!("{a} -> {b}")).collect()
}

/// The where clause of the node at `i`: the premises of an `in_module = true` node (`None` when
/// there are none), the leaves of an `in_module = false` one (an empty where clause when there are
/// none, and `None`, here `["?"]`, when they are not known).
fn where_of(g: &Graph, i: usize) -> Vec<String> {
    let (nodes, _) = decompose(g);
    let Some(where_clause) = &nodes[i].generics.where_clause else {
        return if nodes[i].in_module {
            Vec::new()
        } else {
            strings(&["?"])
        };
    };
    assert!(
        !nodes[i].in_module || !where_clause.predicates.is_empty(),
        "an impl with no premises has no where clause"
    );
    where_clause.predicates.iter().map(tokens).collect()
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn traits(paths: &[Path]) -> HashSet<PathKey> {
    paths.iter().cloned().map(PathKey::from).collect()
}

fn items(module: &syn::ItemMod) -> &[syn::Item] {
    &module.content.as_ref().unwrap().1
}

fn graph_with(module: &syn::ItemMod, listed: &[Path], announced: &Announced) -> Graph {
    analyze_announced(items(module), &traits(listed), announced)
        .unwrap_or_else(|e| panic!("no graph: {e}"))
}

fn graph(module: &syn::ItemMod) -> Graph {
    graph_with(module, &[parse_quote!(Tr)], &Announced::default())
}

fn ident(name: &str) -> Ident {
    quote::format_ident!("{}", name)
}

/// `Tr` with the rules `rules`.
fn with_rules(rules: impl ToTokens) -> Announced {
    let rules = Rule::parse(rules.to_token_stream(), &Default::default()).unwrap();
    Announced::new(
        vec![AnnouncedTrait::new(ident("Tr"), ident("Tr"), rules)],
        Vec::new(),
    )
}

// ----- the six cases -----------------------------------------------------------------------------

/// Case 1: a generic wrapper in the module. `Wrap<Stmt>: Tr` reaches `Wrap`'s impl, which fills in
/// `Stmt: Tr`: trimmed, an edge to `Stmt`'s node, so a cycle `Stmt -> Wrap<Stmt> -> Stmt`.
/// `Wrap`'s own node is off it.
#[test]
fn case_1_a_wrapper_in_the_module() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub trait Tr {}
            pub struct Wrap<T>(T);
            pub struct Stmt(Option<Box<Wrap<Stmt>>>);
            impl<T: Tr> Tr for Wrap<T> {}
            impl Tr for Stmt where Wrap<Stmt>: Tr {}
        }
    };
    let g = graph(&m);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Wrap < T > : Tr",
            "in_module = true Stmt : Tr",
            "in_module = false Wrap < Stmt > : Tr",
        ])
    );
    assert_eq!(edges(&g), strings(&["1 -> 2", "2 -> 0", "2 -> 1"]));
    assert_eq!(cycles(&g), vec![vec![1, 2]]);
    // `Stmt: Sized`, from `T`, holds: `Stmt` is a struct of the module.
    assert!(where_of(&g, 2).is_empty());
}

/// Case 1 with `Wrap` outside the module: the rule of `Tr` for `Wrap<$t>` fills in `Stmt: Tr`.
#[test]
fn case_1_through_a_rule() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Stmt(Option<Box<Wrap<Stmt>>>);
            impl Tr for Stmt where Wrap<Stmt>: Tr {}
        }
    };
    let g = graph_with(
        &m,
        &[parse_quote!(Tr)],
        &with_rules(quote!((Wrap<$t:ty>) => { $t: Tr })),
    );
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Stmt : Tr",
            "in_module = false Wrap < Stmt > : Tr",
        ])
    );
    assert_eq!(edges(&g), strings(&["0 -> 1", "1 -> 0"]));
    assert_eq!(cycles(&g), vec![vec![0, 1]]);
}

/// Case 1 with `Wrap` an announced type: its announced impl fills in `Stmt: Tr`.
#[test]
fn case_1_through_an_announced_type() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Stmt(Option<Box<Wrap<Stmt>>>);
            impl Tr for Stmt where Wrap<Stmt>: Tr {}
        }
    };
    let announced = Announced::new(
        vec![AnnouncedTrait::new(ident("Tr"), ident("Tr"), Vec::new())],
        vec![AnnouncedType::new(
            ident("Wrap"),
            vec![parse_quote!(
                impl<T: Tr> Tr for Wrap<T> {}
            )],
        )],
    );
    let g = graph_with(&m, &[parse_quote!(Tr)], &announced);
    assert_eq!(edges(&g), strings(&["0 -> 1", "1 -> 0"]));
    assert_eq!(cycles(&g), vec![vec![0, 1]]);
}

/// Case 2: the wrapper needs `T: Clone`. Filled in, `Stmt: Clone` is a leaf of `Wrap<Stmt>: Tr`:
/// no cycle.
#[test]
fn case_2_a_leaf_on_another_trait() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub trait Tr {}
            pub struct Wrap<T>(T);
            pub struct Stmt(Option<Box<Wrap<Stmt>>>);
            impl<T: Clone> Tr for Wrap<T> {}
            impl Tr for Stmt where Wrap<Stmt>: Tr {}
        }
    };
    let g = graph(&m);
    assert_eq!(edges(&g), strings(&["1 -> 2", "2 -> 0"]));
    assert!(cycles(&g).is_empty());
    assert_eq!(where_of(&g, 2), strings(&["Stmt : Clone"]));
    // An `in_module = true` node keeps its premises only.
    assert!(where_of(&g, 0).is_empty());
}

/// Case 3a: `Pair<T, u8>` needs only `u8: Tr`: no cycle through `T`.
#[test]
fn case_3a_no_cycle_through_the_parameter() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Pair<T, U>(T, U);
            pub struct Stmt(Option<Box<Pair<Stmt, u8>>>);
            impl Tr for u8 {}
            impl<T> Tr for Pair<T, u8> where u8: Tr {}
            impl Tr for Stmt where Pair<Stmt, u8>: Tr {}
        }
    };
    let g = graph(&m);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true u8 : Tr",
            "in_module = true Pair < T , u8 > : Tr",
            "in_module = true Stmt : Tr",
            "in_module = false Pair < Stmt , u8 > : Tr",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["1 -> 0", "2 -> 3", "3 -> 0", "3 -> 1"])
    );
    assert!(cycles(&g).is_empty());
}

/// Case 3b: `Pair<T: Tr, u8>` fills in `Stmt: Tr` and `u8: Tr`: a cycle through `T`, with
/// `u8: Tr` off it.
#[test]
fn case_3b_a_cycle_through_the_parameter() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Pair<T, U>(T, U);
            pub struct Stmt(Option<Box<Pair<Stmt, u8>>>);
            impl Tr for u8 {}
            impl<T: Tr> Tr for Pair<T, u8> where u8: Tr {}
            impl Tr for Stmt where Pair<Stmt, u8>: Tr {}
        }
    };
    let g = graph(&m);
    assert_eq!(
        edges(&g),
        strings(&["1 -> 0", "2 -> 3", "3 -> 0", "3 -> 1", "3 -> 2"])
    );
    assert_eq!(cycles(&g), vec![vec![2, 3]]);
}

/// Case 4: one generic impl used twice. Only the `Wrap<Stmt>` use is on the cycle.
#[test]
fn case_4_only_one_use_is_on_the_cycle() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Wrap<T>(T);
            pub struct Stmt(Option<Box<Wrap<Stmt>>>, Wrap<u8>);
            impl Tr for u8 {}
            impl<T: Tr> Tr for Wrap<T> {}
            impl Tr for Stmt where Wrap<Stmt>: Tr, Wrap<u8>: Tr {}
        }
    };
    let g = graph(&m);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true u8 : Tr",
            "in_module = true Wrap < T > : Tr",
            "in_module = true Stmt : Tr",
            "in_module = false Wrap < Stmt > : Tr",
            "in_module = false Wrap < u8 > : Tr",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["2 -> 3", "2 -> 4", "3 -> 1", "3 -> 2", "4 -> 0", "4 -> 1"])
    );
    assert_eq!(cycles(&g), vec![vec![2, 3]]);
}

/// Case 5: `A: Tr<V>` is more general than `impl<T> Tr<Vec<T>> for A`: it gets the edge, and
/// nothing filled in, so what it needs is not known (its where clause is `None`).
/// `X: Tr<Vec<T>>` is an instance of `impl<V> Tr<V> for X`, which fills in `A: Tr<Vec<T>>`, `A`'s
/// own header. A cycle.
#[test]
fn case_5_a_more_general_bound() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct X(Option<Box<A>>);
            pub struct A(Option<Box<X>>);
            impl<V> Tr<V> for X where A: Tr<V> {}
            impl<T> Tr<Vec<T>> for A where X: Tr<Vec<T>> {}
        }
    };
    let g = graph(&m);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true X : Tr < V >",
            "in_module = true A : Tr < Vec < T > >",
            "in_module = false A : Tr < V >",
            "in_module = false X : Tr < Vec < T > >",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["0 -> 2", "1 -> 3", "2 -> 1", "3 -> 0", "3 -> 1"])
    );
    assert_eq!(cycles(&g), vec![vec![0, 1, 2, 3]]);
    assert_eq!(where_of(&g, 2), strings(&["?"]));
    // `Vec<T>: Sized` and `T: Sized` hold.
    assert!(where_of(&g, 3).is_empty());
}

/// Case 6: `G<T>` needs `G<W<T>>`: a bound that grows without end is an error.
#[test]
fn case_6_a_growing_bound_is_an_error() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct G<T>(T);
            pub struct W<T>(T);
            impl Tr for u8 {}
            impl<T> Tr for G<T> where G<W<T>>: Tr {}
        }
    };
    let Err(error) =
        analyze_announced(items(&m), &traits(&[parse_quote!(Tr)]), &Default::default())
    else {
        panic!("an error");
    };
    let message = error.to_string();
    assert!(
        message.starts_with("decycle: `G<W<W<W<W<W<W<W<W<T>>>>>>>>>: Tr` grows without end"),
        "{message}"
    );
    assert!(message.contains("= help: a bound that comes back on a bigger type"));
}

// ----- rules and announced impls ------------------------------------------------------------------

/// A rule follows a bound on a type that is not a path, and fills in its predicates, with the
/// lifetime bounds beside them as leaves.
#[test]
fn a_rule_follows_a_tuple_and_keeps_its_lifetime_bounds() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Stmt(Option<Box<(Stmt, u8)>>);
            impl Tr for u8 {}
            impl Tr for Stmt where (Stmt, u8): Tr {}
        }
    };
    let g = graph_with(
        &m,
        &[parse_quote!(Tr)],
        &with_rules(quote!((($a:ty, $b:ty)) => { $a: Tr, $b: Tr, $a: 'static })),
    );
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true u8 : Tr",
            "in_module = true Stmt : Tr",
            "in_module = false (Stmt , u8) : Tr",
        ])
    );
    assert_eq!(edges(&g), strings(&["1 -> 2", "2 -> 0", "2 -> 1"]));
    assert_eq!(where_of(&g, 2), strings(&["Stmt : 'static"]));
}

/// The first rule that matches is followed, before any announced impl; a bound that no impl, rule
/// or announced impl matches is a premise, as is a bound on another trait.
#[test]
fn rules_come_before_announced_impls_and_the_rest_is_premises() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Stmt;
            impl Tr for Stmt where Wrap<Stmt>: Tr, Other<Stmt>: Tr, Stmt: Clone {}
        }
    };
    let mut announced = with_rules(quote!((Wrap<$t:ty>) => { $t: Tr }));
    announced.types.push(AnnouncedType::new(
        ident("Wrap"),
        vec![parse_quote!(
            impl<T: Clone> Tr for Wrap<T> {}
        )],
    ));
    let g = graph_with(&m, &[parse_quote!(Tr)], &announced);
    assert_eq!(edges(&g), strings(&["0 -> 1", "1 -> 0"]));
    assert_eq!(
        where_of(&g, 0),
        strings(&["Other < Stmt > : Tr", "Stmt : Clone"])
    );
}

/// An announced impl names the trait by its definition's name (`Count`), which the module lists
/// by its own path. The predicate it fills in is spelled with that path.
#[test]
fn an_announced_impl_is_spelled_with_the_listed_path() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Stmt(Option<Box<Wrap<Stmt>>>);
            impl crate::m::Cnt for Stmt where Wrap<Stmt>: crate::m::Cnt {}
        }
    };
    let announced = Announced::new(
        vec![AnnouncedTrait::new(
            ident("Cnt"),
            ident("Count"),
            Vec::new(),
        )],
        vec![AnnouncedType::new(
            ident("Wrap"),
            vec![parse_quote!(
                impl<T: Count> Count for Wrap<T> {}
            )],
        )],
    );
    let g = graph_with(&m, &[parse_quote!(crate::m::Cnt)], &announced);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Stmt : crate :: m :: Cnt",
            "in_module = false Wrap < Stmt > : crate :: m :: Cnt",
        ])
    );
    assert_eq!(cycles(&g), vec![vec![0, 1]]);
}

// ----- the nodes --------------------------------------------------------------------------------

/// A filled-in predicate that nothing matches is a leaf of the node that needs it; one that
/// something matches is a node of its own.
#[test]
fn leaves_are_stored_in_the_node_that_needs_them() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Wrap<T>(T);
            pub struct Pair<A, B>(A, B);
            pub struct Stmt;
            impl<T: Tr + Clone, U: Tr> Tr for Pair<T, U> where Wrap<T>: Tr {}
            impl<T: Default> Tr for Wrap<T> {}
            impl Tr for Stmt where Pair<Stmt, Leaf>: Tr {}
        }
    };
    let g = graph(&m);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Pair < T , U > : Tr",
            "in_module = true Wrap < T > : Tr",
            "in_module = true Stmt : Tr",
            "in_module = false Wrap < T > : Tr",
            "in_module = false Pair < Stmt , Leaf > : Tr",
            "in_module = false Wrap < Stmt > : Tr",
        ])
    );
    // `Leaf: Tr` matches nothing: a leaf, as is `Leaf: Sized`, on a type of another module.
    assert_eq!(
        where_of(&g, 4),
        strings(&[
            "Stmt : Clone",
            "Leaf : Tr",
            "Leaf : :: core :: marker :: Sized"
        ])
    );
    assert_eq!(where_of(&g, 5), strings(&["Stmt : Default"]));
    // In `Pair`'s own impl, `T: Default` is in terms of its `T`.
    assert_eq!(where_of(&g, 3), strings(&["T : Default"]));
    assert_eq!(
        edges(&g),
        strings(&["0 -> 3", "2 -> 4", "3 -> 1", "4 -> 0", "4 -> 2", "4 -> 5", "5 -> 1"])
    );
}

/// A filled-in bound spelled as an impl's header is trimmed; one with leaves is kept.
#[test]
fn a_node_spelled_as_the_header_it_reaches_is_trimmed() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Wrap<T>(T);
            pub struct Stmt;
            pub struct Expr;
            impl<T: Tr> Tr for Wrap<T> {}
            impl Tr for Stmt where Wrap<Expr>: Tr {}
            impl Tr for Expr where Stmt: Tr {}
        }
    };
    let g = graph(&m);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Wrap < T > : Tr",
            "in_module = true Stmt : Tr",
            "in_module = true Expr : Tr",
            "in_module = false Wrap < Expr > : Tr",
        ])
    );
    // `Expr: Tr`, filled in, and `Stmt: Tr`, written, are trimmed into their impls' nodes.
    assert_eq!(
        edges(&g),
        strings(&["1 -> 3", "2 -> 1", "3 -> 0", "3 -> 2"])
    );
    assert_eq!(cycles(&g), vec![vec![1, 2, 3]]);
}

/// `Self` in a bound is the impl's type, in the bounded type and in the trait's arguments.
#[test]
fn self_in_a_bound_is_the_impls_type() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Wrap<T>(T);
            pub struct List;
            impl<T: Tr> Tr for Wrap<T> {}
            impl Tr for List where Wrap<Self>: Tr, Self: Tr {}
        }
    };
    let g = graph(&m);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Wrap < T > : Tr",
            "in_module = true List : Tr",
            "in_module = false Wrap < List > : Tr",
        ])
    );
    // `Self: Tr` is the impl's own header: a self-loop.
    assert_eq!(
        edges(&g),
        strings(&["1 -> 1", "1 -> 2", "2 -> 0", "2 -> 1"])
    );
}

/// A bound under `for<..>` holds it, and is never trimmed. A predicate it fills in that names one
/// of its lifetimes is under it too: a leaf `for<'r> &'r u8: Show`.
#[test]
fn a_bound_under_for_holds_its_binder() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct List;
            pub struct Sub<'r>(&'r u8);
            impl<A> Tr<A> for List where for<'r> Sub<'r>: Tr<A> {}
            impl<'r, A> Tr<A> for Sub<'r> where List: Tr<A>, &'r u8: Show {}
        }
    };
    let g = graph(&m);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true List : Tr < A >",
            "in_module = true Sub < 'r > : Tr < A >",
            "in_module = false for < 'r > Sub < 'r > : Tr < A >",
            "in_module = false List : Tr < A >",
            "in_module = false for < 'r1 > Sub < 'r1 > : Tr < A >",
        ])
    );
    assert_eq!(where_of(&g, 2), strings(&["for < 'r > & 'r u8 : Show"]));
    assert_eq!(where_of(&g, 1), strings(&["& 'r u8 : Show"]));
    // In `Sub`'s impl, which has a `'r`, the `for<'r>` it fills in is renamed.
    assert_eq!(where_of(&g, 4), strings(&["for < 'r1 > & 'r1 u8 : Show"]));
    assert_eq!(
        edges(&g),
        strings(&["0 -> 2", "1 -> 3", "2 -> 0", "2 -> 1", "3 -> 0", "3 -> 4", "4 -> 1", "4 -> 3"])
    );
    assert_eq!(cycles(&g), vec![vec![0, 1, 2, 3, 4]]);
}

/// The bounds of one impl may reach at most 1000 obligations.
#[test]
fn more_than_1000_obligations_is_an_error() {
    // `P<P<L0, L1>, P<L2, L3>>` and so on: 255 obligations for 128 leaves.
    fn tree(lo: usize, hi: usize) -> syn::Type {
        if hi - lo == 1 {
            let leaf = ident(&format!("L{lo}"));
            return parse_quote!(#leaf);
        }
        let mid = (lo + hi) / 2;
        let (a, b) = (tree(lo, mid), tree(mid, hi));
        parse_quote!(P<#a, #b>)
    }
    let bounds = (0..8).map(|k| tree(k * 128, (k + 1) * 128));
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Stmt;
            impl Tr for Stmt where #(#bounds: Tr),* {}
        }
    };
    let Err(error) = analyze_announced(
        items(&m),
        &traits(&[parse_quote!(Tr)]),
        &with_rules(quote!((P<$a:ty, $b:ty>) => { $a: Tr, $b: Tr })),
    ) else {
        panic!("an error");
    };
    assert!(
        error
            .to_string()
            .starts_with("decycle: the bounds of this impl reach more than 1000 obligations"),
        "{error}"
    );
}

/// Only the impls of listed traits, for path types, are `in_module = true` nodes, as in
/// `analyze_items`, and a bound on a trait that is not listed is a premise.
#[test]
fn only_listed_traits_take_part() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Stmt;
            impl Other for Stmt {}
            impl<T> Tr for T {}
            impl Tr for Stmt where Stmt: Other {}
        }
    };
    let g = graph(&m);
    assert_eq!(nodes(&g), strings(&["in_module = true Stmt : Tr"]));
    assert_eq!(where_of(&g, 0), strings(&["Stmt : Other"]));
    assert!(edges(&g).is_empty());
}

/// The example of the `decycle::analysis` module doc.
#[test]
fn the_doc_example() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Wrap<T>(T);
            pub struct Pair<T>(T);
            pub struct Stmt;
            impl<T: Tr> Tr for Wrap<T> {}
            impl<T: Clone> Tr for Pair<T> {}
            impl Tr for Stmt where Wrap<Stmt>: Tr, Pair<Stmt>: Tr {}
        }
    };
    let g = graph(&m);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Wrap < T > : Tr",
            "in_module = true Pair < T > : Tr",
            "in_module = true Stmt : Tr",
            "in_module = false Wrap < Stmt > : Tr",
            "in_module = false Pair < Stmt > : Tr",
        ])
    );
    assert_eq!(
        edges(&g),
        strings(&["2 -> 3", "2 -> 4", "3 -> 0", "3 -> 2", "4 -> 1"])
    );
    assert_eq!(where_of(&g, 4), strings(&["Stmt : Clone"]));
    assert_eq!(cycles(&g), vec![vec![2, 3]]);
}

// ----- what a node cannot say --------------------------------------------------------------------

/// Two impls that one bound matches, one for each `#[cfg]`: the graph is built without evaluating
/// `#[cfg]`, so it cannot tell which one exists. Before, it filled in the first one, here the one
/// that is not compiled, and the rewrite dropped the `Stmt<S>: Clone` of the other.
#[test]
fn two_impls_that_a_bound_matches_are_an_error() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Wrap<T>(T);
            pub struct Stmt<S>(S);
            #[cfg(any())]
            impl<T: Tr> Tr for Wrap<T> {}
            #[cfg(all())]
            impl<T: Tr + Clone> Tr for Wrap<T> {}
            impl<S> Tr for Stmt<S> where Wrap<Stmt<S>>: Tr {}
        }
    };
    let Err(error) =
        analyze_announced(items(&m), &traits(&[parse_quote!(Tr)]), &Default::default())
    else {
        panic!("an error");
    };
    assert_eq!(
        error.to_string(),
        "decycle: `Wrap<Stmt<S>>: Tr` matches two impls of the module, `impl<T: Tr> Tr for \
         Wrap<T>` and `impl<T: Tr + Clone> Tr for Wrap<T>`; the graph is built without evaluating \
         `#[cfg]`, so which of them exists is not known\n\n  = help: evaluate the `#[cfg]` of \
         the impls before building the graph, and give it only the impls that exist\n"
    );
}

/// A node whose proof leaves something out has the where clause `None`: its leaves are not known.
/// `T::Out: Clone` cannot be written once `T` is `Stmt<S>`. A node with no leaves has an empty
/// where clause.
#[test]
fn a_node_whose_proof_leaves_something_out_has_no_where_clause() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Wrap<T>(T);
            pub struct Pair<T>(T);
            pub struct Stmt<S>(S);
            impl<T: Tr> Tr for Wrap<T> where T::Out: Clone {}
            impl<T: Tr> Tr for Pair<T> {}
            impl<S> Tr for Stmt<S> where Wrap<Stmt<S>>: Tr, Pair<Stmt<S>>: Tr {}
        }
    };
    let g = graph(&m);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Wrap < T > : Tr",
            "in_module = true Pair < T > : Tr",
            "in_module = true Stmt < S > : Tr",
            "in_module = false Wrap < Stmt < S > > : Tr",
            "in_module = false Pair < Stmt < S > > : Tr",
        ])
    );
    assert_eq!(where_of(&g, 3), strings(&["?"]));
    let (nodes, _) = decompose(&g);
    let empty = nodes[4]
        .generics
        .where_clause
        .as_ref()
        .expect("a where clause");
    assert!(empty.predicates.is_empty());
}

/// An impl of the module for a type that is not a path (`(A, B)`) has no node, but fills in a
/// bound on such a type, as in the engine. Before, the bound was a leaf, and the cycle was not
/// seen.
#[test]
fn an_impl_with_no_node_fills_in_a_bound() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            pub struct Stmt(Option<Box<Expr>>);
            pub struct Expr(Stmt);
            impl<A: Tr, B: Tr> Tr for (A, B) {}
            impl Tr for Stmt where (Expr, u8): Tr {}
            impl Tr for Expr where Stmt: Tr {}
        }
    };
    let g = graph(&m);
    assert_eq!(
        nodes(&g),
        strings(&[
            "in_module = true Stmt : Tr",
            "in_module = true Expr : Tr",
            "in_module = false (Expr , u8) : Tr",
        ])
    );
    assert_eq!(edges(&g), strings(&["0 -> 2", "1 -> 0", "2 -> 1"]));
    assert_eq!(cycles(&g), vec![vec![0, 1, 2]]);
    assert_eq!(where_of(&g, 2), strings(&["u8 : Tr"]));
}
