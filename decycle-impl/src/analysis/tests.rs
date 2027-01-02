//! Unit tests of the obligation graph (`analyze_module`, `cyclic_subgraph`), and of `rebuild`
//! where an engine would hide its output.

use super::{analyze_module, cyclic_subgraph};
use crate::written::written;
use proc_macro2::Ident;
use safegraph::graph::Graph;
use safegraph::VecGraph;
use syn::parse_quote;

/// `(from, to)` pairs, sorted, so assertions do not depend on insertion order.
fn edges_of(g: &VecGraph<Ident, ()>) -> Vec<(String, String)> {
    let (nodes, edges) = crate::graph::decompose(g);
    let mut out: Vec<_> = edges
        .into_iter()
        .map(|(a, b, ())| (nodes[a].to_string(), nodes[b].to_string()))
        .collect();
    out.sort();
    out
}

fn edges(module: &syn::ItemMod) -> Vec<(String, String)> {
    edges_of(&analyze_module(module, &parse_quote!(::decycle)))
}

fn sorted_nodes(g: &VecGraph<Ident, ()>) -> Vec<String> {
    let mut v: Vec<String> = g.nodes().map(|n| n.to_string()).collect();
    v.sort();
    v
}

fn nodes(module: &syn::ItemMod) -> Vec<String> {
    sorted_nodes(&analyze_module(module, &parse_quote!(::decycle)))
}

#[test]
fn wrapped_and_direct_bounds_are_edges() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            pub trait Tr { fn f(&self); }
            pub enum Expr { A }
            pub enum Stmt { B }
            // Wrapped: the head is `Vec`, so `Stmt` is only reachable inside the arguments.
            impl Tr for Expr where Vec<Box<Stmt>>: Tr { fn f(&self) {} }
            // The bound names `Expr` outright.
            impl Tr for Stmt where Expr: Tr { fn f(&self) {} }
        }
    };
    assert_eq!(nodes(&m), vec!["Expr", "Stmt"]);
    assert_eq!(
        edges(&m),
        vec![
            ("Expr".into(), "Stmt".into()),
            ("Stmt".into(), "Expr".into()),
        ]
    );
}

#[test]
fn only_routed_traits_and_bare_spellings_count() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            pub trait Tr { fn f(&self); }
            pub trait Other { fn g(&self); }   // NOT routed
            pub enum Expr { A }
            pub enum Stmt { B }
            pub enum Leaf { C }
            impl Tr for Expr
            where
                Stmt: Tr,                 // routed + bare  -> edge
                Leaf: Other,              // not routed     -> no edge
                Stmt: ::other::Tr,        // qualified      -> opt-out, no edge
            { fn f(&self) {} }
            impl Tr for Stmt { fn f(&self) {} }
            impl Other for Leaf { fn g(&self) {} }   // Leaf is not a participant at all
        }
    };
    assert_eq!(
        nodes(&m),
        vec!["Expr", "Stmt"],
        "Leaf implements no routed trait"
    );
    assert_eq!(edges(&m), vec![("Expr".into(), "Stmt".into())]);
}

#[test]
fn self_and_impl_params_are_not_edges() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            pub trait Tr { fn f(&self); }
            pub struct A<T>(T);
            impl<T> Tr for A<T> where Self: Tr, T: Tr { fn f(&self) {} }
        }
    };
    assert_eq!(nodes(&m), vec!["A"]);
    assert!(
        edges(&m).is_empty(),
        "neither endpoint names another participant"
    );
}

#[test]
fn one_edge_per_pair_even_with_several_routed_traits() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle] pub trait P { fn p(&self); }
            #[decycle] pub trait U { fn u(&self); }
            pub enum Expr { A }
            pub enum Stmt { B }
            impl P for Expr where Stmt: P { fn p(&self) {} }
            impl U for Expr where Stmt: U { fn u(&self) {} }
            impl P for Stmt { fn p(&self) {} }
            impl U for Stmt { fn u(&self) {} }
        }
    };
    assert_eq!(edges(&m), vec![("Expr".into(), "Stmt".into())]);
}

#[test]
fn decycle_use_routes_a_foreign_trait() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            use ::somewhere::Tr;
            pub enum Expr { A }
            pub enum Stmt { B }
            impl Tr for Expr where Box<Stmt>: Tr { fn f(&self) {} }
            impl Tr for Stmt { fn f(&self) {} }
        }
    };
    assert_eq!(nodes(&m), vec!["Expr", "Stmt"]);
    assert_eq!(edges(&m), vec![("Expr".into(), "Stmt".into())]);
}

#[test]
fn empty_and_traitless_modules_are_empty_graphs() {
    let bodyless: syn::ItemMod = parse_quote!(
        mod ast;
    );
    assert!(nodes(&bodyless).is_empty());

    let no_traits: syn::ItemMod = parse_quote! {
        mod ast { pub enum Expr { A } impl Expr { fn f(&self) {} } }
    };
    assert!(nodes(&no_traits).is_empty());
}

/// The qualified spelling is the opt-out, so a module whose impls are all qualified has no
/// participants.
#[test]
fn a_fully_qualified_module_has_no_participants() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            use ::syan::decycle_traits::Parse;
            pub enum Expr<S> { Lit, Nest(Box<Stmt<S>>) }
            pub enum Stmt<S> { E(Box<Expr<S>>) }
            impl<S, A> ::syan::parse::parse::Parse<A> for Expr<S>
            where Box<Stmt<S>>: ::syan::parse::parse::Parse<A> {}
            impl<S, A> ::syan::parse::parse::Parse<A> for Stmt<S>
            where Box<Expr<S>>: ::syan::parse::parse::Parse<A> {}
        }
    };
    assert!(
        nodes(&m).is_empty(),
        "a qualified impl is deliberately not adopted, so it cannot make its self type a participant"
    );
}

#[test]
fn cyclic_subgraph_keeps_only_recursive_nodes() {
    // Expr <-> Stmt is a real cycle; Leaf is pointed at by Expr but points nowhere.
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle] pub trait Tr { fn f(&self); }
            pub enum Expr { A } pub enum Stmt { B } pub enum Leaf { C }
            impl Tr for Expr where Box<Stmt>: Tr, Leaf: Tr { fn f(&self) {} }
            impl Tr for Stmt where Expr: Tr { fn f(&self) {} }
            impl Tr for Leaf { fn f(&self) {} }
        }
    };
    let full = analyze_module(&m, &parse_quote!(::decycle));
    assert_eq!(sorted_nodes(&full), vec!["Expr", "Leaf", "Stmt"]);

    let cyc = cyclic_subgraph(&full);
    assert_eq!(
        sorted_nodes(&cyc),
        vec!["Expr", "Stmt"],
        "Leaf is referenced but not recursive"
    );
    // The Expr -> Leaf edge goes with it; Expr <-> Stmt survives.
    assert_eq!(cyc.len_edge(), 2);
}

#[test]
fn a_self_edge_is_a_cycle_of_one() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle] pub trait Tr { fn f(&self); }
            pub enum Expr { A }
            impl Tr for Expr where Box<Expr>: Tr { fn f(&self) {} }
        }
    };
    let cyc = cyclic_subgraph(&analyze_module(&m, &parse_quote!(::decycle)));
    assert_eq!(sorted_nodes(&cyc), vec!["Expr"]);
}

#[test]
fn a_lone_referenced_node_is_not_a_cycle() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle] pub trait Tr { fn f(&self); }
            pub enum A { X } pub enum B { Y }
            impl Tr for A where B: Tr { fn f(&self) {} }   // A -> B, no way back
            impl Tr for B { fn f(&self) {} }
        }
    };
    let cyc = cyclic_subgraph(&analyze_module(&m, &parse_quote!(::decycle)));
    assert!(sorted_nodes(&cyc).is_empty(), "a DAG has no cyclic nodes");
}

/// A bound on the impl's own type parameter `Stmt`, which shadows a participant, is no edge.
#[test]
fn own_type_param_shadowing_a_participant_is_not_an_edge() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            pub trait Tr { fn f(&self); }
            pub struct Stmt;
            pub struct Expr;
            impl Tr for Stmt { fn f(&self) {} }
            impl<Stmt> Tr for Expr where Stmt: Tr { fn f(&self) {} }
        }
    };
    assert_eq!(
        edges(&m),
        Vec::<(String, String)>::new(),
        "a bound on the impl's own type parameter is not a graph edge"
    );
    let cyc = cyclic_subgraph(&analyze_module(&m, &parse_quote!(::decycle)));
    let n: Vec<String> = cyc.nodes().map(|n| n.to_string()).collect();
    assert!(n.is_empty(), "no cycle: {n:?}");
}

/// Control: the same shape without the shadowing parameter is an edge.
#[test]
fn unshadowed_bound_of_the_same_shape_still_counts() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            pub trait Tr { fn f(&self); }
            pub struct Stmt;
            pub struct Expr;
            impl Tr for Stmt where Expr: Tr { fn f(&self) {} }
            impl Tr for Expr where Stmt: Tr { fn f(&self) {} }
        }
    };
    assert_eq!(
        edges(&m),
        vec![
            ("Expr".into(), "Stmt".into()),
            ("Stmt".into(), "Expr".into()),
        ]
    );
}

/// A bound on `Self` is no edge either.
#[test]
fn self_bound_is_not_an_edge() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            pub trait Tr { fn f(&self); }
            pub struct Expr;
            impl Tr for Expr where Self: Tr { fn f(&self) {} }
        }
    };
    assert_eq!(edges(&m), Vec::<(String, String)>::new());
}

/// A raw-identifier participant does not panic and keeps its raw spelling.
#[test]
fn raw_ident_participant_does_not_panic() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            pub trait Tr { fn f(&self); }
            pub struct r#loop;
            pub struct Expr;
            impl Tr for r#loop where Expr: Tr { fn f(&self) {} }
            impl Tr for Expr where r#loop: Tr { fn f(&self) {} }
        }
    };
    let g = analyze_module(&m, &parse_quote!(::decycle));
    let mut nodes: Vec<String> = g.nodes().map(|n| n.to_string()).collect();
    nodes.sort();
    assert_eq!(nodes, vec!["Expr", "r#loop"]);
    assert_eq!(
        edges_of(&g),
        vec![
            ("Expr".into(), "r#loop".into()),
            ("r#loop".into(), "Expr".into()),
        ]
    );
    let cyc = cyclic_subgraph(&g);
    let mut nodes: Vec<String> = cyc.nodes().map(|n| n.to_string()).collect();
    nodes.sort();
    assert_eq!(nodes, vec!["Expr", "r#loop"]);
}

/// A caller-built graph may hold two nodes of the same name. `cyclic_subgraph` keeps them apart.
#[test]
fn cyclic_subgraph_keeps_same_named_nodes_distinct() {
    use proc_macro2::Span;

    // a0 <-> b is a real cycle; a1 (same NAME as a0) is an isolated bystander.
    let mut g: VecGraph<Ident, ()> = VecGraph::default();
    g.scope_mut(|mut ctx| {
        let [a0, b, _a1] = ["A", "B", "A"].map(|name| {
            ctx.insert_node(Ident::new(name, Span::call_site()))
                .unwrap()
        });
        ctx.insert_edge((), [a0, b]).unwrap();
        ctx.insert_edge((), [b, a0]).unwrap();
    });

    let cyc = cyclic_subgraph(&g);
    let mut nodes: Vec<String> = cyc.nodes().map(|n| n.to_string()).collect();
    nodes.sort();
    assert_eq!(nodes, vec!["A", "B"], "only the cycling A survives, once");
    assert_eq!(
        edges_of(&cyc),
        vec![("A".into(), "B".into()), ("B".into(), "A".into())]
    );
}

/// `Expr: Tr` needs `Wrap<Stmt>: Tr`, then `Stmt: Tr`, `Wrap<Expr>: Tr` and `Expr: Tr` again: a
/// real cycle the structural engine breaks. Keep it identical to the module in
/// `tests/nested_participant_cycle.rs`, which compiles and runs it.
fn wrapped_cycle_module() -> syn::ItemMod {
    parse_quote! {
        mod structural {
            #[decycle]
            pub trait Tr {
                fn depth(&self) -> u32;
            }

            pub struct Wrap<T>(pub T);

            pub enum Expr {
                Lit,
                Nest(Box<Stmt>),
            }
            pub enum Stmt {
                E(Box<Expr>),
            }

            impl<T: Tr> Tr for Wrap<T> {
                fn depth(&self) -> u32 {
                    self.0.depth()
                }
            }

            impl Tr for Expr
            where
                Wrap<Stmt>: Tr,
            {
                fn depth(&self) -> u32 {
                    match self {
                        Expr::Lit => 0,
                        Expr::Nest(s) => s.depth() + 1,
                    }
                }
            }

            impl Tr for Stmt
            where
                Wrap<Expr>: Tr,
            {
                fn depth(&self) -> u32 {
                    match self {
                        Stmt::E(e) => e.depth(),
                    }
                }
            }
        }
    }
}

/// `Wrap<Stmt>: Tr` is an edge to the participant `Wrap` and to the nested `Stmt`.
#[test]
fn a_participating_container_does_not_swallow_its_nested_participants() {
    let m = wrapped_cycle_module();
    assert_eq!(
        edges(&m),
        vec![
            ("Expr".into(), "Stmt".into()),
            ("Expr".into(), "Wrap".into()),
            ("Stmt".into(), "Expr".into()),
            ("Stmt".into(), "Wrap".into()),
        ],
        "`Wrap<Stmt>: Tr` reaches Wrap directly AND Stmt inside it"
    );

    let cyc = cyclic_subgraph(&analyze_module(&m, &parse_quote!(::decycle)));
    let mut n: Vec<String> = cyc.nodes().map(|n| n.to_string()).collect();
    n.sort();
    assert_eq!(
        n,
        vec!["Expr", "Stmt"],
        "Expr <-> Stmt recurse through Wrap; Wrap itself only forwards its own parameter"
    );
    assert_eq!(
        edges_of(&cyc),
        vec![
            ("Expr".into(), "Stmt".into()),
            ("Stmt".into(), "Expr".into()),
        ]
    );
}

/// The structural engine gives both members a terminator, and none to `Wrap`, which only forwards
/// its own parameter.
#[test]
fn the_structural_run_emits_terminators_for_a_wrapped_cycle() {
    let p: syn::Path = parse_quote!(::decycle);
    let out = crate::structural::process_module(wrapped_cycle_module(), &p).to_string();
    assert!(
        out.contains("__ExprTerm_") && out.contains("__StmtTerm_"),
        "both cycle members must get a terminator: {out}"
    );
    assert!(
        !out.contains("__WrapTerm_"),
        "Wrap is not on the cycle, so it needs none"
    );
}

/// `::other::Stmt` and `crate::other::Stmt` are not the module's own `Stmt`, so they are no edge.
#[test]
fn a_foreign_bound_target_is_not_an_edge_to_the_local_type_of_that_name() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            pub trait Tr { fn f(&self); }
            pub struct Expr;
            pub struct Stmt;
            impl Tr for Expr
            where
                ::other::Stmt: Tr,              // direct, foreign  -> no edge
                Box<crate::other::Stmt>: Tr,    // nested, foreign  -> no edge
            { fn f(&self) {} }
            impl Tr for Stmt where Expr: Tr { fn f(&self) {} }
        }
    };
    assert_eq!(
        edges(&m),
        vec![("Stmt".into(), "Expr".into())],
        "only the local `Expr: Tr` bound is an edge"
    );
    let cyc = cyclic_subgraph(&analyze_module(&m, &parse_quote!(::decycle)));
    let n: Vec<String> = cyc.nodes().map(|n| n.to_string()).collect();
    assert!(n.is_empty(), "no cycle exists: {n:?}");
}

/// Control: bare and `self::` names reach the local participant, also inside a foreign container.
#[test]
fn local_spellings_and_foreign_containers_still_reach_the_participant() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            pub trait Tr { fn f(&self); }
            pub struct Expr;
            pub struct Stmt;
            impl Tr for Expr where self::Stmt: Tr { fn f(&self) {} }
            impl Tr for Stmt where ::other::Wrap<Expr>: Tr { fn f(&self) {} }
        }
    };
    assert_eq!(
        edges(&m),
        vec![
            ("Expr".into(), "Stmt".into()),
            ("Stmt".into(), "Expr".into()),
        ]
    );
}

/// An empty `decycle` path routes nothing: the empty graph, not a panic.
#[test]
fn empty_decycle_path_yields_empty_graph_not_panic() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            pub trait Tr { fn f(&self); }
            pub struct Expr;
            impl Tr for Expr { fn f(&self) {} }
        }
    };
    let empty = syn::Path {
        leading_colon: None,
        segments: syn::punctuated::Punctuated::new(),
    };
    let g = analyze_module(&m, &empty);
    assert_eq!(g.nodes().count(), 0);
}

/// A self type spelled by a path is no node. `self::` counts as the bare name.
#[test]
fn self_types_are_read_by_their_bare_name() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            #[decycle]
            pub trait Tr { fn f(&self); }
            pub struct Expr;
            pub struct Term;
            pub struct Stmt;
            impl Tr for Expr where Term: Tr { fn f(&self) {} }
            impl Tr for self::Term where Expr: Tr { fn f(&self) {} }
            impl Tr for crate::m::Stmt where Expr: Tr { fn f(&self) {} }
            impl Tr for ::other::Leaf { fn f(&self) {} }
        }
    };
    let g = analyze_module(&m, &parse_quote!(::decycle));
    assert_eq!(sorted_nodes(&g), vec!["Expr", "Term"]);
    assert_eq!(sorted_nodes(&cyclic_subgraph(&g)), vec!["Expr", "Term"]);
}

/// An impl of a path-spelled self type is no member, even beside a member of that name. The
/// structural engine re-emits it as written.
#[test]
fn structural_path_spelled_self_type_is_emitted_as_written() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Loop { fn step(&self) -> u32; }
            pub struct A;
            pub struct B;
            impl Loop for crate::other::B { fn step(&self) -> u32 { 7 } }
            impl Loop for A where B: Loop { fn step(&self) -> u32 { 1 } }
            impl Loop for B where A: Loop { fn step(&self) -> u32 { 2 } }
        }
    };
    let out = crate::structural::process_module(m, &parse_quote!(::decycle)).to_string();
    assert!(out.contains("__BTerm_"), "B is still a member: {out}");
    assert!(
        out.contains("impl Loop for crate :: other :: B"),
        "the foreign impl is re-emitted as written: {out}"
    );
}

/// Two runs over one module give the same graph, to the index.
#[test]
fn the_graph_is_the_same_every_time() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Base { fn base(&self) -> u32; }
            #[decycle] pub trait Size { fn size(&self) -> u32; }
            pub struct Expr; pub struct Term; pub struct Stmt;
            impl Base for Expr where Term: Base { fn base(&self) -> u32 { 1 } }
            impl Base for Term where Stmt: Base { fn base(&self) -> u32 { 1 } }
            impl Base for Stmt where Expr: Base { fn base(&self) -> u32 { 1 } }
            impl Size for Expr where Vec<Term>: Size { fn size(&self) -> u32 { 1 } }
            impl Size for Term where Expr: Size { fn size(&self) -> u32 { 1 } }
        }
    };
    let render = || {
        let g = analyze_module(&m, &parse_quote!(::decycle));
        let nodes: Vec<String> = g.nodes().map(|n| n.to_string()).collect();
        let edges: Vec<String> = g.edges().map(|e| format!("{e:?}")).collect();
        (nodes, edges, edges_of(&g))
    };
    let first = render();
    assert_eq!(first.0, vec!["Expr", "Stmt", "Term"]);
    for _ in 0..8 {
        assert_eq!(render(), first);
    }
}

/// A leading `::` (`::Tr`) is a path, so it is the opt-out: an impl of `::Tr` is no node, and a
/// bound on `::Tr` no edge.
#[test]
fn a_leading_colon_is_a_path() {
    let m: syn::ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            pub trait Tr { fn f(&self); }
            pub enum Expr { A }
            pub enum Stmt { B }
            pub enum Leaf { C }
            impl Tr for Expr where Stmt: ::Tr, Leaf: Tr { fn f(&self) {} }
            impl Tr for Stmt where Expr: Tr { fn f(&self) {} }
            impl ::Tr for Leaf where Expr: Tr { fn f(&self) {} }
        }
    };
    assert_eq!(
        nodes(&m),
        vec!["Expr", "Stmt"],
        "`impl ::Tr for Leaf` is no node"
    );
    assert_eq!(
        edges(&m),
        vec![("Stmt".into(), "Expr".into())],
        "`Stmt: ::Tr` is no edge"
    );
}

/// `rebuild` over the graph `analyze_items` gives for `module` and the traits `listed`.
fn rebuilt(module: syn::ItemMod, listed: &[syn::Path]) -> String {
    use template_quote::ToTokens;
    let traits = listed.iter().cloned().map(super::PathKey::from).collect();
    let items = &module.content.as_ref().unwrap().1;
    let graph = super::analyze_items(items, &traits, super::peel_generic_args);
    match super::rebuild(module.clone(), &graph, &parse_quote!(::decycle)) {
        Ok(m) => m.to_token_stream().to_string(),
        Err(out) => panic!("{out}"),
    }
}

/// A bound written with `Self` is written with the impl's type in its place (`Box<Self>: Tr` is
/// `Box<List>: Tr`), as the graph holds it: the ranked engine takes only that spelling. A `Self`
/// in the header's trait arguments is written as the self type too. A premise stays as written,
/// `Self` and all. (Both engines read this module as a cycle, so the test reads the rebuild.)
#[test]
fn rebuild_writes_self_as_the_impls_type() {
    use template_quote::ToTokens;
    let m: syn::ItemMod = parse_quote! {
        mod m {
            #[decycle] use crate::outer::Tr;
            pub struct List;
            impl crate::outer::Tr<Self> for self::List
            where
                Box<Self>: crate::outer::Tr<Self>,
                Vec<Self>: Clone,
            {}
        }
    };
    let expected: syn::ItemMod = parse_quote! {
        mod m {
            #[decycle] use crate::outer::Tr;
            pub struct List;
            impl Tr<List> for List
            where
                Vec<Self>: Clone,
                Box<List>: Tr<List>
            {}
        }
    };
    assert_eq!(
        rebuilt(m, &[parse_quote!(crate::outer::Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// A self type that leaves a lifetime out (`Sub<'_>`, `Leaf<&u8>`) cannot be written in a where
/// clause, so a `Self` in a bound is written as that type with its lifetimes named, and the header
/// declares them. It used to be written `Sub<'_>`, which a where clause does not allow (`E0637`).
/// `Self` in the trait's arguments is written so too: written `Sub<'_>`, it would have been a
/// lifetime of its own, and the impl one for more types than it was written for. An impl whose
/// bounds have no `Self` keeps its header as written.
#[test]
fn rebuild_names_the_lifetimes_a_self_type_leaves_out() {
    use template_quote::ToTokens;
    let m: syn::ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr<X> {}
            impl<T: Tr<u8>> Tr<u8> for Box<T> {}
            impl Tr<u8> for Sub<'_> where Box<Self>: Tr<u8>, Self: Tr<Self> {}
            impl Tr<Self> for Sub<'_> where Leaf<&'static u8>: Tr<u8> {}
            impl<'a> Tr<u8> for Leaf<&u8> where Box<Self>: Tr<u8>, Sub<'a>: Tr<u8> {}
            impl Tr<u16> for Sub<'_> where Box<Sub<'static>>: Tr<u8> {}
        }
    };
    let expected: syn::ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr<X> {}
            impl<T: Tr<u8>> Tr<u8> for Box<T> {}
            impl<'__decycle_self_0> Tr<u8> for Sub<'__decycle_self_0>
            where
                Box<Sub<'__decycle_self_0>>: Tr<u8>,
                Sub<'__decycle_self_0>: Tr<Sub<'__decycle_self_0> >
            {}
            impl<'__decycle_self_0> Tr<Sub<'__decycle_self_0> > for Sub<'__decycle_self_0>
            where
                Leaf<&'static u8>: Tr<u8>
            {}
            impl<'a, '__decycle_self_0> Tr<u8> for Leaf<&'__decycle_self_0 u8>
            where
                Box<Leaf<&'__decycle_self_0 u8> >: Tr<u8>,
                Sub<'a>: Tr<u8>
            {}
            impl Tr<u16> for Sub<'_> where Box<Sub<'static> >: Tr<u8> {}
        }
    };
    assert_eq!(
        rebuilt(m, &[parse_quote!(Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// In the graph, such a `Self` is kept: the bound's nodes are `Box<Self>: Tr` and its part
/// `Self: Tr`, which reaches the impl. The part is kept, not trimmed, though it reaches that one
/// impl alone: trimmed, the edge would write the header's `Sub<'_>` in a where clause.
#[test]
fn analyze_items_keeps_self_for_a_type_that_leaves_a_lifetime_out() {
    let m: syn::ItemMod = parse_quote! {
        mod m {
            impl Tr for Sub<'_> where Box<Self>: Tr, Self: Tr {}
            impl<T: Tr> Tr for Box<T> {}
        }
    };
    let traits = [parse_quote!(Tr)]
        .into_iter()
        .map(super::PathKey::new)
        .collect();
    let items = &m.content.as_ref().unwrap().1;
    let graph = super::analyze_items(items, &traits, super::peel_generic_args);
    let (nodes, edges) = crate::graph::decompose(&graph);
    let nodes: Vec<String> = nodes
        .iter()
        .map(|n| {
            let kind = if n.in_module { "impl" } else { "bound" };
            format!("{kind} {}: {}", written(&n.ty), written(&n.trait_path))
        })
        .collect();
    let edges: Vec<(usize, usize)> = edges.into_iter().map(|(a, b, ())| (a, b)).collect();
    assert_eq!(
        nodes,
        [
            "impl Sub<'_>: Tr",
            "impl Box<T>: Tr",
            "bound Box<Self>: Tr",
            "bound Self: Tr",
        ]
    );
    assert_eq!(edges, [(0, 2), (2, 3), (2, 1), (3, 0), (0, 3)]);
}
