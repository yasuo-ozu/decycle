//! Unit tests of `rebuild`: the module the engines get from a graph.

use super::rebuild;
use crate::analysis::{analyze_items, PathKey};
use std::collections::HashSet;
use syn::{parse_quote, ItemMod, Path};
use template_quote::ToTokens;

fn traits(paths: &[Path]) -> HashSet<PathKey> {
    paths.iter().cloned().map(PathKey::from).collect()
}

/// `module` rebuilt from its own graph.
fn rebuilt(module: ItemMod, listed: &[Path]) -> syn::Result<ItemMod> {
    let graph = analyze_items(&module.content.as_ref().unwrap().1, &traits(listed));
    rebuild(module, &graph, &parse_quote!(::decycle))
}

fn tokens(m: &ItemMod) -> String {
    m.to_token_stream().to_string()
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

            impl<S2, A2: Copy> ::syan::Parse<A2> for crate::ast::Stmt<S2>
            where
                Expr<S2>: ::syan::Parse<A2>,
            {
                fn parse(&self, a: &A2) -> i64 { 1 }
            }

            impl Helper for Expr<u8> where Expr<u8>: ::syan::Parse<u8> {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod ast {
            #[decycle]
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

            impl<S2, A2: Copy> Parse<A2> for Stmt<S2>
            where
                Expr<S2>: Parse<A2>
            {
                fn parse(&self, a: &A2) -> i64 { 1 }
            }

            impl Helper for Expr<u8> where Expr<u8>: ::syan::Parse<u8> {}
        }
    };
    assert_eq!(
        tokens(&rebuilt(m, &[parse_quote!(::syan::Parse)]).unwrap()),
        tokens(&expected)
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
    let graph = analyze_items(
        &source.content.as_ref().unwrap().1,
        &traits(&[parse_quote!(crate::m::Tr)]),
    );
    let other: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl crate::m::Tr for Expr where Leaf: Unrelated {}
            impl crate::m::Tr for Stmt where Expr: crate::m::Tr {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl Tr for Expr where u8: Copy, Stmt: Tr {}
            impl Tr for Stmt {}
        }
    };
    assert_eq!(
        tokens(&rebuild(other, &graph, &parse_quote!(::decycle)).unwrap()),
        tokens(&expected)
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
    let err = rebuilt(m, &[parse_quote!(::syan::Parse)]).unwrap_err();
    assert_eq!(
        err.to_string(),
        "decycle: the trait `:: syan :: Parse < u8 >` of the graph is not routed in this module by \
         its last segment; add `#[decycle] use :: syan :: Parse;` (or mark the module's trait \
         `#[decycle]`)"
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
    let err = rebuilt(m, &[parse_quote!(Tr)]).unwrap_err();
    assert!(err.to_string().contains("two nodes for `Stmt`"), "{err}");
}
