//! The module `process_module_with_graph` hands to an engine: each node's impl rewritten from the
//! graph, its own where clause unread.
//!
//! The modules here have no cycle, so `structural::process_module_with_graph` passes the rewritten
//! module through as it is (it only drops the `#[decycle]` markers, and allows the routed `use`
//! to be unused), and the tests see the rewrite itself.

use decycle::analysis::{analyze_items, PathKey};
use quote::ToTokens;
use std::collections::HashSet;
use syn::{parse_quote, ItemMod, Path};

fn traits(paths: &[Path]) -> HashSet<PathKey> {
    paths.iter().cloned().map(PathKey::from).collect()
}

/// `module` through `structural::process_module_with_graph`, with the graph of `graph_of`.
fn expanded(graph_of: &ItemMod, module: ItemMod, listed: &[Path]) -> String {
    let graph = analyze_items(&graph_of.content.as_ref().unwrap().1, &traits(listed));
    decycle::structural::process_module_with_graph(module, &graph, &parse_quote!(::decycle))
        .to_string()
}

/// A generic module that spells every path in full, as generated code does, comes out in the
/// engines' spelling: bare headers, bare cycle bounds, premises as written.
#[test]
fn a_fully_qualified_generic_module_is_spelled_bare() {
    let m: ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            use ::syan::Parse;

            impl<S, A> ::syan::Parse<A> for self::Expr<S>
            where
                crate::ast::Stmt<S>: ::syan::Parse<A>,
                Vec<Box<crate::ast::Stmt<S>>>: ::syan::Parse<A> + Send,
                crate::lexer::Integer: ::syan::Parse<A>,
                A: ::core::clone::Clone,
            {
                fn parse(&self, a: &A) -> i64 { 0 }
            }

            impl<S2, A2: Copy> ::syan::Parse<A2> for crate::ast::Stmt<S2> {
                fn parse(&self, a: &A2) -> i64 { 1 }
            }

            impl Helper for Expr<u8> where Expr<u8>: ::syan::Parse<u8> {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod ast {
            #[allow(unused_imports)]
            use ::syan::Parse;

            impl<S, A> Parse<A> for Expr<S>
            where
                Vec<Box<crate::ast::Stmt<S>>>: Send,
                crate::lexer::Integer: ::syan::Parse<A>,
                A: ::core::clone::Clone,
                Stmt<S>: Parse<A>,
                Vec<Box<Stmt<S>>>: Parse<A>
            {
                fn parse(&self, a: &A) -> i64 { 0 }
            }

            impl<S2, A2: Copy> Parse<A2> for Stmt<S2> {
                fn parse(&self, a: &A2) -> i64 { 1 }
            }

            impl Helper for Expr<u8> where Expr<u8>: ::syan::Parse<u8> {}
        }
    };
    assert_eq!(
        expanded(&m.clone(), m, &[parse_quote!(::syan::Parse)]),
        expected.to_token_stream().to_string()
    );
}

/// The impl's own where clause is not read: what the module says there is replaced by what the
/// graph says.
#[test]
fn the_where_clause_comes_from_the_graph() {
    let source: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl crate::m::Tr for Expr where Stmt: crate::m::Tr, u8: Copy {}
            impl crate::m::Tr for Stmt {}
        }
    };
    let other: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl crate::m::Tr for Expr where Leaf: Unrelated {}
            impl crate::m::Tr for Stmt where Expr: crate::m::Tr {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr {}
            impl Tr for Expr where u8: Copy, Stmt: Tr {}
            impl Tr for Stmt {}
        }
    };
    assert_eq!(
        expanded(&source, other, &[parse_quote!(crate::m::Tr)]),
        expected.to_token_stream().to_string()
    );
}

#[test]
fn a_trait_not_routed_in_the_module_is_an_error() {
    let m: ItemMod = parse_quote! {
        mod m {
            impl ::syan::Parse<u8> for Expr where Stmt: ::syan::Parse<u8> {}
            impl ::syan::Parse<u8> for Stmt {}
        }
    };
    let out = expanded(&m.clone(), m, &[parse_quote!(::syan::Parse)]);
    assert!(out.contains("compile_error"), "{out}");
    assert!(
        out.contains(
            "decycle: the trait `:: syan :: Parse < u8 >` of the graph is not routed in this \
             module by its last segment; add `#[decycle] use :: syan :: Parse;` (or mark the \
             module's trait `#[decycle]`)"
        ),
        "{out}"
    );
}

#[test]
fn two_nodes_with_one_name_are_an_error() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl Tr for Stmt {}
            impl Tr for crate::other::Stmt {}
        }
    };
    let out = expanded(&m.clone(), m, &[parse_quote!(Tr)]);
    assert!(out.contains("compile_error"), "{out}");
    assert!(
        out.contains(
            "decycle: the graph has two node types named `Stmt`, `Stmt` and `crate :: other :: \
             Stmt`"
        ),
        "{out}"
    );
}

/// The rewrite trims `self::` from the impl's inline bounds as `analyze_items` does from the
/// premises: in a qualified path, from the trait only.
#[test]
fn self_is_trimmed_from_the_trait_of_a_qualified_path() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl<T: Iterator<Item = <Stmt as self::Other>::Out>> crate::m::Tr for Expr<T>
            where
                <Stmt as self::Other>::Out: Clone,
            {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr {}
            impl<T: Iterator<Item = <Stmt as Other>::Out>> Tr for Expr<T>
            where
                <Stmt as Other>::Out: Clone
            {}
        }
    };
    assert_eq!(
        expanded(&m.clone(), m, &[parse_quote!(crate::m::Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// Two node traits with one last segment would both be spelled `Parse`, which names one of them
/// only (here `a::Parse`): an error, not a silent switch to the other trait.
#[test]
fn two_node_traits_with_one_name_are_an_error() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] use crate::a::Parse;
            impl crate::a::Parse for Expr {}
            impl crate::b::Parse for Stmt {}
        }
    };
    let out = expanded(
        &m.clone(),
        m,
        &[parse_quote!(crate::a::Parse), parse_quote!(crate::b::Parse)],
    );
    assert!(out.contains("compile_error"), "{out}");
    assert!(
        out.contains(
            "decycle: the graph has two node traits named `Parse`, `crate :: a :: Parse` and \
             `crate :: b :: Parse`"
        ),
        "{out}"
    );
}

/// A node type inside the header's arguments is spelled bare, as it is in the bounds toward the
/// header: `Wrap<Leaf>` in both. The engines match a bound to a header by spelling.
#[test]
fn node_types_in_the_headers_arguments_are_spelled_bare() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr<X> {}
            impl crate::m::Tr<crate::m::Leaf> for crate::m::Leaf {}
            impl crate::m::Tr<crate::m::Leaf> for crate::m::Wrap<crate::m::Leaf, crate::other::Leaf>
            where
                crate::m::Leaf: crate::m::Tr<crate::m::Leaf>,
            {}
            impl crate::m::Tr<u8> for crate::m::Expr
            where
                crate::m::Wrap<crate::m::Leaf, crate::other::Leaf>: crate::m::Tr<crate::m::Leaf>,
            {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr<X> {}
            impl Tr<Leaf> for Leaf {}
            impl Tr<Leaf> for Wrap<Leaf, crate::other::Leaf> where Leaf: Tr<Leaf> {}
            impl Tr<u8> for Expr where Wrap<Leaf, crate::other::Leaf>: Tr<Leaf> {}
        }
    };
    assert_eq!(
        expanded(&m.clone(), m, &[parse_quote!(crate::m::Tr)]),
        expected.to_token_stream().to_string()
    );
}
