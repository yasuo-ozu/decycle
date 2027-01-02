//! The module `process_module_with_graph` hands to an engine: the impl of each `in_module = true`
//! node rewritten from the graph, its own where clause unread.
//!
//! The modules here have no cycle, so `structural::process_module_with_graph` passes the rewritten
//! module through as it is (it only drops the `#[decycle]` markers, and allows the routed `use`
//! to be unused), and the tests see the rewrite itself.

use decycle::analysis::safegraph::graph::Graph as _;
use decycle::analysis::{analyze_items, peel_generic_args, Graph, ObligationNode, PathKey};
use quote::ToTokens;
use std::collections::HashSet;
use syn::{parse_quote, ItemMod, Path, Type};

fn traits(paths: &[Path]) -> HashSet<PathKey> {
    paths.iter().cloned().map(PathKey::from).collect()
}

/// `module` through `structural::process_module_with_graph`, with `graph`.
fn expanded_with(graph: &Graph, module: ItemMod) -> String {
    decycle::wrap_types::process_module_with_graph(module, graph, &parse_quote!(::decycle))
        .to_string()
}

/// `module` through `structural::process_module_with_graph`, with the graph of `graph_of`.
fn expanded(graph_of: &ItemMod, module: ItemMod, listed: &[Path]) -> String {
    let items = &graph_of.content.as_ref().unwrap().1;
    expanded_with(
        &analyze_items(items, &traits(listed), peel_generic_args),
        module,
    )
}

/// `module` rewritten with its own graph.
fn rewritten(module: ItemMod, listed: &[Path]) -> String {
    expanded(&module.clone(), module, listed)
}

/// A node with no binder. One with a binder is `ObligationNode { binder: .., ..node(..) }`.
fn node(in_module: bool, generics: syn::Generics, ty: Type, trait_path: Path) -> ObligationNode {
    ObligationNode {
        in_module,
        generics,
        ty,
        trait_path,
        binder: None,
    }
}

fn empty_path() -> Path {
    Path {
        leading_colon: None,
        segments: Default::default(),
    }
}

fn empty_type() -> Type {
    Type::Path(syn::TypePath {
        qself: None,
        path: empty_path(),
    })
}

/// A graph with `nodes`, and an edge `a -> b` for each pair of positions in `edges`.
fn hand_built(nodes: Vec<ObligationNode>, edges: &[(usize, usize)]) -> Graph {
    let mut g = Graph::default();
    g.scope_mut(|mut ctx| {
        let ixs: Vec<_> = nodes
            .into_iter()
            .map(|n| ctx.insert_node(n).unwrap())
            .collect();
        for &(a, b) in edges {
            ctx.insert_edge((), [ixs[a], ixs[b]]).unwrap();
        }
    });
    g
}

/// A generic module that spells every path in full, as generated code does, comes out in the
/// engines' spelling: bare traits, premises as written. A node type written `self::X` is spelled
/// bare (`self::Expr`). One written through the crate is left as written, in its header and in the
/// bounds on it (`crate::ast::Stmt`), also in a `mod ast`: where a path leads cannot be seen from
/// inside the module. It used to be spelled `Stmt`, taken on trust to be this module's.
#[test]
fn a_fully_qualified_generic_module_is_spelled_bare() {
    let m: ItemMod = parse_quote! {
        mod ast {
            #[decycle]
            use ::syan::Parse;

            pub struct Expr<S>(S);
            pub struct Stmt<S>(S);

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

            pub struct Expr<S>(S);
            pub struct Stmt<S>(S);

            impl<S, A> Parse<A> for Expr<S>
            where
                Vec<Box<crate::ast::Stmt<S>>>: Send,
                crate::lexer::Integer: ::syan::Parse<A>,
                A: ::core::clone::Clone,
                crate::ast::Stmt<S>: Parse<A>,
                Vec<Box<crate::ast::Stmt<S>>>: Parse<A>
            {
                fn parse(&self, a: &A) -> i64 { 0 }
            }

            impl<S2, A2: Copy> Parse<A2> for crate::ast::Stmt<S2> {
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
            impl self::Tr for Expr where Stmt: self::Tr, u8: Copy {}
            impl self::Tr for Stmt {}
        }
    };
    let other: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl self::Tr for Expr where Leaf: Unrelated {}
            impl self::Tr for Stmt where Expr: self::Tr {}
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
        expanded(&source, other, &[parse_quote!(self::Tr)]),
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
            "decycle: the trait `::syan::Parse<u8>` of the graph is not routed in this module by \
             its last segment; add `#[decycle] use ::syan::Parse;` (or mark the module's trait \
             `#[decycle]`)"
        ),
        "{out}"
    );
}

/// A rebuild error comes with the module as given, its markers taken, from both engines. Emitted
/// alone, the error left every use of the module's items unresolved (`E0432`), one more error each.
/// The bounds of the graph are taken out of the impls of its nodes, their premises kept
/// (`u8: Copy`), so that a cycle the engines did not take over does not overflow too (`E0275`).
#[test]
fn an_error_comes_with_the_module_as_given() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle]
            pub trait Other {}

            pub struct Expr;
            pub struct Stmt;

            impl ::syan::Parse<u8> for Expr where Stmt: ::syan::Parse<u8>, u8: Copy {}
            impl ::syan::Parse<u8> for Stmt where Expr: ::syan::Parse<u8> {}
        }
    };
    let items = &m.content.as_ref().unwrap().1;
    let graph = analyze_items(
        items,
        &traits(&[parse_quote!(::syan::Parse)]),
        peel_generic_args,
    );
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Other {}

            pub struct Expr;
            pub struct Stmt;

            impl ::syan::Parse<u8> for Expr where u8: Copy {}
            impl ::syan::Parse<u8> for Stmt {}
        }
    };
    let decycle: Path = parse_quote!(::decycle);
    let outputs = [
        decycle::wrap_types::process_module_with_graph(m.clone(), &graph, &decycle),
        decycle::unroll_traits::process_module_with_graph(m.clone(), &graph, &decycle, 2, true),
    ];
    for out in outputs {
        let out = out.to_string();
        assert!(
            out.contains("decycle: the trait `::syan::Parse<u8>` of the graph is not routed"),
            "{out}"
        );
        assert!(
            out.ends_with(&expected.to_token_stream().to_string()),
            "{out}"
        );
    }
}

/// A node type is spelled bare only when it is written bare or `self::X`. Any other path is left as
/// written, in the header and in every bound: spelled `Leaf`, `crate::other::Leaf` would name the
/// module's own `Leaf`, and the impl would move to it. So would `crate::outer::m::Leaf`, though it
/// goes through a module named `m`, as this one is: it used to be spelled `Leaf`, taken on trust,
/// which moved the impl. `crate::m::Stmt` is left as written too, though it may be this module's.
#[test]
fn a_node_type_is_spelled_bare_only_where_its_name_means_it() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] use crate::outer::Tr;
            pub struct Leaf;
            pub struct Expr;
            pub struct Stmt;
            impl crate::outer::Tr for crate::other::Leaf {}
            impl crate::outer::Tr for crate::outer::m::Leaf {}
            impl crate::outer::Tr for crate::x::m::Item {}
            impl crate::outer::Tr for crate::m::Stmt {}
            impl crate::outer::Tr for self::m::Leaf {}
            impl crate::outer::Tr for self::Expr
            where
                crate::other::Leaf: crate::outer::Tr,
                Vec<crate::outer::m::Leaf>: crate::outer::Tr,
                crate::x::m::Item: crate::outer::Tr,
                crate::m::Stmt: crate::outer::Tr,
                self::m::Leaf: crate::outer::Tr,
            {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            #[allow(unused_imports)]
            use crate::outer::Tr;
            pub struct Leaf;
            pub struct Expr;
            pub struct Stmt;
            impl Tr for crate::other::Leaf {}
            impl Tr for crate::outer::m::Leaf {}
            impl Tr for crate::x::m::Item {}
            impl Tr for crate::m::Stmt {}
            impl Tr for self::m::Leaf {}
            impl Tr for Expr
            where
                crate::other::Leaf: Tr,
                Vec<crate::outer::m::Leaf>: Tr,
                crate::x::m::Item: Tr,
                crate::m::Stmt: Tr,
                self::m::Leaf: Tr
            {}
        }
    };
    assert_eq!(
        rewritten(m, &[parse_quote!(crate::outer::Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// `self::Stmt` would be spelled `Stmt` in an impl with a type parameter `Stmt`, which names the
/// parameter: an error, not a guess.
#[test]
fn a_bare_spelling_that_names_a_type_parameter_is_an_error() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] use crate::outer::Tr;
            pub struct Stmt;
            pub struct Wrap<T>(T);
            impl crate::outer::Tr for self::Stmt {}
            impl<Stmt> crate::outer::Tr for Wrap<Stmt> where self::Stmt: crate::outer::Tr {}
        }
    };
    let out = rewritten(m, &[parse_quote!(crate::outer::Tr)]);
    assert!(
        out.contains(
            "decycle: the node type `self::Stmt` would be spelled `Stmt` in this impl, which names \
             its type parameter `Stmt`; rename the parameter"
        ),
        "{out}"
    );
}

/// A node trait is spelled by its last segment, so that name must be routed here and be that trait:
/// the module's own `#[decycle] trait` for a trait spelled bare or `self::Tr`, or a
/// `#[decycle] use` of the same path. Otherwise the impl would move to another trait: an error. A
/// path to the module's own trait through the crate (`crate::m::Tr` in `mod m`) is not taken for
/// it: where the path leads cannot be seen from inside the module, and `crate::outer::m::Tr` used
/// to be taken for it, which moved the impls to the module's own `Tr`. The message does not suggest
/// a `#[decycle] use` of the trait's own path, where the ranked engine finds no macro when the
/// trait's trampoline has another name.
#[test]
fn a_trait_whose_name_here_is_another_trait_is_an_error() {
    let other_use = "decycle: the trait `crate::a::Tr` of the graph would be spelled `Tr` in this \
                     module, but `Tr` here is `crate::b::Tr`; if the impls mean that trait, spell \
                     it `crate::b::Tr`, or else route the trampoline of `crate::a::Tr` as `Tr` \
                     instead (`#[decycle] use path::to::trampoline as Tr;`)";
    let own_trait = |path: &str| {
        format!(
            "decycle: the trait `{path}` of the graph would be spelled `Tr` in this module, but \
             `Tr` here is the module's own trait; if the impls mean that trait, spell it `Tr` or \
             `self::Tr`, or else give the module's trait another name"
        )
    };
    let cases: [(ItemMod, Path, String); 6] = [
        (
            parse_quote! {
                mod m {
                    #[decycle] use crate::b::Tr;
                    impl crate::a::Tr for Expr {}
                }
            },
            parse_quote!(crate::a::Tr),
            other_use.to_string(),
        ),
        // `as` under the same name is the plain `use`.
        (
            parse_quote! {
                mod m {
                    #[decycle] use crate::b::Tr as Tr;
                    impl crate::a::Tr for Expr {}
                }
            },
            parse_quote!(crate::a::Tr),
            other_use.to_string(),
        ),
        (
            parse_quote! {
                mod m {
                    #[decycle] pub trait Tr {}
                    impl crate::a::Tr for Expr {}
                }
            },
            parse_quote!(crate::a::Tr),
            own_trait("crate::a::Tr"),
        ),
        // A path that ends in a module named as this one is no path to it that can be seen.
        (
            parse_quote! {
                mod m {
                    #[decycle] pub trait Tr {}
                    impl crate::outer::m::Tr for Expr {}
                }
            },
            parse_quote!(crate::outer::m::Tr),
            own_trait("crate::outer::m::Tr"),
        ),
        (
            parse_quote! {
                mod m {
                    #[decycle] pub trait Tr {}
                    impl crate::m::Tr for Expr {}
                }
            },
            parse_quote!(crate::m::Tr),
            own_trait("crate::m::Tr"),
        ),
        // A trampoline routed as `Tr` does not change what `Tr` names in a module that declares a
        // trait `Tr`, marked or not.
        (
            parse_quote! {
                mod m {
                    pub trait Tr {}
                    #[decycle] use crate::a::__tramp_Tr as Tr;
                    impl crate::a::Tr for Expr {}
                }
            },
            parse_quote!(crate::a::Tr),
            own_trait("crate::a::Tr"),
        ),
    ];
    for (m, listed, message) in cases {
        let out = rewritten(m, &[listed]);
        assert!(out.contains(&message), "{out}");
    }
    // The same trait by another spelling is taken: the module's own trait as `self::Tr`, and a
    // `use` by the path it uses.
    let own: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl self::Tr for Expr {}
        }
    };
    let out = rewritten(own, &[parse_quote!(self::Tr)]);
    assert!(!out.contains("compile_error"), "{out}");
    let used: ItemMod = parse_quote! {
        mod m {
            #[decycle] use crate::a::{Tr};
            impl crate::a::Tr<u8> for Expr {}
        }
    };
    let out = rewritten(used, &[parse_quote!(crate::a::Tr)]);
    assert!(!out.contains("compile_error"), "{out}");
}

/// A `use` without `#[decycle]` that binds the name to another path says what the name means, so
/// a trait spelled by path is not taken for it, whatever the route: spelled `Tr`, the impls of
/// `crate::b::Tr` would be impls of `crate::a::Tr`. With a trampoline routed as `Tr`, they used to
/// move there, which compiled. A `use` of the trait's own path is no error.
#[test]
fn a_use_that_binds_the_traits_name_to_another_path_is_an_error() {
    let m: ItemMod = parse_quote! {
        mod m {
            use crate::a::Tr;
            #[decycle] use crate::a::__tramp_Tr as Tr;
            pub struct Expr;
            pub struct Stmt;
            impl crate::b::Tr for Expr where Stmt: crate::b::Tr {}
            impl crate::b::Tr for Stmt where Expr: crate::b::Tr {}
        }
    };
    let out = rewritten(m, &[parse_quote!(crate::b::Tr)]);
    assert!(
        out.contains(
            "decycle: the trait `crate::b::Tr` of the graph would be spelled `Tr` in this module, \
             but `Tr` here is `crate::a::Tr`, which a `use` binds; if the impls mean that trait, \
             spell it `crate::a::Tr`, or else take out the `use` and route `crate::b::Tr` as `Tr` \
             (`#[decycle] use crate::b::Tr;`, or `#[decycle] use path::to::trampoline as Tr;`)"
        ),
        "{out}"
    );
    let grouped: ItemMod = parse_quote! {
        mod m {
            use crate::{a::Tr, x::Other};
            #[decycle] use crate::b::Tr;
            impl crate::b::Tr for Expr {}
        }
    };
    let out = rewritten(grouped, &[parse_quote!(crate::b::Tr)]);
    assert!(
        out.contains("but `Tr` here is `crate::a::Tr`, which a `use` binds"),
        "{out}"
    );
    let same: ItemMod = parse_quote! {
        mod m {
            use crate::a::Tr;
            #[decycle] use crate::a::__tramp_Tr as Tr;
            impl crate::a::Tr for Expr {}
        }
    };
    let out = rewritten(same, &[parse_quote!(crate::a::Tr)]);
    assert!(!out.contains("compile_error"), "{out}");
}

/// A `#[decycle] use` that renames (`__tramp_Tr as Tr`, a trampoline announced with `macro_name`)
/// is taken for any node trait named `Tr`, spelled by the trait's own path or by a re-export: where
/// the trampoline leads cannot be seen from the module. It used to be an error (`Tr` here is
/// `crate::a::__tramp_Tr`), which suggested `#[decycle] use crate::a::Tr;`, where the ranked engine
/// finds no macro. A `use` of the trait under its name can come with it, when it binds the path the
/// impls spell.
#[test]
fn a_trampoline_routed_under_the_traits_name_is_taken() {
    let spellings: [(Path, Vec<syn::Item>); 2] = [
        (
            parse_quote!(crate::a::Tr),
            vec![parse_quote!(
                use crate::a::Tr;
            )],
        ),
        (parse_quote!(crate::api::Tr), vec![]),
    ];
    for (spelled, used) in spellings {
        let m: ItemMod = parse_quote! {
            mod m {
                #(#used)*
                #[decycle] use crate::a::__tramp_Tr as Tr;
                pub struct Expr;
                pub struct Stmt;
                impl<A> #spelled<A> for Expr where Stmt: #spelled<A> {}
                impl<A> #spelled<A> for Stmt {}
            }
        };
        let expected: ItemMod = parse_quote! {
            mod m {
                #(#used)*
                #[allow(unused_imports)]
                use crate::a::__tramp_Tr as Tr;
                pub struct Expr;
                pub struct Stmt;
                impl<A> Tr<A> for Expr where Stmt: Tr<A> {}
                impl<A> Tr<A> for Stmt {}
            }
        };
        assert_eq!(
            rewritten(m, &[spelled]),
            expected.to_token_stream().to_string()
        );
    }
}

/// An impl on a cycle whose self type is spelled by a path is an error at that self type: the
/// engines take only a type spelled bare into a cycle, and the path is left as written, so rustc
/// would overflow (`E0275`) with no word from decycle. Here the cycle goes through `crate::Stmt`, a
/// re-export of the module's own `Stmt`, and through `crate::ast::Expr`. An impl spelled by path
/// off the cycle (`crate::other::Leaf`) is fine. The error comes with the module as given, without
/// the graph's bounds, so the cycle does not overflow too.
#[test]
fn a_cycle_through_a_type_left_as_written_is_an_error() {
    let m: ItemMod = parse_quote! {
        mod ast {
            #[decycle] pub trait Tr {}
            pub struct Stmt;
            pub struct Expr;
            impl Tr for crate::Stmt where crate::ast::Expr: Tr {}
            impl Tr for crate::ast::Expr where crate::Stmt: Tr, crate::other::Leaf: Tr {}
            impl Tr for crate::other::Leaf {}
        }
    };
    let out = rewritten(m, &[parse_quote!(Tr)]);
    for (ty, last) in [("crate::Stmt", "Stmt"), ("crate::ast::Expr", "Expr")] {
        let message = format!(
            "decycle: the impl of `Tr` for `{ty}` is on a cycle of the graph, but its self type is \
             spelled by a path, which process_module_with_graph leaves as written: the engines \
             take only a type spelled bare into a cycle, so rustc would overflow (`E0275`); spell \
             the module's own types bare (`{last}`) or `self::{last}`, here and in the bounds on \
             them"
        );
        assert!(out.contains(&message), "{out}");
    }
    assert!(!out.contains("crate::other::Leaf` is on a cycle"), "{out}");
    let given: ItemMod = parse_quote! {
        mod ast {
            pub trait Tr {}
            pub struct Stmt;
            pub struct Expr;
            impl Tr for crate::Stmt {}
            impl Tr for crate::ast::Expr {}
            impl Tr for crate::other::Leaf {}
        }
    };
    assert!(out.ends_with(&given.to_token_stream().to_string()), "{out}");
}

/// One type spelled bare in some impls and by path in others is two node types, `Stmt` and
/// `crate::ast::Stmt`, and the path is left as written, so the two are not spelled alike: no
/// error about two node types named `Stmt`, which there used to be (both were spelled `Stmt`,
/// taken on trust). The impls spelled by path are on a cycle, which is the error.
#[test]
fn a_type_spelled_bare_and_by_path_is_no_clash_of_names() {
    let m: ItemMod = parse_quote! {
        mod ast {
            #[decycle] pub trait Tr {}
            #[decycle] pub trait Show {}
            pub struct Stmt;
            pub struct Expr;
            impl Tr for Stmt where Expr: Tr {}
            impl Tr for Expr where Stmt: Tr {}
            impl Show for crate::ast::Stmt where crate::ast::Expr: Show {}
            impl Show for crate::ast::Expr where crate::ast::Stmt: Show {}
        }
    };
    let out = rewritten(m, &[parse_quote!(Tr), parse_quote!(Show)]);
    assert!(!out.contains("two node types named"), "{out}");
    assert!(
        out.contains("the impl of `Show` for `crate::ast::Stmt` is on a cycle of the graph"),
        "{out}"
    );
    assert!(
        out.contains("the impl of `Show` for `crate::ast::Expr` is on a cycle of the graph"),
        "{out}"
    );
    // Off a cycle, the same spelling is taken, and left as written.
    let m: ItemMod = parse_quote! {
        mod ast {
            #[decycle] pub trait Tr {}
            #[decycle] pub trait Show {}
            pub struct Stmt;
            pub struct Expr;
            impl Tr for Stmt where Expr: Tr {}
            impl Tr for Expr where Stmt: Tr {}
            impl Show for crate::ast::Stmt where crate::ast::Expr: Show {}
            impl Show for crate::ast::Expr {}
        }
    };
    let out = rewritten(m, &[parse_quote!(Tr), parse_quote!(Show)]);
    assert!(!out.contains("compile_error"), "{out}");
    assert!(
        out.contains(
            "impl Show for crate :: ast :: Stmt where crate :: ast :: Expr : Show { } \
             impl Show for crate :: ast :: Expr { }"
        ),
        "{out}"
    );
}

/// An impl of the module for a type that is not a path is no node, but when its trait is a node's,
/// the trait is spelled bare in its header too, its arguments respelled as a node's: the engines
/// read such a wrapper by its trait. Its self type and where clause stay as written. An impl of
/// another trait, and one for a path type that is no node, are left as they are.
#[test]
fn a_wrapper_for_a_type_that_is_not_a_path_gets_its_trait_spelled_bare() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] use crate::outer::Tr;
            pub struct Leaf;
            impl<X: Tr, Y: Tr> crate::outer::Tr<self::Leaf> for (X, Y) {}
            impl<'x, X> crate::outer::Tr<u8> for &'x X where X: crate::outer::Tr<u8> {}
            impl<X> crate::outer::Other for [X; 2] {}
            impl<T> crate::outer::Tr<u8> for T {}
            impl crate::outer::Tr<u8> for self::Leaf {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            #[allow(unused_imports)]
            use crate::outer::Tr;
            pub struct Leaf;
            impl<X: Tr, Y: Tr> Tr<Leaf> for (X, Y) {}
            impl<'x, X> Tr<u8> for &'x X where X: crate::outer::Tr<u8> {}
            impl<X> crate::outer::Other for [X; 2] {}
            impl<T> crate::outer::Tr<u8> for T {}
            impl Tr<u8> for Leaf {}
        }
    };
    assert_eq!(
        rewritten(m, &[parse_quote!(crate::outer::Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// The trait of a bound written into an impl is checked as a node's trait is: a hand-built
/// `in_module = false` node with a trait that is not routed here is an error, not a bound on
/// whatever the last segment names. It used to be written `Leaf: Other`.
#[test]
fn the_trait_of_a_written_bound_is_checked() {
    let module: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl Tr for Expr {}
        }
    };
    let g = hand_built(
        vec![
            node(
                true,
                Default::default(),
                parse_quote!(Expr),
                parse_quote!(Tr),
            ),
            node(
                false,
                Default::default(),
                parse_quote!(Leaf),
                parse_quote!(crate::b::Other),
            ),
        ],
        &[(0, 1)],
    );
    let out = expanded_with(&g, module);
    assert!(
        out.contains(
            "decycle: the trait `crate::b::Other` of the graph is not routed in this module by its \
             last segment; add `#[decycle] use crate::b::Other;` (or mark the module's trait \
             `#[decycle]`)"
        ),
        "{out}"
    );
}

/// `Stmt` and `self::Stmt` are two types to the graph, but would both be spelled `Stmt`: an error,
/// not a silent merge.
#[test]
fn two_nodes_with_one_name_are_an_error() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            #[decycle] pub trait Other {}
            pub struct Stmt;
            impl Tr for Stmt {}
            impl Other for self::Stmt {}
        }
    };
    let out = expanded(&m.clone(), m, &[parse_quote!(Tr), parse_quote!(Other)]);
    assert!(out.contains("compile_error"), "{out}");
    assert!(
        out.contains(
            "decycle: the graph has two node types named `Stmt`, `Stmt` and `self::Stmt`; \
             process_module_with_graph spells both `Stmt` in this module, so these must differ"
        ),
        "{out}"
    );
}

/// The rewrite keeps the impl's inline bounds and premises as written, qualified paths through a
/// `self::` trait included.
#[test]
fn a_qualified_path_is_kept_as_written() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl<T: Iterator<Item = <Stmt as self::Other>::Out>> self::Tr for Expr<T>
            where
                <Stmt as self::Other>::Out: Clone,
            {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr {}
            impl<T: Iterator<Item = <Stmt as self::Other>::Out>> Tr for Expr<T>
            where
                <Stmt as self::Other>::Out: Clone
            {}
        }
    };
    assert_eq!(
        expanded(&m.clone(), m, &[parse_quote!(self::Tr)]),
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
            "decycle: the graph has two node traits named `Parse`, `crate::a::Parse` and \
             `crate::b::Parse`"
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
            pub struct Leaf;
            pub struct Wrap<A, B>(A, B);
            pub struct Expr;
            impl self::Tr<self::Leaf> for self::Leaf {}
            impl self::Tr<self::Leaf> for self::Wrap<self::Leaf, crate::other::Leaf>
            where
                self::Leaf: self::Tr<self::Leaf>,
            {}
            impl self::Tr<u8> for self::Expr
            where
                self::Wrap<self::Leaf, crate::other::Leaf>: self::Tr<self::Leaf>,
            {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr<X> {}
            pub struct Leaf;
            pub struct Wrap<A, B>(A, B);
            pub struct Expr;
            impl Tr<Leaf> for Leaf {}
            impl Tr<Leaf> for Wrap<Leaf, crate::other::Leaf> where Leaf: Tr<Leaf> {}
            impl Tr<u8> for Expr where Wrap<Leaf, crate::other::Leaf>: Tr<Leaf> {}
        }
    };
    assert_eq!(
        expanded(&m.clone(), m, &[parse_quote!(self::Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// A bound is copied as written: its associated-type constraints (`Out = u8`) stay, whether the
/// bound is on a node type or peeled. They used to be dropped, since the bound was rebuilt from
/// the target's header.
#[test]
fn associated_type_constraints_are_kept() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr { type Out; }
            impl self::Tr for Expr where Stmt: self::Tr<Out = u8> {}
            impl self::Tr for Stmt {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr { type Out; }
            impl Tr for Expr where Stmt: Tr<Out = u8> {}
            impl Tr for Stmt {}
        }
    };
    assert_eq!(
        rewritten(m, &[parse_quote!(self::Tr)]),
        expected.to_token_stream().to_string()
    );

    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr<A> { type Out; }
            impl<A> self::Tr<A> for Expr where Vec<Stmt>: self::Tr<A, Out = u8> {}
            impl<A2> self::Tr<A2> for Stmt {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr<A> { type Out; }
            impl<A> Tr<A> for Expr where Vec<Stmt>: Tr<A, Out = u8> {}
            impl<A2> Tr<A2> for Stmt {}
        }
    };
    assert_eq!(
        rewritten(m, &[parse_quote!(self::Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// A lifetime the target's header leaves out (`Stmt<'_>`, `Tr<'_>`, `Leaf<&u8>`) never gets into
/// a where clause, where `'_` and a bare `&` are not allowed (`E0637`): the bound keeps its own
/// lifetimes.
#[test]
fn a_lifetime_left_out_of_a_header_stays_out_of_where_clauses() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr<'x> {}
            impl<'a> self::Tr<'a> for Expr<'a> where Stmt<'a>: self::Tr<'a> {}
            impl self::Tr<'_> for Stmt<'_> {}
            impl<'a> self::Tr<'a> for Wrap<'a> where Leaf<&'a u8>: self::Tr<'a> {}
            impl self::Tr<'_> for Leaf<&u8> {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr<'x> {}
            impl<'a> Tr<'a> for Expr<'a> where Stmt<'a>: Tr<'a> {}
            impl Tr<'_> for Stmt<'_> {}
            impl<'a> Tr<'a> for Wrap<'a> where Leaf<&'a u8>: Tr<'a> {}
            impl Tr<'_> for Leaf<&u8> {}
        }
    };
    assert_eq!(
        rewritten(m, &[parse_quote!(self::Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// A bound whose arguments the target's parameters could not be given back in (a const parameter
/// matched to a path, `K` to `consts::N`) is kept: it is copied, not rebuilt. It used to be dropped.
#[test]
fn a_bound_with_a_const_argument_is_kept() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl self::Tr for Expr where Stmt<consts::N, [u8; consts::N]>: self::Tr {}
            impl<const K: usize> self::Tr for Stmt<K, [u8; K]> {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr {}
            impl Tr for Expr where Stmt<consts::N, [u8; consts::N]>: Tr {}
            impl<const K: usize> Tr for Stmt<K, [u8; K]> {}
        }
    };
    assert_eq!(
        rewritten(m, &[parse_quote!(self::Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// Two impls of one trait for one type are two `in_module = true` nodes, matched by their whole
/// header, so each gets its own where clause. They used to share one where clause, which named the
/// other impl's parameters.
#[test]
fn two_impls_of_one_type_and_trait_keep_their_own_where_clauses() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr<X> {}
            impl<T: Clone> self::Tr<Vec<T>> for A where B: self::Tr<Vec<T>> {}
            impl<U: Copy> self::Tr<Option<U>> for A where U: Default {}
            impl<V> self::Tr<V> for B {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr<X> {}
            impl<T: Clone> Tr<Vec<T>> for A where B: Tr<Vec<T>> {}
            impl<U: Copy> Tr<Option<U>> for A where U: Default {}
            impl<V> Tr<V> for B {}
        }
    };
    assert_eq!(
        rewritten(m, &[parse_quote!(self::Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// An impl is the impl of an `in_module = true` node only when its whole header is the node's,
/// generic parameters included. A node with `in_module = false` is never matched to an impl, even
/// one with its self type and trait.
#[test]
fn only_an_in_module_true_nodes_whole_header_is_matched() {
    let module: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl<T> self::Tr for Expr<T> where u8: Copy {}
            impl self::Tr for Stmt where u16: Copy {}
        }
    };
    let g = hand_built(
        vec![
            node(
                true,
                parse_quote!(<T>),
                parse_quote!(Expr<T>),
                parse_quote!(self::Tr),
            ),
            node(
                false,
                Default::default(),
                parse_quote!(Stmt),
                parse_quote!(self::Tr),
            ),
        ],
        &[],
    );
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr {}
            impl<T> Tr for Expr<T> {}
            impl self::Tr for Stmt where u16: Copy {}
        }
    };
    assert_eq!(
        expanded_with(&g, module),
        expected.to_token_stream().to_string()
    );
}

/// An `in_module = true` node whose header no impl of the module has is an error: here the node
/// says `<U>` where the impl says `<T>`, as when a caller changes a header after building the
/// graph. Such a node used to be left out without a word, its impl emitted as written, so the
/// cycle the caller meant to hand over was not.
#[test]
fn an_in_module_true_node_with_no_impl_is_an_error() {
    let module: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl<T> Tr for Expr<T> where Stmt: Tr {}
            impl Tr for Stmt where Expr<u8>: Tr {}
        }
    };
    let items = &module.content.as_ref().unwrap().1;
    let mut g = analyze_items(items, &traits(&[parse_quote!(Tr)]), peel_generic_args);
    g.scope_mut(|mut ctx| {
        let first = ctx.node_indices().next().unwrap().to_ix();
        ctx.node_mut(first).generics = parse_quote!(<U>);
        ctx.node_mut(first).ty = parse_quote!(Expr<U>);
    });
    let out = expanded_with(&g, module);
    assert!(
        out.contains(
            "decycle: the graph has a node with `in_module = true` and the header \
             `impl<U> Tr for Expr<U>`, but the module has no impl with it; a node is matched to \
             the impl with its whole header, token for token, so build the graph from the impls \
             as they are given"
        ),
        "{out}"
    );
}

/// Two impls with one header, each under its own `#[cfg]`, are two nodes with one header. The
/// rebuild matches them in order, so each impl keeps its own bounds. It used to reject the graph
/// ("two nodes with `in_module = true` and the header"), though `analyze_items` made it.
#[test]
fn impls_with_one_header_take_its_nodes_in_order() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            pub struct Expr;
            #[cfg(all())]
            impl self::Tr for Expr where Stmt: self::Tr {}
            #[cfg(any())]
            impl self::Tr for Expr where Leaf: self::Tr, u8: Copy {}
            impl self::Tr for Stmt {}
            impl self::Tr for Leaf {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr {}
            pub struct Expr;
            #[cfg(all())]
            impl Tr for Expr where Stmt: Tr {}
            #[cfg(any())]
            impl Tr for Expr where u8: Copy, Leaf: Tr {}
            impl Tr for Stmt {}
            impl Tr for Leaf {}
        }
    };
    assert_eq!(
        rewritten(m, &[parse_quote!(self::Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// A hand-built graph that `analyze_items` would never give is a compile error that says what is
/// wrong, not a panic or a silent drop.
#[test]
fn a_malformed_graph_is_an_error() {
    let module = || -> ItemMod {
        parse_quote! {
            mod m {
                #[decycle] pub trait Tr {}
                impl Tr for Expr {}
                impl Tr for Stmt {}
            }
        }
    };
    let node_true = |ty: Type| node(true, Default::default(), ty, parse_quote!(Tr));
    let cases = [
        (
            hand_built(vec![node_true(empty_type())], &[]),
            "decycle: node 0 of the graph has an empty self type; every node needs a self type \
             and a trait",
        ),
        (
            hand_built(
                vec![
                    node_true(parse_quote!(Expr)),
                    node(false, Default::default(), parse_quote!(Stmt), empty_path()),
                ],
                &[(0, 1)],
            ),
            "decycle: node 1 of the graph has an empty trait; every node needs a self type and a \
             trait",
        ),
        (
            hand_built(
                vec![node_true(parse_quote!(Expr)), node_true(parse_quote!(Expr))],
                &[],
            ),
            "decycle: the graph has 2 nodes with `in_module = true` and the header \
             `impl Tr for Expr`, but the module has 1 impls with it; the nodes of one header are \
             matched to its impls in order, so there must be as many of each",
        ),
        (
            hand_built(vec![node_true(parse_quote!([Expr; 2]))], &[]),
            "decycle: node 0 of the graph has `in_module = true` and the self type `[Expr; 2]`, \
             which is not a path; an impl of the module is a node only when its self type is a \
             path",
        ),
        // It used to be left out.
        (
            hand_built(vec![node_true(parse_quote!(Leaf))], &[]),
            "decycle: the graph has a node with `in_module = true` and the header \
             `impl Tr for Leaf`, but the module has no impl with it",
        ),
        // A bound that does not parse again. It used to panic.
        (
            hand_built(
                vec![
                    node_true(parse_quote!(Expr)),
                    node(
                        false,
                        Default::default(),
                        Type::Verbatim(quote::quote!(Stmt extra)),
                        parse_quote!(Tr),
                    ),
                ],
                &[(0, 1)],
            ),
            "decycle: node 1 of the graph, `Stmt extra: Tr`, is written as a bound, but it does \
             not parse as a where predicate; a node's self type must be a type that can be the \
             bounded type of one",
        ),
    ];
    for (g, message) in cases {
        let out = expanded_with(&g, module());
        assert!(out.contains("compile_error"), "{out}");
        assert!(out.contains(message), "{out}");
    }
}

/// A bound on a type that is not a path, or on a qualified path, is written back as written, with
/// each node type in it spelled bare, at any depth: in an array, a tuple, a reference, and the type
/// before `as`. A path that names no node type (`self::Wrap`, `crate::other::Value`) stays as
/// written, and so does a premise.
#[test]
fn a_bound_on_a_type_that_is_not_a_path_spells_node_types_bare() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Parse<A> {}
            pub struct Expr<S>(S);
            pub struct Value<S>(S);
            pub struct Leaf;
            impl<S, A> self::Parse<A> for self::Expr<S>
            where
                [Box<self::Value<S>>; 2]: self::Parse<A>,
                (self::Value<S>, &'static self::Leaf): self::Parse<A>,
                <self::Wrap<self::Value<S>> as self::Proj>::Y: self::Parse<A>,
                [crate::other::Value<S>; 2]: self::Parse<A>,
            {}
            impl<S, A> self::Parse<A> for self::Value<S> {}
            impl<A> self::Parse<A> for self::Leaf {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Parse<A> {}
            pub struct Expr<S>(S);
            pub struct Value<S>(S);
            pub struct Leaf;
            impl<S, A> Parse<A> for Expr<S>
            where
                [crate::other::Value<S>; 2]: self::Parse<A>,
                [Box<Value<S>>; 2]: Parse<A>,
                (Value<S>, &'static Leaf): Parse<A>,
                <self::Wrap<Value<S>> as self::Proj>::Y: Parse<A>
            {}
            impl<S, A> Parse<A> for Value<S> {}
            impl<A> Parse<A> for Leaf {}
        }
    };
    assert_eq!(
        rewritten(m, &[parse_quote!(self::Parse)]),
        expected.to_token_stream().to_string()
    );
}

/// A hand-built `in_module = false` node of any type is written as it is, node types spelled bare.
#[test]
fn a_hand_built_in_module_false_node_of_any_type_is_copied() {
    let module: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            pub struct Stmt;
            impl self::Tr for Expr {}
            impl self::Tr for self::Stmt {}
        }
    };
    let g = hand_built(
        vec![
            node(
                true,
                Default::default(),
                parse_quote!(Expr),
                parse_quote!(self::Tr),
            ),
            node(
                true,
                Default::default(),
                parse_quote!(self::Stmt),
                parse_quote!(self::Tr),
            ),
            node(
                false,
                Default::default(),
                parse_quote!(<Alias as Proj<self::Stmt>>::Y),
                parse_quote!(self::Tr),
            ),
        ],
        &[(0, 2), (2, 1)],
    );
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr {}
            pub struct Stmt;
            impl Tr for Expr where <Alias as Proj<Stmt>>::Y: Tr {}
            impl Tr for Stmt {}
        }
    };
    assert_eq!(
        expanded_with(&g, module),
        expected.to_token_stream().to_string()
    );
}

/// An `in_module = false` node that an `in_module = true` node has an edge to is copied as written,
/// with node types and the trait spelled bare. Only the edges of the `in_module = true` node count;
/// those of an `in_module = false` node are not read.
#[test]
fn a_hand_built_in_module_false_node_is_copied_as_written() {
    let module: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr<X> {}
            pub struct Stmt;
            impl<A> self::Tr<A> for Expr where A: Clone {}
            impl self::Tr<u8> for self::Stmt {}
        }
    };
    let g = hand_built(
        vec![
            node(
                true,
                parse_quote!(<A>),
                parse_quote!(Expr),
                parse_quote!(self::Tr<A>),
            ),
            node(
                true,
                Default::default(),
                parse_quote!(self::Stmt),
                parse_quote!(self::Tr<u8>),
            ),
            node(
                false,
                parse_quote!(<A>),
                parse_quote!(Pair<self::Stmt, A>),
                parse_quote!(self::Tr<Vec<self::Stmt>>),
            ),
            node(
                false,
                parse_quote!(<A>),
                parse_quote!(self::Stmt),
                parse_quote!(self::Tr<u8>),
            ),
        ],
        &[(0, 2), (2, 3), (3, 1), (0, 2)],
    );
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr<X> {}
            pub struct Stmt;
            impl<A> Tr<A> for Expr where Pair<Stmt, A>: Tr<Vec<Stmt>> {}
            impl Tr<u8> for Stmt {}
        }
    };
    assert_eq!(
        expanded_with(&g, module),
        expected.to_token_stream().to_string()
    );
}

/// An edge between two `in_module = true` nodes writes the target's self type and trait, spelled
/// bare, as an edge to an `in_module = false` node with that spelling would. The same bound twice
/// is written once.
#[test]
fn an_edge_to_an_in_module_true_node_writes_its_type_and_trait() {
    let module: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr<X> {}
            pub struct Stmt;
            impl<A> self::Tr<A> for Expr where A: Clone {}
            impl self::Tr<u8> for self::Stmt {}
            impl self::Tr<u16> for Leaf {}
        }
    };
    let g = hand_built(
        vec![
            node(
                true,
                parse_quote!(<A>),
                parse_quote!(Expr),
                parse_quote!(self::Tr<A>),
            ),
            node(
                true,
                Default::default(),
                parse_quote!(self::Stmt),
                parse_quote!(self::Tr<u8>),
            ),
            node(
                false,
                parse_quote!(<A>),
                parse_quote!(self::Stmt),
                parse_quote!(self::Tr<u8>),
            ),
            node(
                true,
                Default::default(),
                parse_quote!(Leaf),
                parse_quote!(self::Tr<u16>),
            ),
        ],
        &[(0, 1), (0, 2), (0, 3), (1, 3)],
    );
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr<X> {}
            pub struct Stmt;
            impl<A> Tr<A> for Expr where Stmt: Tr<u8>, Leaf: Tr<u16> {}
            impl Tr<u8> for Stmt where Leaf: Tr<u16> {}
            impl Tr<u16> for Leaf {}
        }
    };
    assert_eq!(
        expanded_with(&g, module),
        expected.to_token_stream().to_string()
    );
}

/// An edge to an `in_module = true` node whose trait has `Self` in its arguments writes that `Self`
/// as the target's own type, as its header is written (`Stmt: Tr<Stmt>`), respelled like it. Copied
/// as `Tr<Self>` into another impl, `Self` would have been that impl's type.
#[test]
fn an_edge_to_a_header_with_self_in_its_trait_writes_the_targets_type() {
    let module: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr<X> {}
            impl Tr<Self> for self::Stmt {}
            impl Tr<u8> for Expr {}
        }
    };
    let g = hand_built(
        vec![
            node(
                true,
                Default::default(),
                parse_quote!(self::Stmt),
                parse_quote!(Tr<Self>),
            ),
            node(
                true,
                Default::default(),
                parse_quote!(Expr),
                parse_quote!(Tr<u8>),
            ),
        ],
        &[(1, 0)],
    );
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr<X> {}
            impl Tr<Stmt> for Stmt {}
            impl Tr<u8> for Expr where Stmt: Tr<Stmt> {}
        }
    };
    assert_eq!(
        expanded_with(&g, module),
        expected.to_token_stream().to_string()
    );
}

/// An impl whose bound is spelled as its own header has an edge to itself, which writes that
/// bound back, after the premises. The structural engine passes the module through as it is.
#[test]
fn a_self_loop_writes_the_impls_own_header() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl<T> self::Tr for List<T> where List<T>: self::Tr, T: Clone {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr {}
            impl<T> Tr for List<T> where T: Clone, List<T>: Tr {}
        }
    };
    assert_eq!(
        rewritten(m, &[parse_quote!(self::Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// `Wrap<Stmt>: Tr` reaches `impl Tr for Wrap<Stmt>`, and `Stmt` by peeling, so it stays an
/// `in_module = false` node, with that impl's whole header. The rebuild matches the impl to the
/// `in_module = true` node: it gets that node's premise (`u8: Copy`), not the edges of the
/// `in_module = false` node.
#[test]
fn an_impl_is_matched_to_its_in_module_true_node_not_an_in_module_false_one() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr {}
            impl self::Tr for Wrap<Stmt> where u8: Copy {}
            impl self::Tr for Stmt {}
            impl self::Tr for Expr where Wrap<Stmt>: self::Tr {}
        }
    };
    let g = analyze_items(
        &m.content.as_ref().unwrap().1,
        &traits(&[parse_quote!(self::Tr)]),
        peel_generic_args,
    );
    // Node 0 is the impl `Wrap<Stmt>: Tr`, node 3 the bound `Wrap<Stmt>: Tr` of `Expr`'s impl.
    let nodes: Vec<ObligationNode> = g.scope(|ctx| {
        ctx.node_indices()
            .map(|ix| ctx.node(ix.to_ix()).clone())
            .collect()
    });
    let header = |n: &ObligationNode| {
        [
            n.generics.params.to_token_stream().to_string(),
            n.ty.to_token_stream().to_string(),
            n.trait_path.to_token_stream().to_string(),
        ]
    };
    assert_eq!(nodes.len(), 4);
    assert_eq!(header(&nodes[0]), header(&nodes[3]));
    assert_eq!((nodes[0].in_module, nodes[3].in_module), (true, false));
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr {}
            impl Tr for Wrap<Stmt> where u8: Copy {}
            impl Tr for Stmt {}
            impl Tr for Expr where Wrap<Stmt>: Tr {}
        }
    };
    assert_eq!(expanded_with(&g, m), expected.to_token_stream().to_string());
}

/// A bound under `for<..>` is written back under its binder, on the predicate: a whole bound, a
/// part peeled from one (`for<'r> Sub<'r>`, one node with the first bound), and a bound whose
/// `for<..>` was written on the bound. The predicate's premise keeps its binder as written.
#[test]
fn a_binder_is_written_back() {
    let m: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr<A> {}
            impl<A> self::Tr<A> for List
            where
                for<'r> Sub<'r>: self::Tr<A> + Clone,
                for<'r> Box<Sub<'r>>: self::Tr<A>,
                Leaf: for<'r> self::Tr<&'r u8>,
            {}
            impl<'r, A> self::Tr<A> for Sub<'r> {}
            impl<'a> self::Tr<&'a u8> for Leaf {}
        }
    };
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr<A> {}
            impl<A> Tr<A> for List
            where
                for<'r> Sub<'r>: Clone,
                for<'r> Sub<'r>: Tr<A>,
                for<'r> Box<Sub<'r>>: Tr<A>,
                for<'r> Leaf: Tr<&'r u8>
            {}
            impl<'r, A> Tr<A> for Sub<'r> {}
            impl<'a> Tr<&'a u8> for Leaf {}
        }
    };
    assert_eq!(
        rewritten(m, &[parse_quote!(self::Tr)]),
        expected.to_token_stream().to_string()
    );
}

/// A hand-built `in_module = false` node with a binder is written under it, node types spelled bare
/// as in any bound.
#[test]
fn a_hand_built_binder_is_written_back() {
    let module: ItemMod = parse_quote! {
        mod m {
            #[decycle] pub trait Tr<X> {}
            pub struct Sub<'r>(&'r u8);
            impl<A> self::Tr<A> for List {}
            impl<'r, A> self::Tr<A> for self::Sub<'r> {}
        }
    };
    let g = hand_built(
        vec![
            node(
                true,
                parse_quote!(<A>),
                parse_quote!(List),
                parse_quote!(self::Tr<A>),
            ),
            node(
                true,
                parse_quote!(<'r, A>),
                parse_quote!(self::Sub<'r>),
                parse_quote!(self::Tr<A>),
            ),
            ObligationNode {
                binder: Some(parse_quote!(for<'s>)),
                ..node(
                    false,
                    parse_quote!(<A>),
                    parse_quote!(Box<self::Sub<'s>>),
                    parse_quote!(self::Tr<A>),
                )
            },
        ],
        &[(0, 2), (2, 1)],
    );
    let expected: ItemMod = parse_quote! {
        mod m {
            pub trait Tr<X> {}
            pub struct Sub<'r>(&'r u8);
            impl<A> Tr<A> for List where for<'s> Box<Sub<'s>>: Tr<A> {}
            impl<'r, A> Tr<A> for Sub<'r> {}
        }
    };
    assert_eq!(
        expanded_with(&g, module),
        expected.to_token_stream().to_string()
    );
}
