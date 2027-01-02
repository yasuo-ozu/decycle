//! `process_module_with_graph` in the three engines: the cycle comes from `analysis::analyze_items`
//! (or `analysis::analyze_announced`, for the flatten-bounds engine), not from how the module
//! spells it.
//!
//! Every module here spells its traits by path, in impl headers and in bounds, as generated code
//! does: a trait outside the module by its full path (`crate::boxed::Tr`), and the module's own
//! trait and types as `self::X`, the only path to them that the rebuild takes for them. The plain
//! engines read such a module as "no cycle" (a path is the opt-out), so it would overflow
//! (`E0275`). `expand_bridge::ranked_with_graph(..)` and `expand_bridge::structural_with_graph(..)`
//! build the graph for the listed traits and expand the module with it. The flatten-bounds tests
//! are at the end.

#![allow(dead_code)]

/// A two-type cycle through `Box`, with the module's own trait spelled `self::Tr`.
macro_rules! qualified {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(self::Tr)]
        pub mod $m {
            #[decycle]
            pub trait Tr {
                fn depth(&self) -> usize;
            }

            pub enum Expr {
                Lit,
                Nest(Box<Stmt>),
            }

            pub enum Stmt {
                E(Box<Expr>),
            }

            impl self::Tr for Expr
            where
                Stmt: self::Tr,
            {
                fn depth(&self) -> usize {
                    match self {
                        Expr::Lit => 0,
                        Expr::Nest(s) => s.depth() + 1,
                    }
                }
            }

            impl self::Tr for Stmt
            where
                Expr: self::Tr,
            {
                fn depth(&self) -> usize {
                    match self {
                        Stmt::E(e) => e.depth(),
                    }
                }
            }
        }
    };
}

qualified!(qualified_ranked, ranked_with_graph);
qualified!(qualified_structural, structural_with_graph);

macro_rules! check_qualified {
    ($m:ident) => {{
        use $m::{Expr, Stmt, Tr};
        let mut e = Expr::Lit;
        for _ in 0..30 {
            e = Expr::Nest(Box::new(Stmt::E(Box::new(e))));
        }
        assert_eq!(e.depth(), 30, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_takes_a_fully_qualified_cycle_from_the_graph() {
    // `recurse_level` is 2 in the bridge: 30 levels run past the floor.
    check_qualified!(qualified_ranked);
}

#[test]
fn structural_takes_a_fully_qualified_cycle_from_the_graph() {
    check_qualified!(qualified_structural);
}

pub mod lexer {
    #[derive(Clone, Debug)]
    pub struct Integer(pub i64);
}

pub mod parse {
    /// A parser over input `A`, defined outside the generated modules.
    #[decycle::decycle]
    pub trait Parse<A> {
        fn parse(&self, input: &A) -> i64;
    }

    impl<A, T: crate::parse::Parse<A>> crate::parse::Parse<A> for ::std::boxed::Box<T> {
        fn parse(&self, input: &A) -> i64 {
            (**self).parse(input)
        }
    }

    impl<A, T: crate::parse::Parse<A>> crate::parse::Parse<A> for ::std::vec::Vec<T> {
        fn parse(&self, input: &A) -> i64 {
            self.iter().map(|t| t.parse(input)).sum()
        }
    }

    impl<A> crate::parse::Parse<A> for crate::lexer::Integer {
        fn parse(&self, _input: &A) -> i64 {
            self.0
        }
    }
}

/// syan-like generated code: a foreign generic trait, wrappers (`Box`, `Vec`) implemented outside
/// the module, a foreign leaf type, and premises only one member states.
macro_rules! grammar {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(crate::parse::Parse)]
        pub(crate) mod $m {
            #[decycle]
            use crate::parse::Parse;

            pub(crate) enum Expr {
                Lit(crate::lexer::Integer),
                Neg(Box<Expr>),
                Block(Vec<Stmt>),
            }

            pub(crate) enum Stmt {
                Expr(Expr),
                Group(Group),
            }

            pub(crate) struct Group {
                pub(crate) items: Vec<Expr>,
                pub(crate) scale: i64,
            }

            impl<A> crate::parse::Parse<A> for Expr
            where
                Box<Expr>: crate::parse::Parse<A>,
                Vec<Stmt>: crate::parse::Parse<A>,
                crate::lexer::Integer: crate::parse::Parse<A>,
            {
                fn parse(&self, input: &A) -> i64 {
                    match self {
                        Expr::Lit(i) => crate::parse::Parse::parse(i, input),
                        Expr::Neg(e) => -e.parse(input),
                        Expr::Block(stmts) => stmts.iter().map(|s| s.parse(input)).sum(),
                    }
                }
            }

            impl<A> crate::parse::Parse<A> for Stmt
            where
                Expr: crate::parse::Parse<A>,
                Group: crate::parse::Parse<A>,
            {
                fn parse(&self, input: &A) -> i64 {
                    match self {
                        Stmt::Expr(e) => e.parse(input),
                        Stmt::Group(g) => g.parse(input),
                    }
                }
            }

            impl<A> crate::parse::Parse<A> for Group
            where
                Vec<Expr>: crate::parse::Parse<A>,
                A: ::core::clone::Clone,
            {
                fn parse(&self, input: &A) -> i64 {
                    let copy = input.clone();
                    self.scale * self.items.iter().map(|e| e.parse(&copy)).sum::<i64>()
                }
            }
        }
    };
}

grammar!(grammar_ranked, ranked_with_graph);
grammar!(grammar_structural, structural_with_graph);

#[derive(Clone)]
struct Tok;

macro_rules! check_grammar {
    ($m:ident) => {{
        use crate::lexer::Integer;
        use crate::parse::Parse;
        use $m::{Expr, Group, Stmt};
        let group = Group {
            items: vec![Expr::Lit(Integer(3)), Expr::Lit(Integer(4))],
            scale: 2,
        };
        let e = Expr::Neg(Box::new(Expr::Block(vec![
            Stmt::Expr(Expr::Lit(Integer(1))),
            Stmt::Group(group),
        ])));
        assert_eq!(e.parse(&Tok), -15, "{}", stringify!($m));
        let mut deep = Expr::Lit(Integer(1));
        for _ in 0..40 {
            deep = Expr::Block(vec![Stmt::Group(Group {
                items: vec![deep],
                scale: 1,
            })]);
        }
        assert_eq!(deep.parse(&Tok), 1, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_peels_wrappers_from_the_graph() {
    check_grammar!(grammar_ranked);
}

#[test]
fn structural_peels_wrappers_from_the_graph() {
    check_grammar!(grammar_structural);
}

/// A generic cycle: the graph's edges carry the bound's type arguments (`<S>`) and trait
/// arguments (`<A>`), which differ from the target impl's own names (`S2`, `A2`).
macro_rules! generic {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(self::Parse)]
        pub mod $m {
            #[decycle]
            pub trait Parse<A> {
                fn parse(&self, input: &A) -> usize;
            }

            pub struct Expr<S>(pub S, pub Option<Box<Stmt<S>>>);
            pub struct Stmt<S>(pub Option<Box<Expr<S>>>);

            impl<S: ::core::clone::Clone, A> self::Parse<A> for self::Expr<S>
            where
                self::Stmt<S>: self::Parse<A>,
                A: ::core::fmt::Debug,
            {
                fn parse(&self, input: &A) -> usize {
                    let _shown = ::std::format!("{:?}", input);
                    let _copy = self.0.clone();
                    self.1.as_ref().map_or(0, |s| s.parse(input) + 1)
                }
            }

            impl<S2, A2> self::Parse<A2> for self::Stmt<S2>
            where
                self::Expr<S2>: self::Parse<A2>,
            {
                fn parse(&self, input: &A2) -> usize {
                    self.0.as_ref().map_or(0, |e| e.parse(input))
                }
            }
        }
    };
}

generic!(generic_ranked, ranked_with_graph);
generic!(generic_structural, structural_with_graph);

macro_rules! check_generic {
    ($m:ident) => {{
        use $m::{Expr, Parse, Stmt};
        let mut e = Expr(0u8, None);
        for k in 1..=25u8 {
            e = Expr(k, Some(Box::new(Stmt(Some(Box::new(e))))));
        }
        assert_eq!(e.parse(&"input"), 25, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_keeps_the_arguments_of_a_generic_cycle() {
    check_generic!(generic_ranked);
}

#[test]
fn structural_keeps_the_arguments_of_a_generic_cycle() {
    check_generic!(generic_structural);
}

/// A cycle through two traits: `Expr: Eval` needs `Term: Size`, which needs `Expr: Eval`.
macro_rules! cross {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(self::Eval, self::Size)]
        pub mod $m {
            #[decycle]
            pub trait Eval {
                fn eval(&self) -> i64;
            }

            #[decycle]
            pub trait Size {
                fn size(&self) -> usize;
            }

            pub enum Expr {
                Lit(i64),
                Of(Box<Term>),
            }

            pub struct Term(pub Vec<Expr>);

            impl self::Eval for Expr
            where
                Term: self::Size,
            {
                fn eval(&self) -> i64 {
                    match self {
                        Expr::Lit(n) => *n,
                        Expr::Of(t) => t.size() as i64,
                    }
                }
            }

            impl self::Size for Term
            where
                Expr: self::Eval,
            {
                fn size(&self) -> usize {
                    self.0.iter().map(|e| e.eval() as usize).sum::<usize>() + 1
                }
            }
        }
    };
}

cross!(cross_ranked, ranked_with_graph);
cross!(cross_structural, structural_with_graph);

macro_rules! check_cross {
    ($m:ident) => {{
        use $m::{Eval, Expr, Term};
        let mut e = Expr::Lit(2);
        for _ in 0..20 {
            e = Expr::Of(Box::new(Term(vec![e, Expr::Lit(1)])));
        }
        // Each level adds the `Lit(1)` and the `+ 1` of `size`.
        assert_eq!(e.eval(), 2 + 20 * 2, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_takes_a_cross_trait_cycle_from_the_graph() {
    check_cross!(cross_ranked);
}

#[test]
fn structural_takes_a_cross_trait_cycle_from_the_graph() {
    check_cross!(cross_structural);
}

/// A premise with a qualified path through a `self::` trait is kept as written, and still compiles
/// (`<Stmt as self::Other>::Out`, never `<Stmt as Other::Out>`).
macro_rules! qualified_premise {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(self::Tr)]
        pub mod $m {
            #[decycle]
            pub trait Tr {
                fn depth(&self) -> usize;
            }

            pub trait Other {
                type Out;
            }

            pub struct Expr(pub Option<Box<Stmt>>);
            pub struct Stmt(pub Option<Box<Expr>>);

            impl Other for Stmt {
                type Out = u8;
            }

            impl self::Tr for Expr
            where
                Stmt: self::Tr,
                <Stmt as self::Other>::Out: ::core::clone::Clone,
            {
                fn depth(&self) -> usize {
                    self.0.as_ref().map_or(0, |s| s.depth() + 1)
                }
            }

            impl self::Tr for Stmt
            where
                Expr: self::Tr,
            {
                fn depth(&self) -> usize {
                    self.0.as_ref().map_or(0, |e| e.depth())
                }
            }
        }
    };
}

qualified_premise!(qualified_premise_ranked, ranked_with_graph);
qualified_premise!(qualified_premise_structural, structural_with_graph);

macro_rules! check_qualified_premise {
    ($m:ident) => {{
        use $m::{Expr, Stmt, Tr};
        let mut e = Expr(None);
        for _ in 0..10 {
            e = Expr(Some(Box::new(Stmt(Some(Box::new(e))))));
        }
        assert_eq!(e.depth(), 10, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_keeps_a_qualified_path_through_a_self_trait() {
    check_qualified_premise!(qualified_premise_ranked);
}

#[test]
fn structural_keeps_a_qualified_path_through_a_self_trait() {
    check_qualified_premise!(qualified_premise_structural);
}

/// A node's header names another node type by path inside its arguments
/// (`self::Wrap<self::Leaf>`). The bound toward it spells that type bare (`Wrap<Leaf>`), so the
/// header must too: the ranked engine panicked at run time ("re-entry fn not registered") when it
/// did not.
macro_rules! qualified_args {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(self::Tr)]
        pub mod $m {
            #[decycle]
            pub trait Tr {
                fn depth(&self) -> usize;
            }

            pub struct Leaf;
            pub struct Wrap<T>(pub T, pub Option<Box<Expr>>);
            pub struct Expr(pub Option<Box<Wrap<Leaf>>>);

            impl self::Tr for self::Leaf {
                fn depth(&self) -> usize {
                    0
                }
            }

            impl self::Tr for self::Wrap<self::Leaf>
            where
                self::Expr: self::Tr,
                self::Leaf: self::Tr,
            {
                fn depth(&self) -> usize {
                    self.0.depth() + self.1.as_ref().map_or(0, |e| e.depth() + 1)
                }
            }

            impl self::Tr for self::Expr
            where
                self::Wrap<self::Leaf>: self::Tr,
            {
                fn depth(&self) -> usize {
                    self.0.as_ref().map_or(0, |w| w.depth())
                }
            }
        }
    };
}

qualified_args!(qualified_args_ranked, ranked_with_graph);
qualified_args!(qualified_args_structural, structural_with_graph);

macro_rules! check_qualified_args {
    ($m:ident) => {{
        use $m::{Expr, Leaf, Tr, Wrap};
        let mut e = Expr(None);
        for _ in 0..20 {
            e = Expr(Some(Box::new(Wrap(Leaf, Some(Box::new(e))))));
        }
        assert_eq!(e.depth(), 20, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_spells_node_types_in_a_headers_arguments_bare() {
    check_qualified_args!(qualified_args_ranked);
}

#[test]
fn structural_spells_node_types_in_a_headers_arguments_bare() {
    check_qualified_args!(qualified_args_structural);
}

/// Target headers that leave a lifetime out (`Stmt<'_>`, `Leaf<&u8>`). The bound toward such a
/// header used to be rebuilt from it, which put `'_` or a bare `&` in a where clause (`E0637`).
/// Now the bound is copied as written (`Stmt<'a>`, `Leaf<&'a u8>`).
macro_rules! anon_lifetime {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(self::Tr)]
        pub mod $m {
            #[decycle]
            pub trait Tr {
                fn depth(&self) -> usize;
            }

            pub struct Expr<'a>(pub Option<&'a Stmt<'a>>);
            pub struct Stmt<'a>(pub Option<&'a Expr<'a>>);
            pub struct Wrap<'a>(pub Option<Box<Leaf<&'a u8>>>);
            pub struct Leaf<T>(pub T);

            impl<'a> self::Tr for Expr<'a>
            where
                Stmt<'a>: self::Tr,
            {
                fn depth(&self) -> usize {
                    self.0.map_or(0, |s| s.depth() + 1)
                }
            }

            impl self::Tr for Stmt<'_>
            where
                Expr<'static>: self::Tr,
            {
                fn depth(&self) -> usize {
                    0
                }
            }

            impl<'a> self::Tr for Wrap<'a>
            where
                Leaf<&'a u8>: self::Tr,
            {
                fn depth(&self) -> usize {
                    self.0.as_ref().map_or(0, |l| l.depth() + 1)
                }
            }

            impl self::Tr for Leaf<&u8> {
                fn depth(&self) -> usize {
                    *self.0 as usize
                }
            }
        }
    };
}

anon_lifetime!(anon_lifetime_ranked, ranked_with_graph);
anon_lifetime!(anon_lifetime_structural, structural_with_graph);

macro_rules! check_anon_lifetime {
    ($m:ident) => {{
        use $m::{Expr, Leaf, Stmt, Tr, Wrap};
        let stmt = Stmt(None);
        assert_eq!(Expr(Some(&stmt)).depth(), 1, "{}", stringify!($m));
        let three = 3u8;
        assert_eq!(
            Wrap(Some(Box::new(Leaf(&three)))).depth(),
            4,
            "{}",
            stringify!($m)
        );
    }};
}

#[test]
fn ranked_copies_a_bound_toward_a_header_that_leaves_a_lifetime_out() {
    check_anon_lifetime!(anon_lifetime_ranked);
}

#[test]
fn structural_copies_a_bound_toward_a_header_that_leaves_a_lifetime_out() {
    check_anon_lifetime!(anon_lifetime_structural);
}

/// A target header with `'_` in its trait (`impl Tr<'_> for Stmt`). The bound toward it used to
/// get `Tr<'_>` (`E0637`). The ranked engine rejects such a header even in a plain module
/// (`E0637`), so this runs on the structural engine only.
#[expand_bridge::structural_with_graph(self::Tr)]
pub mod anon_trait_lifetime {
    #[decycle]
    pub trait Tr<'x> {
        fn depth(&self, s: &'x str) -> usize;
    }

    pub struct Expr(pub Option<Box<Stmt>>);
    pub struct Stmt(pub Option<Box<Expr>>);

    impl<'a> self::Tr<'a> for Expr
    where
        Stmt: self::Tr<'a>,
    {
        fn depth(&self, s: &'a str) -> usize {
            self.0.as_ref().map_or(0, |t| t.depth(s) + 1)
        }
    }

    impl self::Tr<'_> for Stmt {
        fn depth(&self, s: &str) -> usize {
            s.len()
        }
    }
}

#[test]
fn structural_copies_a_bound_toward_a_header_with_an_anonymous_trait_lifetime() {
    use anon_trait_lifetime::{Expr, Stmt, Tr};
    assert_eq!(Expr(Some(Box::new(Stmt(None)))).depth("abc"), 4);
}

pub mod boxed {
    #[decycle::decycle]
    pub trait Tr {
        fn depth(&self) -> usize;
    }

    impl<T: crate::boxed::Tr> crate::boxed::Tr for ::std::boxed::Box<T> {
        fn depth(&self) -> usize {
            (**self).depth()
        }
    }
}

pub mod other_ranked {
    pub struct Leaf(pub u8);
}

pub mod other_structural {
    pub struct Leaf(pub u8);
}

/// Modules with the names of the modules below, so a path to their `Leaf` goes through a module
/// named as the one it is written in.
pub mod outer_ranked {
    pub mod foreign_named_ranked {
        pub struct Leaf(pub u8);
    }
}

pub mod outer_structural {
    pub mod foreign_named_structural {
        pub struct Leaf(pub u8);
    }
}

/// Whether `T: crate::boxed::Tr`, asked without requiring it: the inherent `IMPLS` exists only when
/// `T: Tr`, and then shadows the trait's.
struct Impls<T>(::core::marker::PhantomData<T>);
trait NoImpl {
    const IMPLS: bool = false;
}
impl<T> NoImpl for Impls<T> {}
impl<T: crate::boxed::Tr> Impls<T> {
    const IMPLS: bool = true;
}

/// An impl for another module's type, spelled by path, in a module with a type of the same name.
/// The rebuild leaves `crate::$other::Leaf` as written. It used to spell it `Leaf`, which moved the
/// impl to the module's own `Leaf`: `crate::$other::Leaf` lost it, and the module's `Leaf` got it.
/// It did so still for a path through a module named as this one
/// (`crate::outer_ranked::foreign_named_ranked::Leaf` in `mod foreign_named_ranked`), taken on
/// trust to be this module's own: the body's call on that `Leaf` failed (`E0277`).
macro_rules! foreign_leaf {
    ($m:ident, $bridge:ident, $($other:ident)::+) => {
        #[expand_bridge::$bridge(crate::boxed::Tr)]
        pub mod $m {
            #[decycle]
            use crate::boxed::Tr;

            /// Unrelated to `crate::$other::Leaf`.
            pub struct Leaf;
            pub struct Expr(pub crate::$($other)::+::Leaf, pub Option<Box<Stmt>>);
            pub struct Stmt(pub Box<Expr>);

            impl crate::boxed::Tr for crate::$($other)::+::Leaf {
                fn depth(&self) -> usize {
                    self.0 as usize
                }
            }

            impl crate::boxed::Tr for Expr
            where
                Stmt: crate::boxed::Tr,
                crate::$($other)::+::Leaf: crate::boxed::Tr,
            {
                fn depth(&self) -> usize {
                    <crate::$($other)::+::Leaf as crate::boxed::Tr>::depth(&self.0)
                        + self.1.as_ref().map_or(0, |s| s.depth() + 1)
                }
            }

            impl crate::boxed::Tr for Stmt
            where
                Expr: crate::boxed::Tr,
            {
                fn depth(&self) -> usize {
                    self.0.depth()
                }
            }
        }
    };
}

foreign_leaf!(foreign_leaf_ranked, ranked_with_graph, other_ranked);
foreign_leaf!(
    foreign_leaf_structural,
    structural_with_graph,
    other_structural
);
foreign_leaf!(
    foreign_named_ranked,
    ranked_with_graph,
    outer_ranked::foreign_named_ranked
);
foreign_leaf!(
    foreign_named_structural,
    structural_with_graph,
    outer_structural::foreign_named_structural
);

macro_rules! check_foreign_leaf {
    ($m:ident, $($other:ident)::+) => {{
        use $m::{Expr, Leaf, Stmt};
        let mut e = Expr($($other)::+::Leaf(1), None);
        for _ in 0..30 {
            e = Expr($($other)::+::Leaf(0), Some(Box::new(Stmt(Box::new(e)))));
        }
        assert_eq!(crate::boxed::Tr::depth(&e), 31, "{}", stringify!($m));
        assert!(Impls::<$($other)::+::Leaf>::IMPLS, "{}", stringify!($m));
        assert!(!Impls::<Leaf>::IMPLS, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_keeps_an_impl_for_another_modules_type_on_it() {
    check_foreign_leaf!(foreign_leaf_ranked, other_ranked);
    check_foreign_leaf!(foreign_named_ranked, outer_ranked::foreign_named_ranked);
}

#[test]
fn structural_keeps_an_impl_for_another_modules_type_on_it() {
    check_foreign_leaf!(foreign_leaf_structural, other_structural);
    check_foreign_leaf!(
        foreign_named_structural,
        outer_structural::foreign_named_structural
    );
}

pub mod tupled {
    #[decycle::decycle]
    pub trait ForRanked {
        fn depth(&self) -> usize;
    }

    #[decycle::decycle]
    pub trait ForStructural {
        fn depth(&self) -> usize;
    }
}

/// A wrapper the module implements for a type that is not a path, `(X, Y)`, with the trait spelled
/// by path as generated code spells it. Such an impl is no node, but the rebuild spells its trait
/// bare, as a node's, since the engines read the wrapper by its trait: the cycle through
/// `(Stmt, Leaf): Tr` is one to them. Left as written, it was an opt-out to the ranked engine,
/// which then found no method for the tuple (`E0599`). Each engine has a trait of its own, as the
/// two impls for `(X, Y)` would overlap.
macro_rules! tuple_wrapper {
    ($m:ident, $bridge:ident, $tr:ident) => {
        #[expand_bridge::$bridge(crate::tupled::$tr)]
        pub mod $m {
            #[decycle]
            use crate::tupled::$tr;

            pub struct Expr(pub Option<Box<(Stmt, Leaf)>>);
            pub struct Stmt(pub Expr);
            pub struct Leaf;

            impl<X: $tr, Y: $tr> crate::tupled::$tr for (X, Y) {
                fn depth(&self) -> usize {
                    self.0.depth() + self.1.depth()
                }
            }

            impl crate::tupled::$tr for Leaf {
                fn depth(&self) -> usize {
                    10
                }
            }

            impl crate::tupled::$tr for Expr
            where
                (Stmt, Leaf): crate::tupled::$tr,
            {
                fn depth(&self) -> usize {
                    self.0.as_ref().map_or(0, |pair| pair.depth() + 1)
                }
            }

            impl crate::tupled::$tr for Stmt
            where
                Expr: crate::tupled::$tr,
            {
                fn depth(&self) -> usize {
                    self.0.depth()
                }
            }
        }
    };
}

tuple_wrapper!(tuple_wrapper_ranked, ranked_with_graph, ForRanked);
tuple_wrapper!(
    tuple_wrapper_structural,
    structural_with_graph,
    ForStructural
);

macro_rules! check_tuple_wrapper {
    ($m:ident, $tr:ident) => {{
        use $m::{Expr, Leaf, Stmt};
        let mut e = Expr(None);
        for _ in 0..30 {
            e = Expr(Some(Box::new((Stmt(e), Leaf))));
        }
        // Each level adds the `Leaf` and the `+ 1` of `Expr`.
        assert_eq!(crate::tupled::$tr::depth(&e), 30 * 11, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_takes_a_cycle_through_a_tuple_wrapper_spelled_by_path() {
    check_tuple_wrapper!(tuple_wrapper_ranked, ForRanked);
}

#[test]
fn structural_takes_a_cycle_through_a_tuple_wrapper_spelled_by_path() {
    check_tuple_wrapper!(tuple_wrapper_structural, ForStructural);
}

/// A cycle written with `Self` inside the bound (`Box<Self>: Tr`). `Self` there is the impl's type,
/// so the bound reaches the impl, and the rebuild writes it `Box<List>: Tr`. It used to stay a
/// premise, spelled `crate::boxed::Tr`, which the engine read as an opt-out (`E0275`). The ranked
/// engine overflows on `Box<Self>: Tr` even in a plain module (`E0275`), but takes `Box<List>: Tr`,
/// so the graph makes this cycle work on both engines.
macro_rules! self_list {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(crate::boxed::Tr)]
        pub mod $m {
            #[decycle]
            use crate::boxed::Tr;

            pub struct List(pub Option<Box<List>>);

            impl crate::boxed::Tr for List
            where
                Box<Self>: crate::boxed::Tr,
            {
                fn depth(&self) -> usize {
                    self.0.as_ref().map_or(0, |b| b.depth() + 1)
                }
            }
        }
    };
}

self_list!(self_list_ranked, ranked_with_graph);
self_list!(self_list_structural, structural_with_graph);

macro_rules! check_self_list {
    ($m:ident) => {{
        use crate::boxed::Tr;
        let mut l = $m::List(None);
        for _ in 0..30 {
            l = $m::List(Some(Box::new(l)));
        }
        assert_eq!(l.depth(), 30, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_takes_a_cycle_through_box_of_self() {
    check_self_list!(self_list_ranked);
}

#[test]
fn structural_takes_a_cycle_through_box_of_self() {
    check_self_list!(self_list_structural);
}

/// The same through a self type that leaves its lifetime out (`Sub<'_>`). `Self` cannot be written
/// as `Sub<'_>` in a where clause, so the rebuild names the lifetime in the header and writes the
/// bound with it (`Box<Sub<'__decycle_self_0>>: Tr`). It used to write `Box<Sub<'_>>: Tr`, which
/// failed with `E0637` on the ranked engine.
macro_rules! self_sub {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(crate::boxed::Tr)]
        pub mod $m {
            #[decycle]
            use crate::boxed::Tr;

            pub struct List(pub Option<Box<List>>);
            pub struct Sub<'a>(pub &'a List);

            impl crate::boxed::Tr for Sub<'_>
            where
                Box<Self>: crate::boxed::Tr,
            {
                fn depth(&self) -> usize {
                    let next = (self.0).0.as_ref();
                    next.map_or(0, |l| {
                        let boxed: Box<Self> = ::std::boxed::Box::new(Sub(l));
                        boxed.depth() + 1
                    })
                }
            }
        }
    };
}

self_sub!(self_sub_ranked, ranked_with_graph);
self_sub!(self_sub_structural, structural_with_graph);

macro_rules! check_self_sub {
    ($m:ident) => {{
        use crate::boxed::Tr;
        let mut l = $m::List(None);
        for _ in 0..30 {
            l = $m::List(Some(Box::new(l)));
        }
        assert_eq!($m::Sub(&l).depth(), 30, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_takes_a_cycle_through_box_of_self_with_a_lifetime_left_out() {
    check_self_sub!(self_sub_ranked);
}

#[test]
fn structural_takes_a_cycle_through_box_of_self_with_a_lifetime_left_out() {
    check_self_sub!(self_sub_structural);
}

pub mod generic_tr {
    #[decycle::decycle]
    pub trait Tr<A> {
        fn n(&self) -> usize;
    }

    #[decycle::decycle]
    pub trait TrB {
        fn b(&self, d: usize) -> usize;
    }
}

/// `Self` in each place of a bound is the impl's type: in the trait's arguments
/// (`Stmt: Tr<Self>` in `impl Tr<Stmt> for Expr`), inside the bounded type (`Wrap<Self>`, toward
/// `impl Tr<u8> for Wrap<Expr>`), and as the whole bounded type (`Self: TrB`, toward
/// `impl TrB for Expr`). Each of these cycles used to be missed (`E0275`): `Self` was compared as
/// written, and a whole `Self` was always a premise.
macro_rules! self_cycles {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(crate::generic_tr::Tr, crate::generic_tr::TrB)]
        pub mod $m {
            #[decycle]
            use crate::generic_tr::{Tr, TrB};

            pub struct Expr(pub Option<Box<Stmt>>, pub Option<Box<Wrap<Expr>>>);
            pub struct Stmt(pub Box<Expr>);
            pub struct Wrap<T>(pub T);

            impl crate::generic_tr::Tr<Expr> for Stmt
            where
                Expr: crate::generic_tr::Tr<Stmt>,
            {
                fn n(&self) -> usize {
                    <Expr as crate::generic_tr::Tr<Stmt>>::n(&self.0)
                }
            }

            impl crate::generic_tr::Tr<Stmt> for Expr
            where
                Stmt: crate::generic_tr::Tr<Self>,
                Wrap<Self>: crate::generic_tr::Tr<u8>,
            {
                fn n(&self) -> usize {
                    1 + self
                        .0
                        .as_ref()
                        .map_or(0, |s| <Stmt as crate::generic_tr::Tr<Expr>>::n(s))
                        + self
                            .1
                            .as_ref()
                            .map_or(0, |w| <Wrap<Expr> as crate::generic_tr::Tr<u8>>::n(w))
                }
            }

            impl crate::generic_tr::Tr<u8> for Wrap<Expr>
            where
                Expr: crate::generic_tr::Tr<Stmt>,
            {
                fn n(&self) -> usize {
                    <Expr as crate::generic_tr::Tr<Stmt>>::n(&self.0)
                }
            }

            impl crate::generic_tr::TrB for Expr
            where
                Self: crate::generic_tr::Tr<Stmt>,
                Self: crate::generic_tr::TrB,
            {
                fn b(&self, d: usize) -> usize {
                    if d == 0 {
                        <Expr as crate::generic_tr::Tr<Stmt>>::n(self)
                    } else {
                        1 + <Expr as crate::generic_tr::TrB>::b(self, d - 1)
                    }
                }
            }
        }
    };
}

self_cycles!(self_cycles_ranked, ranked_with_graph);
self_cycles!(self_cycles_structural, structural_with_graph);

macro_rules! check_self_cycles {
    ($m:ident) => {{
        use $m::{Expr, Stmt, Wrap};
        let mut e = Expr(None, None);
        for i in 0..30 {
            e = if i % 2 == 0 {
                Expr(Some(Box::new(Stmt(Box::new(e)))), None)
            } else {
                Expr(None, Some(Box::new(Wrap(e))))
            };
        }
        let n = <Expr as crate::generic_tr::Tr<Stmt>>::n(&e);
        assert_eq!(n, 31, "{}", stringify!($m));
        assert_eq!(crate::generic_tr::TrB::b(&e, 5), 36, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_reads_self_as_the_impls_type_in_every_place() {
    check_self_cycles!(self_cycles_ranked);
}

#[test]
fn structural_reads_self_as_the_impls_type_in_every_place() {
    check_self_cycles!(self_cycles_structural);
}

/// `Self` in a header's trait arguments is that header's self type: `Stmt: Tr<Self>` in
/// `impl Tr<Stmt> for Expr` is `Stmt: Tr<Expr>`, which `impl Tr<Self> for Stmt` (`Stmt: Tr<Stmt>`)
/// does not implement; an impl outside the module does. It used to reach that header, and the
/// invented cycle failed to compile (`E0277`). The rebuild writes the header
/// `impl Tr<Stmt> for Stmt`, as the engines do not read `Self` there.
macro_rules! self_header {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(crate::generic_tr::Tr)]
        pub mod $m {
            #[decycle]
            use crate::generic_tr::Tr;

            pub struct Stmt;
            pub struct Expr;

            impl crate::generic_tr::Tr<Self> for Stmt
            where
                Expr: crate::generic_tr::Tr<Stmt>,
            {
                fn n(&self) -> usize {
                    1 + <Expr as crate::generic_tr::Tr<Stmt>>::n(&Expr)
                }
            }

            impl crate::generic_tr::Tr<Stmt> for Expr
            where
                Stmt: crate::generic_tr::Tr<Self>,
            {
                fn n(&self) -> usize {
                    20 + <Stmt as crate::generic_tr::Tr<Expr>>::n(&Stmt)
                }
            }
        }

        impl crate::generic_tr::Tr<$m::Expr> for $m::Stmt {
            fn n(&self) -> usize {
                300
            }
        }
    };
}

self_header!(self_header_ranked, ranked_with_graph);
self_header!(self_header_structural, structural_with_graph);

#[test]
fn ranked_reads_self_in_a_header_as_its_own_type() {
    use self_header_ranked::Stmt;
    assert_eq!(<Stmt as crate::generic_tr::Tr<Stmt>>::n(&Stmt), 321);
}

#[test]
fn structural_reads_self_in_a_header_as_its_own_type() {
    use self_header_structural::Stmt;
    assert_eq!(<Stmt as crate::generic_tr::Tr<Stmt>>::n(&Stmt), 321);
}

/// Two impls of one trait for one type, in a cycle through `B`. Each impl is its own node, so each
/// keeps its own where clause (they used to share one, which named the other impl's parameters:
/// `E0425`), and `A: Tr<V>` reaches both. The structural engine rejects `A: Tr<V>` toward these
/// two impls even in a plain module (`E0277`), so this runs on the ranked engine only.
#[expand_bridge::ranked_with_graph(self::Tr)]
pub mod two_impls {
    #[decycle]
    pub trait Tr<X> {
        fn f(&self, n: usize) -> usize;
    }

    pub struct A;
    pub struct B;

    impl<T: ::core::clone::Clone> self::Tr<Vec<T>> for A
    where
        B: self::Tr<Vec<T>>,
    {
        fn f(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                B.f(n - 1) + 1
            }
        }
    }

    impl<U> self::Tr<Option<U>> for A
    where
        U: ::core::marker::Copy + ::core::default::Default,
    {
        fn f(&self, _n: usize) -> usize {
            let _unused = U::default();
            100
        }
    }

    impl<V> self::Tr<V> for B
    where
        A: self::Tr<V>,
    {
        fn f(&self, n: usize) -> usize {
            A.f(n)
        }
    }
}

#[test]
fn ranked_keeps_the_where_clauses_of_two_impls_of_one_type_and_trait() {
    use two_impls::{Tr, A, B};
    assert_eq!(<A as Tr<Vec<u8>>>::f(&A, 30), 30);
    assert_eq!(<B as Tr<Vec<u8>>>::f(&B, 30), 30);
    assert_eq!(<A as Tr<Option<u8>>>::f(&A, 30), 100);
    assert_eq!(<B as Tr<Option<u8>>>::f(&B, 30), 100);
}

pub mod outer {
    #[decycle::decycle]
    pub trait Tr<A> {
        type Out;
        fn get(&self, a: &A) -> Self::Out;
    }

    impl<A, T: crate::outer::Tr<A, Out = u8>> crate::outer::Tr<A> for ::std::vec::Vec<T> {
        type Out = u8;
        fn get(&self, a: &A) -> u8 {
            self.iter().map(|t| t.get(a)).sum()
        }
    }
}

/// Cycle bounds with an associated-type constraint (`Out = u8`), on a node type and peeled. The
/// rebuild copies them with the constraint, and both engines take them. The ranked engine needs the
/// methods to return `Self::Out`, as the trait spells it: one that returns `u8` is rejected even in
/// a plain module (`E0053`), whatever the head of the bound.
macro_rules! assoc_constraint {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(crate::outer::Tr)]
        pub mod $m {
            #[decycle]
            use crate::outer::Tr;

            pub struct Expr(pub Vec<Stmt>);
            pub struct Stmt(pub Option<Box<Expr>>, pub Option<Box<Leaf>>);
            pub struct Leaf;

            impl<A> crate::outer::Tr<A> for Expr
            where
                Vec<Stmt>: crate::outer::Tr<A, Out = u8>,
            {
                type Out = u8;
                fn get(&self, a: &A) -> Self::Out {
                    <Vec<Stmt> as crate::outer::Tr<A>>::get(&self.0, a) + 1
                }
            }

            impl<A> crate::outer::Tr<A> for Stmt
            where
                Expr: crate::outer::Tr<A, Out = u8>,
                Leaf: crate::outer::Tr<A, Out = u8>,
            {
                type Out = u8;
                fn get(&self, a: &A) -> Self::Out {
                    self.0
                        .as_ref()
                        .map_or(0, |e| <Expr as crate::outer::Tr<A>>::get(e, a))
                        + self
                            .1
                            .as_ref()
                            .map_or(0, |l| <Leaf as crate::outer::Tr<A>>::get(l, a))
                }
            }

            impl<A> crate::outer::Tr<A> for Leaf {
                type Out = u8;
                fn get(&self, _a: &A) -> Self::Out {
                    5
                }
            }
        }
    };
}

assoc_constraint!(assoc_constraint_ranked, ranked_with_graph);
assoc_constraint!(assoc_constraint_structural, structural_with_graph);

macro_rules! check_assoc_constraint {
    ($m:ident) => {{
        use crate::outer::Tr;
        use $m::{Expr, Leaf, Stmt};
        let mut e = Expr(vec![]);
        for _ in 0..10 {
            e = Expr(vec![Stmt(Some(Box::new(e)), None), Stmt(None, None)]);
        }
        assert_eq!(e.get(&()), 11, "{}", stringify!($m));
        let leafy = Expr(vec![Stmt(None, Some(Box::new(Leaf)))]);
        assert_eq!(leafy.get(&()), 6, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_keeps_associated_type_constraints_of_cycle_bounds() {
    check_assoc_constraint!(assoc_constraint_ranked);
}

#[test]
fn structural_keeps_associated_type_constraints_of_cycle_bounds() {
    check_assoc_constraint!(assoc_constraint_structural);
}

/// A cycle whose graph has trimmed `in_module = false` nodes. `Box<Stmt>: Tr` keeps an
/// `in_module = false` node, and its part `Stmt: Tr` is trimmed to an edge to the node of the
/// `Stmt` impl. `Wrap<Expr>: Tr` reaches `impl Tr for Wrap<Expr>`, and `Expr` by peeling, so it
/// stays an `in_module = false` node with that impl's whole header; the rebuild still matches the
/// impl to its `in_module = true` node. `Expr: Tr` in the `Wrap<Expr>` impl is trimmed to an edge
/// between two `in_module = true` nodes.
macro_rules! trimmed {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(crate::boxed::Tr)]
        pub mod $m {
            #[decycle]
            use crate::boxed::Tr;

            pub struct Expr(pub Option<Box<Stmt>>);
            pub struct Stmt(pub Option<Wrap<Expr>>);
            pub struct Wrap<T>(pub T);

            impl crate::boxed::Tr for Expr
            where
                Box<Stmt>: crate::boxed::Tr,
            {
                fn depth(&self) -> usize {
                    self.0.as_ref().map_or(0, |s| s.depth() + 1)
                }
            }

            impl crate::boxed::Tr for Stmt
            where
                Wrap<Expr>: crate::boxed::Tr,
            {
                fn depth(&self) -> usize {
                    self.0.as_ref().map_or(0, |w| w.depth())
                }
            }

            impl crate::boxed::Tr for Wrap<Expr>
            where
                Expr: crate::boxed::Tr,
            {
                fn depth(&self) -> usize {
                    self.0.depth() + 10
                }
            }
        }
    };
}

trimmed!(trimmed_ranked, ranked_with_graph);
trimmed!(trimmed_structural, structural_with_graph);

macro_rules! check_trimmed {
    ($m:ident) => {{
        use crate::boxed::Tr;
        use $m::{Expr, Stmt, Wrap};
        let mut e = Expr(None);
        for _ in 0..20 {
            e = Expr(Some(Box::new(Stmt(Some(Wrap(e))))));
        }
        assert_eq!(e.depth(), 20 * 11, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_takes_a_cycle_through_trimmed_in_module_false_nodes() {
    check_trimmed!(trimmed_ranked);
}

#[test]
fn structural_takes_a_cycle_through_trimmed_in_module_false_nodes() {
    check_trimmed!(trimmed_structural);
}

pub mod borrowed {
    #[decycle::decycle]
    pub trait Tr<A> {
        fn count(&self, a: &A) -> usize;
    }

    impl<A, T: crate::borrowed::Tr<A>> crate::borrowed::Tr<A> for ::std::boxed::Box<T> {
        fn count(&self, a: &A) -> usize {
            (**self).count(a)
        }
    }
}

/// A cycle through a bound under `for<'r>` on a type that borrows, as a derive writes it for a type
/// that borrows its holder: `for<'r> Sub<'r>: Tr<A>`, or `for<'r> Box<Sub<'r>>: Tr<A>`, which is
/// peeled to `Sub<'r>` under the same binder. `[$part]` makes the bounded type from a `&List`. The
/// bound used to be a premise, spelled by path, so the engines saw no cycle and failed with `E0275`
/// (the ranked one with `E0283` too).
macro_rules! borrowing {
    ($m:ident, $bridge:ident, [$($bounded:tt)*], [$($part:tt)*]) => {
        #[expand_bridge::$bridge(crate::borrowed::Tr)]
        pub mod $m {
            #[decycle]
            use crate::borrowed::Tr;

            pub struct List(pub Vec<List>);
            pub struct Sub<'r>(pub &'r List);

            impl<A> crate::borrowed::Tr<A> for List
            where
                for<'r> $($bounded)*: crate::borrowed::Tr<A>,
            {
                fn count(&self, a: &A) -> usize {
                    1 + self.0.iter().map($($part)*).map(|p| p.count(a)).sum::<usize>()
                }
            }

            impl<'r, A> crate::borrowed::Tr<A> for Sub<'r>
            where
                List: crate::borrowed::Tr<A>,
            {
                fn count(&self, a: &A) -> usize {
                    self.0.count(a)
                }
            }
        }
    };
}

borrowing!(borrowing_ranked, ranked_with_graph, [Sub<'r>], [Sub]);
borrowing!(
    borrowing_structural,
    structural_with_graph,
    [Sub<'r>],
    [Sub]
);
borrowing!(
    borrowing_box_ranked,
    ranked_with_graph,
    [Box<Sub<'r>>],
    [|l| Box::new(Sub(l))]
);
borrowing!(
    borrowing_box_structural,
    structural_with_graph,
    [Box<Sub<'r>>],
    [|l| Box::new(Sub(l))]
);

/// Needs `T: Tr<u8>` from outside the module, so the cycle must be proved.
fn need<T: crate::borrowed::Tr<u8>>(t: &T) -> usize {
    t.count(&0)
}

macro_rules! check_borrowing {
    ($m:ident) => {{
        use $m::{List, Sub};
        // 20 levels: past the bridge's `recurse_level` of 2.
        let mut l = List(vec![]);
        for _ in 0..20 {
            l = List(vec![l, List(vec![])]);
        }
        assert_eq!(need(&l), 41, "{}", stringify!($m));
        assert_eq!(need(&Sub(&l)), 41, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_takes_a_cycle_through_a_bound_under_for() {
    check_borrowing!(borrowing_ranked);
}

#[test]
fn structural_takes_a_cycle_through_a_bound_under_for() {
    check_borrowing!(borrowing_structural);
}

#[test]
fn ranked_takes_a_cycle_through_a_peeled_part_under_for() {
    check_borrowing!(borrowing_box_ranked);
}

#[test]
fn structural_takes_a_cycle_through_a_peeled_part_under_for() {
    check_borrowing!(borrowing_box_structural);
}

pub mod shaped {
    /// A parser over input `A`, defined outside the generated modules, with impls for arrays,
    /// tuples and `Box` here.
    #[decycle::decycle]
    pub trait Parse<A> {
        fn parse(&self, input: &A) -> usize;
    }

    impl<A, T: crate::shaped::Parse<A>, const N: usize> crate::shaped::Parse<A> for [T; N] {
        fn parse(&self, input: &A) -> usize {
            self.iter().map(|t| t.parse(input)).sum()
        }
    }

    impl<A, T: crate::shaped::Parse<A>> crate::shaped::Parse<A> for ::std::boxed::Box<T> {
        fn parse(&self, input: &A) -> usize {
            (**self).parse(input)
        }
    }

    impl<A, X, Y> crate::shaped::Parse<A> for (X, Y)
    where
        X: crate::shaped::Parse<A>,
        Y: crate::shaped::Parse<A>,
    {
        fn parse(&self, input: &A) -> usize {
            self.0.parse(input) + self.1.parse(input)
        }
    }

    /// Names a type by a projection: `<Wrap<Stmt> as Proj>::Y` is `Stmt`.
    pub trait Proj {
        type Y;
    }
}

/// Needs `T: Parse<u8>` from outside the module, so the cycle must be proved.
fn parse_shaped<T: crate::shaped::Parse<u8>>(t: &T) -> usize {
    t.parse(&0)
}

/// A cycle through a bound on an array, `[Box<Value<S>>; 2]: Parse<A>`, with node types spelled by
/// path inside it (`self::Value`). The graph reaches `Value` through the parts `Box<Value<S>>` and
/// `Value<S>`, and the rebuild writes the bound with `Value` spelled bare. It used to stay a
/// premise, with the trait spelled by path, so the engines saw no cycle (`E0275`).
macro_rules! array {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(crate::shaped::Parse)]
        pub mod $m {
            #[decycle]
            use crate::shaped::Parse;

            pub enum Expr<S> {
                Lit(S),
                Pair([Box<Value<S>>; 2]),
            }

            pub struct Value<S>(pub Expr<S>);

            impl<S, A> crate::shaped::Parse<A> for self::Expr<S>
            where
                [Box<self::Value<S>>; 2]: crate::shaped::Parse<A>,
            {
                fn parse(&self, input: &A) -> usize {
                    match self {
                        Expr::Lit(_) => 1,
                        Expr::Pair(pair) => crate::shaped::Parse::parse(pair, input) + 1,
                    }
                }
            }

            impl<S, A> crate::shaped::Parse<A> for self::Value<S>
            where
                self::Expr<S>: crate::shaped::Parse<A>,
            {
                fn parse(&self, input: &A) -> usize {
                    self.0.parse(input)
                }
            }
        }
    };
}

array!(array_ranked, ranked_with_graph);
array!(array_structural, structural_with_graph);

macro_rules! check_array {
    ($m:ident) => {{
        use $m::{Expr, Value};
        // 20 levels: past the bridge's `recurse_level` of 2.
        let mut e = Expr::Lit(0u8);
        for _ in 0..20 {
            e = Expr::Pair([Box::new(Value(e)), Box::new(Value(Expr::Lit(0)))]);
        }
        assert_eq!(parse_shaped(&e), 41, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_takes_a_cycle_through_a_bound_on_an_array() {
    check_array!(array_ranked);
}

#[test]
fn structural_takes_a_cycle_through_a_bound_on_an_array() {
    check_array!(array_structural);
}

/// A cycle through a bound on a tuple, `(Stmt<S>, Leaf): Parse<A>`, with the tuple's impl outside
/// the module. Both parts reach a node. It used to stay a premise (`E0275`).
macro_rules! tuple {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(crate::shaped::Parse)]
        pub mod $m {
            #[decycle]
            use crate::shaped::Parse;

            pub struct Expr<S>(pub Option<Box<(Stmt<S>, Leaf)>>);
            pub struct Stmt<S>(pub S, pub Expr<S>);
            pub struct Leaf;

            impl<S, A> crate::shaped::Parse<A> for Expr<S>
            where
                (Stmt<S>, Leaf): crate::shaped::Parse<A>,
            {
                fn parse(&self, input: &A) -> usize {
                    self.0
                        .as_ref()
                        .map_or(0, |pair| crate::shaped::Parse::parse(&**pair, input) + 1)
                }
            }

            impl<S, A> crate::shaped::Parse<A> for Stmt<S>
            where
                Expr<S>: crate::shaped::Parse<A>,
            {
                fn parse(&self, input: &A) -> usize {
                    self.1.parse(input)
                }
            }

            impl<A> crate::shaped::Parse<A> for Leaf {
                fn parse(&self, _input: &A) -> usize {
                    10
                }
            }
        }
    };
}

tuple!(tuple_ranked, ranked_with_graph);
tuple!(tuple_structural, structural_with_graph);

macro_rules! check_tuple {
    ($m:ident) => {{
        use $m::{Expr, Leaf, Stmt};
        let mut e = Expr(None);
        for _ in 0..20 {
            e = Expr(Some(Box::new((Stmt(0u8, e), Leaf))));
        }
        // Each level adds the `Leaf` and the `+ 1` of `Expr`.
        assert_eq!(parse_shaped(&e), 20 * 11, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_takes_a_cycle_through_a_bound_on_a_tuple() {
    check_tuple!(tuple_ranked);
}

#[test]
fn structural_takes_a_cycle_through_a_bound_on_a_tuple() {
    check_tuple!(tuple_structural);
}

/// A cycle through a bound on a qualified path, `<Wrap<Stmt> as Proj>::Y: Parse<A>` with
/// `Y = Stmt`. `peel_generic_args` peels it to `Wrap<Stmt>`, and that to `Stmt`. It used to stay a
/// premise (`E0275`; the ranked engine also gave `E0283`). A projection that names no node type
/// (`<Alias as Proj>::Y`) is a limit of the engines: see `opt_out::projection_naming_no_member` in
/// `tests/ui.rs`.
macro_rules! projection {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(crate::shaped::Parse)]
        pub mod $m {
            #[decycle]
            use crate::shaped::Parse;

            pub struct Wrap<T>(pub T);
            pub struct Expr(pub Option<Box<Stmt>>);
            pub struct Stmt(pub Option<Box<Expr>>);

            impl crate::shaped::Proj for Wrap<Stmt> {
                type Y = Stmt;
            }

            impl<A> crate::shaped::Parse<A> for Expr
            where
                <Wrap<Stmt> as crate::shaped::Proj>::Y: crate::shaped::Parse<A>,
            {
                fn parse(&self, input: &A) -> usize {
                    self.0.as_ref().map_or(0, |s| s.parse(input) + 1)
                }
            }

            impl<A> crate::shaped::Parse<A> for Stmt
            where
                Expr: crate::shaped::Parse<A>,
            {
                fn parse(&self, input: &A) -> usize {
                    self.0.as_ref().map_or(0, |e| e.parse(input))
                }
            }
        }
    };
}

projection!(projection_ranked, ranked_with_graph);
projection!(projection_structural, structural_with_graph);

macro_rules! check_projection {
    ($m:ident) => {{
        use $m::{Expr, Stmt};
        let mut e = Expr(None);
        for _ in 0..20 {
            e = Expr(Some(Box::new(Stmt(Some(Box::new(e))))));
        }
        assert_eq!(parse_shaped(&e), 20, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_takes_a_cycle_through_a_bound_on_a_qualified_path() {
    check_projection!(projection_ranked);
}

#[test]
fn structural_takes_a_cycle_through_a_bound_on_a_qualified_path() {
    check_projection!(projection_structural);
}

pub mod defaulted {
    #[decycle::decycle]
    pub trait Tr<A = u8> {
        fn n(&self) -> usize;
    }
}

/// A default trait argument written on one side only: `Stmt: Tr` toward `impl Tr<u8> for Stmt`.
/// The graph compares the arguments both sides have, so this is a cycle. It used to be missed
/// (`E0275`). The ranked engine rejects a trait parameter with a default, so this runs on the
/// structural engine only.
#[expand_bridge::structural_with_graph(crate::defaulted::Tr)]
pub mod default_argument {
    #[decycle]
    use crate::defaulted::Tr;

    pub struct Expr(pub Option<Box<Stmt>>);
    pub struct Stmt(pub Box<Expr>);

    impl crate::defaulted::Tr for Expr
    where
        Stmt: crate::defaulted::Tr,
    {
        fn n(&self) -> usize {
            1 + self
                .0
                .as_ref()
                .map_or(0, |s| <Stmt as crate::defaulted::Tr>::n(s))
        }
    }

    impl crate::defaulted::Tr<u8> for Stmt
    where
        Expr: crate::defaulted::Tr<u8>,
    {
        fn n(&self) -> usize {
            <Expr as crate::defaulted::Tr>::n(&self.0)
        }
    }
}

#[test]
fn structural_takes_a_cycle_with_a_default_argument_on_one_side() {
    use default_argument::{Expr, Stmt};
    let mut e = Expr(None);
    for _ in 0..30 {
        e = Expr(Some(Box::new(Stmt(Box::new(e)))));
    }
    assert_eq!(crate::defaulted::Tr::n(&e), 31);
}

/// One impl per `#[cfg]`: two impls with one header, of which one is compiled. Each is a node, and
/// the rebuild matches them to the impls in order. It used to reject the graph.
macro_rules! cfg_alternatives {
    ($m:ident, $bridge:ident) => {
        #[expand_bridge::$bridge(crate::boxed::Tr)]
        pub mod $m {
            #[decycle]
            use crate::boxed::Tr;

            pub struct Expr(pub Option<Box<Stmt>>);
            pub struct Stmt(pub Box<Expr>);

            #[cfg(all())]
            impl crate::boxed::Tr for Expr
            where
                Stmt: crate::boxed::Tr,
            {
                fn depth(&self) -> usize {
                    self.0.as_ref().map_or(0, |s| s.depth() + 1)
                }
            }

            #[cfg(any())]
            impl crate::boxed::Tr for Expr
            where
                Stmt: crate::boxed::Tr,
            {
                fn depth(&self) -> usize {
                    1000
                }
            }

            impl crate::boxed::Tr for Stmt
            where
                Expr: crate::boxed::Tr,
            {
                fn depth(&self) -> usize {
                    self.0.depth()
                }
            }
        }
    };
}

cfg_alternatives!(cfg_alternatives_ranked, ranked_with_graph);
cfg_alternatives!(cfg_alternatives_structural, structural_with_graph);

macro_rules! check_cfg_alternatives {
    ($m:ident) => {{
        use $m::{Expr, Stmt};
        let mut e = Expr(None);
        for _ in 0..30 {
            e = Expr(Some(Box::new(Stmt(Box::new(e)))));
        }
        assert_eq!(crate::boxed::Tr::depth(&e), 30, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_takes_impls_with_one_header_under_cfg() {
    check_cfg_alternatives!(cfg_alternatives_ranked);
}

#[test]
fn structural_takes_impls_with_one_header_under_cfg() {
    check_cfg_alternatives!(cfg_alternatives_structural);
}

/// Each bound the rebuild writes into an impl is located in that impl, at its `where`: the bridge
/// fails to expand otherwise. `Stmt: Tr` toward `impl Tr for Stmt` is written from that impl's
/// header, and used to keep its locations, so a diagnostic about the bound in `Expr`'s impl pointed
/// at `Stmt`'s impl.
#[expand_bridge::structural_with_graph_checking_locations(crate::boxed::Tr)]
pub mod bound_locations {
    #[decycle]
    use crate::boxed::Tr;

    pub struct Expr(pub Stmt, pub Box<Leaf>);
    pub struct Stmt;
    pub struct Leaf;

    impl crate::boxed::Tr for Stmt {
        fn depth(&self) -> usize {
            1
        }
    }

    impl crate::boxed::Tr for Leaf {
        fn depth(&self) -> usize {
            2
        }
    }

    impl crate::boxed::Tr for Expr
    where
        Stmt: crate::boxed::Tr,
        Box<Leaf>: crate::boxed::Tr,
    {
        fn depth(&self) -> usize {
            self.0.depth() + self.1.depth()
        }
    }
}

#[test]
fn bounds_are_located_in_the_impl_they_are_written_into() {
    use bound_locations::{Expr, Leaf, Stmt};
    assert_eq!(crate::boxed::Tr::depth(&Expr(Stmt, Box::new(Leaf))), 3);
}

pub mod tramp_defs {
    /// A trait announced with a trampoline of another name, as a derive crate announces its traits.
    #[decycle::announce::announce(announce = ::decycle::announce, macro_name = __tramp_Tr)]
    pub trait Tr<A> {
        fn depth(&self, a: &A) -> usize;
    }

    impl<A, T: crate::tramp_api::Tr<A>> crate::tramp_api::Tr<A> for ::std::boxed::Box<T> {
        fn depth(&self, a: &A) -> usize {
            (**self).depth(a)
        }
    }
}

/// The trait's re-export, the path a derive spells it by (as syan's derives spell
/// `::syan::parse::parse::Parse`).
pub mod tramp_api {
    pub use crate::tramp_defs::Tr;
}

/// The trait and its trampoline under one path, one in each namespace.
pub mod tramp_route {
    pub use crate::tramp_defs::__tramp_Tr as Tr;
    pub use crate::tramp_defs::Tr;
}

/// A cycle through `Box` in a trait announced with `macro_name = __tramp_Tr`, with the impls'
/// trait spelled `crate::$via::Tr`. `$route` routes the trait in the module. By default, the
/// trampoline is routed under the trait's name, as `tests/announced_traits.rs` (`via_macro_name`)
/// does, and a `use` of the path the impls spell brings the trait into scope for the method calls.
/// A `use` of another path to it (`crate::tramp_defs::Tr` for `crate::tramp_api::Tr`) would be an
/// error: it cannot be told from a `use` of another trait.
macro_rules! via_trampoline {
    ($m:ident, $bridge:ident, $via:ident) => {
        via_trampoline!($m, $bridge, $via, {
            use crate::$via::Tr;
            #[decycle]
            use crate::tramp_defs::__tramp_Tr as Tr;
        });
    };
    ($m:ident, $bridge:ident, $via:ident, { $($route:tt)* }) => {
        #[expand_bridge::$bridge(crate::$via::Tr)]
        pub mod $m {
            $($route)*

            pub struct Pair(pub Box<Value>);
            pub enum Value {
                Lit,
                Nested(Box<Pair>),
            }

            impl<A> crate::$via::Tr<A> for Pair
            where
                Box<Value>: crate::$via::Tr<A>,
            {
                fn depth(&self, a: &A) -> usize {
                    self.0.depth(a) + 1
                }
            }

            impl<A> crate::$via::Tr<A> for Value
            where
                Box<Pair>: crate::$via::Tr<A>,
            {
                fn depth(&self, a: &A) -> usize {
                    match self {
                        Value::Lit => 0,
                        Value::Nested(p) => p.depth(a),
                    }
                }
            }
        }
    };
}

// The impls spelled by the trait's own path, and by its re-export. The rebuild used to reject both:
// the path `Tr` is routed by (`crate::tramp_defs::__tramp_Tr`) is not the trait's.
via_trampoline!(tramp_own_ranked, ranked_with_graph, tramp_defs);
via_trampoline!(tramp_own_structural, structural_with_graph, tramp_defs);
via_trampoline!(tramp_api_ranked, ranked_with_graph, tramp_api);
via_trampoline!(tramp_api_structural, structural_with_graph, tramp_api);
// Routed by one path that names both the trait and its trampoline, the impls spelled by it.
via_trampoline!(route_ranked, ranked_with_graph, tramp_route, {
    #[decycle]
    use crate::tramp_route::Tr;
});
via_trampoline!(route_structural, structural_with_graph, tramp_route, {
    #[decycle]
    use crate::tramp_route::Tr;
});

macro_rules! check_via_trampoline {
    ($m:ident) => {{
        use crate::tramp_defs::Tr;
        use $m::{Pair, Value};
        let mut v = Value::Lit;
        for _ in 0..30 {
            v = Value::Nested(Box::new(Pair(Box::new(v))));
        }
        assert_eq!(v.depth(&()), 30, "{}", stringify!($m));
    }};
}

#[test]
fn ranked_takes_a_trait_routed_by_its_trampoline() {
    check_via_trampoline!(tramp_own_ranked);
    check_via_trampoline!(tramp_api_ranked);
    check_via_trampoline!(route_ranked);
}

#[test]
fn structural_takes_a_trait_routed_by_its_trampoline() {
    check_via_trampoline!(tramp_own_structural);
    check_via_trampoline!(tramp_api_structural);
    check_via_trampoline!(route_structural);
}

/// `recurse_level = 0` is a compile error from both ranked entry points, as from the attribute.
/// They used to take it: the module compiled, and a call that reached the floor panicked at run
/// time. The module comes out as given, its markers taken, so code that uses its items gets no
/// follow-on errors.
#[test]
fn ranked_rejects_recurse_level_zero() {
    use decycle::analysis::{analyze_items, peel_generic_args, PathKey};
    let module: syn::ItemMod = syn::parse_quote! {
        mod m {
            #[decycle]
            use crate::outer::Tr;

            pub struct List(pub Option<Box<List>>);

            impl crate::outer::Tr for List where List: crate::outer::Tr {}
        }
    };
    let decycle: syn::Path = syn::parse_quote!(::decycle);
    let traits = [PathKey::new(syn::parse_quote!(crate::outer::Tr))].into();
    let items = &module.content.as_ref().unwrap().1;
    let graph = analyze_items(items, &traits, peel_generic_args);
    let outputs = [
        decycle::unroll_traits::process_module_with_graph(
            module.clone(),
            &graph,
            &decycle,
            0,
            true,
        ),
        decycle::unroll_traits::process_module(module.clone(), &decycle, 0, true),
    ];
    for out in outputs {
        let out = out.to_string();
        assert!(
            out.contains(
                "recurse_level must be at least 1: at level 0 the delegating impl would dispatch \
                 straight to the rank floor"
            ),
            "{out}"
        );
        assert!(out.contains("pub struct List"), "{out}");
        assert!(!out.contains("decycle ]"), "{out}");
    }
}

// ----- flatten_bounds::process_module_with_graph -------------------------------------------------
//
// The six cases of a wrapper on a cycle, each module spelling its trait by path, as a derive would.
// `expand_bridge::flatten_bounds_with_graph(..)` builds the graph with `analyze_announced` and
// expands the module with `flatten_bounds::process_module_with_graph`; `flatten_bounds_fetching`
// first fetches the rules and announced types that the graph follows bounds through.

/// Case 1: a generic wrapper in the module, on a cycle through its parameter.
#[expand_bridge::flatten_bounds_with_graph(crate::fb_case1::Tr)]
pub mod fb_case1 {
    pub trait Tr {
        fn count(&self) -> usize;
    }
    pub struct Wrap<T>(pub T);
    pub struct Stmt(pub Option<Box<Wrap<Stmt>>>);

    impl<T: crate::fb_case1::Tr> crate::fb_case1::Tr for Wrap<T> {
        fn count(&self) -> usize {
            1 + self.0.count()
        }
    }
    impl crate::fb_case1::Tr for Stmt
    where
        Wrap<Stmt>: crate::fb_case1::Tr,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |w| Tr::count(&**w))
        }
    }
}

#[test]
fn flatten_bounds_case1_a_wrapper_in_the_module() {
    use fb_case1::{Stmt, Tr, Wrap};
    let s = Stmt(Some(Box::new(Wrap(Stmt(Some(Box::new(Wrap(Stmt(None)))))))));
    assert_eq!(s.count(), 5);
    assert_eq!(Wrap(s).count(), 6);
}

/// Case 1 with `Wrap` outside the module: the rule of `FbRuleTr` for `Wrap<$t>` says what its impl
/// needs.
#[decycle::announce::announce(
    announce = ::decycle::announce,
    allow_std_prelude = true,
    meta = decycle::rules((FbWrap<$t:ty>) => { $t: FbRuleTr })
)]
pub trait FbRuleTr {
    fn count(&self) -> usize;
}

pub struct FbWrap<T>(pub T);

impl<T: FbRuleTr> FbRuleTr for FbWrap<T> {
    fn count(&self) -> usize {
        1 + self.0.count()
    }
}

#[expand_bridge::flatten_bounds_fetching(crate::FbRuleTr; FbRuleTr)]
pub mod fb_case1_rule {
    use super::FbWrap;
    pub struct Stmt(pub Option<Box<FbWrap<Stmt>>>);

    impl crate::FbRuleTr for Stmt
    where
        FbWrap<Stmt>: crate::FbRuleTr,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |w| crate::FbRuleTr::count(&**w))
        }
    }
}

#[test]
fn flatten_bounds_case1_through_a_rule() {
    use fb_case1_rule::Stmt;
    let s = Stmt(Some(Box::new(FbWrap(Stmt(None)))));
    assert_eq!(FbRuleTr::count(&s), 3);
    assert_eq!(FbRuleTr::count(&FbWrap(s)), 4);
}

/// Case 1 with `Wrap` an announced type of a `#[decycle(flatten_bounds)]` module, which carries its
/// impl.
#[decycle::decycle]
pub trait FbAnnTr {
    fn count(&self) -> usize;
}

#[decycle::decycle(flatten_bounds)]
pub mod fb_wraps {
    #[decycle]
    use super::FbAnnTr;
    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct Wrap<T>(pub T);
    impl<T: FbAnnTr> FbAnnTr for Wrap<T> {
        fn count(&self) -> usize {
            1 + self.0.count()
        }
    }
}

#[expand_bridge::flatten_bounds_fetching(crate::FbAnnTr; FbAnnTr, fb_wraps::Wrap)]
pub mod fb_case1_announced {
    use super::fb_wraps::Wrap;
    pub struct Stmt(pub Option<Box<Wrap<Stmt>>>);

    impl crate::FbAnnTr for Stmt
    where
        Wrap<Stmt>: crate::FbAnnTr,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |w| crate::FbAnnTr::count(&**w))
        }
    }
}

#[test]
fn flatten_bounds_case1_through_an_announced_type() {
    use fb_case1_announced::Stmt;
    use fb_wraps::Wrap;
    let s = Stmt(Some(Box::new(Wrap(Stmt(None)))));
    assert_eq!(FbAnnTr::count(&s), 3);
    assert_eq!(FbAnnTr::count(&Wrap(s)), 4);
}

/// Case 2: the wrapper needs another trait. No cycle: the bound stays.
#[expand_bridge::flatten_bounds_with_graph(crate::fb_case2::Tr)]
pub mod fb_case2 {
    pub trait Tr {
        fn count(&self) -> usize;
    }
    #[derive(Clone)]
    pub struct Wrap<T>(pub T);
    #[derive(Clone)]
    pub struct Stmt(pub Option<Box<Wrap<Stmt>>>);

    impl<T: Clone> crate::fb_case2::Tr for Wrap<T> {
        fn count(&self) -> usize {
            let _copy: T = self.0.clone();
            1
        }
    }
    impl crate::fb_case2::Tr for Stmt
    where
        Wrap<Stmt>: crate::fb_case2::Tr,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |w| Tr::count(&**w))
        }
    }
}

#[test]
fn flatten_bounds_case2_a_leaf_on_another_trait() {
    use fb_case2::{Stmt, Tr, Wrap};
    let s = Stmt(Some(Box::new(Wrap(Stmt(None)))));
    assert_eq!(s.count(), 2);
    assert_eq!(Wrap(s).count(), 1);
}

/// Cases 3a and 3b: a pair with a leaf `u8: Tr`, without and with a cycle through `T`.
macro_rules! fb_pair {
    ($m:ident, $($t_bound:tt)*) => {
        #[expand_bridge::flatten_bounds_with_graph(crate::$m::Tr)]
        pub mod $m {
            pub trait Tr {
                fn count(&self) -> usize;
            }
            pub struct Pair<T, U>(pub T, pub U);
            pub struct Stmt(pub Option<Box<Pair<Stmt, u8>>>);

            impl crate::$m::Tr for u8 {
                fn count(&self) -> usize {
                    *self as usize
                }
            }
            impl<T $($t_bound)*> crate::$m::Tr for Pair<T, u8>
            where
                u8: crate::$m::Tr,
            {
                fn count(&self) -> usize {
                    1 + fb_pair!(@first self $($t_bound)*) + self.1.count()
                }
            }
            impl crate::$m::Tr for Stmt
            where
                Pair<Stmt, u8>: crate::$m::Tr,
            {
                fn count(&self) -> usize {
                    1 + self.0.as_ref().map_or(0, |p| Tr::count(&**p))
                }
            }
        }
    };
    (@first $self:ident) => { 0 };
    (@first $self:ident : $($rest:tt)*) => { $self.0.count() };
}

fb_pair!(fb_case3a,);
fb_pair!(fb_case3b, : crate::fb_case3b::Tr);

#[test]
fn flatten_bounds_case3_a_pair_with_a_leaf() {
    {
        use fb_case3a::{Pair, Stmt, Tr};
        let s = Stmt(Some(Box::new(Pair(Stmt(None), 100))));
        assert_eq!(s.count(), 102);
        assert_eq!(Pair(s, 7u8).count(), 8);
    }
    {
        use fb_case3b::{Pair, Stmt, Tr};
        let s = Stmt(Some(Box::new(Pair(
            Stmt(Some(Box::new(Pair(Stmt(None), 10)))),
            100,
        ))));
        assert_eq!(s.count(), 115);
        assert_eq!(Pair(s, 7u8).count(), 123);
    }
}

/// Case 4: one generic impl used twice, only its `Stmt` use on the cycle: the other bound stays.
#[expand_bridge::flatten_bounds_with_graph(crate::fb_case4::Tr)]
pub mod fb_case4 {
    pub trait Tr {
        fn count(&self) -> usize;
    }
    pub struct Wrap<T>(pub T);
    pub struct Stmt(pub Option<Box<Wrap<Stmt>>>, pub Wrap<u8>);

    impl crate::fb_case4::Tr for u8 {
        fn count(&self) -> usize {
            *self as usize
        }
    }
    impl<T: crate::fb_case4::Tr> crate::fb_case4::Tr for Wrap<T> {
        fn count(&self) -> usize {
            1 + self.0.count()
        }
    }
    impl crate::fb_case4::Tr for Stmt
    where
        Wrap<Stmt>: crate::fb_case4::Tr,
        Wrap<u8>: crate::fb_case4::Tr,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |w| Tr::count(&**w)) + self.1.count()
        }
    }
}

#[test]
fn flatten_bounds_case4_one_use_on_the_cycle() {
    use fb_case4::{Stmt, Tr, Wrap};
    let s = Stmt(Some(Box::new(Wrap(Stmt(None, Wrap(10))))), Wrap(100));
    assert_eq!(s.count(), 115);
    assert_eq!(Wrap(s).count(), 116);
    assert_eq!(Wrap(5u8).count(), 6);
}

/// Case 4 with `Wrap` and the leaf impl outside the module, through a rule.
#[decycle::announce::announce(
    announce = ::decycle::announce,
    allow_std_prelude = true,
    meta = decycle::rules((FbWrap4<$t:ty>) => { $t: FbRuleTr4 })
)]
pub trait FbRuleTr4 {
    fn count(&self) -> usize;
}

pub struct FbWrap4<T>(pub T);

impl<T: FbRuleTr4> FbRuleTr4 for FbWrap4<T> {
    fn count(&self) -> usize {
        1 + self.0.count()
    }
}

impl FbRuleTr4 for u8 {
    fn count(&self) -> usize {
        *self as usize
    }
}

#[expand_bridge::flatten_bounds_fetching(crate::FbRuleTr4; FbRuleTr4)]
pub mod fb_case4_rule {
    use super::FbWrap4;
    pub struct Stmt(pub Option<Box<FbWrap4<Stmt>>>, pub FbWrap4<u8>);

    impl crate::FbRuleTr4 for Stmt
    where
        FbWrap4<Stmt>: crate::FbRuleTr4,
        FbWrap4<u8>: crate::FbRuleTr4,
    {
        fn count(&self) -> usize {
            use crate::FbRuleTr4;
            1 + self.0.as_ref().map_or(0, |w| FbRuleTr4::count(&**w)) + self.1.count()
        }
    }
}

#[test]
fn flatten_bounds_case4_through_a_rule() {
    use fb_case4_rule::Stmt;
    let s = Stmt(
        Some(Box::new(FbWrap4(Stmt(None, FbWrap4(10))))),
        FbWrap4(100),
    );
    assert_eq!(FbRuleTr4::count(&s), 115);
    assert_eq!(FbRuleTr4::count(&FbWrap4(s)), 116);
}

/// Case 5: a bound more general than the header it reaches.
#[expand_bridge::flatten_bounds_with_graph(crate::fb_case5::Tr)]
pub mod fb_case5 {
    pub trait Tr<V> {
        fn count(&self) -> usize;
    }
    pub struct X(pub Option<Box<A>>);
    pub struct A(pub Option<Box<X>>);

    impl<V> crate::fb_case5::Tr<V> for X
    where
        A: crate::fb_case5::Tr<V>,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |a| <A as Tr<V>>::count(a))
        }
    }
    impl<T> crate::fb_case5::Tr<Vec<T>> for A
    where
        X: crate::fb_case5::Tr<Vec<T>>,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |x| <X as Tr<Vec<T>>>::count(x))
        }
    }
}

#[test]
fn flatten_bounds_case5_a_more_general_bound() {
    use fb_case5::{Tr, A, X};
    fn need<T: Tr<Vec<u8>>>(t: &T) -> usize {
        t.count()
    }
    let x = X(Some(Box::new(A(Some(Box::new(X(Some(Box::new(A(
        None,
    ))))))))));
    assert_eq!(need(&x), 4);
    assert_eq!(need(&A(Some(Box::new(x)))), 5);
}

/// Case 6: a bound that grows without end is an error of the graph.
pub mod fb_case6 {
    #[expand_bridge::flatten_bounds_graph_error(crate::fb_case6::m::Tr)]
    pub mod m {
        pub trait Tr {}
        pub struct G<T>(pub T);
        pub struct W<T>(pub T);
        impl crate::fb_case6::m::Tr for u8 {}
        impl<T> crate::fb_case6::m::Tr for G<T> where G<W<T>>: crate::fb_case6::m::Tr {}
    }
}

#[test]
fn flatten_bounds_case6_a_growing_bound_is_an_error() {
    assert!(
        fb_case6::GRAPH_ERROR.starts_with(
            "decycle: `G<W<W<W<W<W<W<W<W<T>>>>>>>>>: crate::fb_case6::m::Tr` grows without end"
        ),
        "{}",
        fb_case6::GRAPH_ERROR
    );
}

/// With a graph of `analyze_items`, case 1 works too: the bound on the cycle needs nothing that
/// the graph does not show.
#[expand_bridge::flatten_bounds_with_peeled_graph(crate::fb_peeled::Tr)]
pub mod fb_peeled {
    pub trait Tr {
        fn count(&self) -> usize;
    }
    pub struct Wrap<T>(pub T);
    pub struct Stmt(pub Option<Box<Wrap<Stmt>>>);

    impl<T: crate::fb_peeled::Tr> crate::fb_peeled::Tr for Wrap<T> {
        fn count(&self) -> usize {
            1 + self.0.count()
        }
    }
    impl crate::fb_peeled::Tr for Stmt
    where
        Wrap<Stmt>: crate::fb_peeled::Tr,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |w| Tr::count(&**w))
        }
    }
}

#[test]
fn flatten_bounds_takes_a_graph_of_analyze_items() {
    use fb_peeled::{Stmt, Tr, Wrap};
    assert_eq!(Stmt(Some(Box::new(Wrap(Stmt(None))))).count(), 3);
}

/// Case 1 through a bound under `for<..>`: `List` needs `Sub<'r>` for every `'r`, and each
/// `Sub<'r>` needs `List` and `&'r u8: Show`.
pub trait FbShow {
    fn show(&self) -> usize;
}

impl FbShow for &u8 {
    fn show(&self) -> usize {
        **self as usize
    }
}

#[expand_bridge::flatten_bounds_with_graph(crate::fb_hrtb::Tr)]
pub mod fb_hrtb {
    use crate::FbShow;
    pub trait Tr<A> {
        fn count(&self) -> usize;
    }
    pub struct List(pub u8, pub Option<Box<List>>);
    pub struct Sub<'r>(pub &'r List);

    impl<A> crate::fb_hrtb::Tr<A> for List
    where
        for<'r> Sub<'r>: crate::fb_hrtb::Tr<A>,
    {
        fn count(&self) -> usize {
            self.1
                .as_ref()
                .map_or(0, |l| <Sub<'_> as Tr<A>>::count(&Sub(l)))
        }
    }
    impl<'r, A> crate::fb_hrtb::Tr<A> for Sub<'r>
    where
        List: crate::fb_hrtb::Tr<A>,
        &'r u8: FbShow,
    {
        fn count(&self) -> usize {
            (&self.0 .0).show() + <List as Tr<A>>::count(self.0)
        }
    }
}

#[test]
fn flatten_bounds_case1_through_a_bound_under_for() {
    use fb_hrtb::{List, Tr};
    let list = List(1, Some(Box::new(List(2, Some(Box::new(List(3, None)))))));
    assert_eq!(<List as Tr<()>>::count(&list), 5);
}

/// A bound that a bound carried under `for<..>` states already is dropped, as the engine drops it:
/// `&'r T: Clone` beside `for<'r1> &'r1 T: Clone`, the impl's `T` a fixed name (`E0283` before).
#[expand_bridge::flatten_bounds_with_graph(crate::fb_instance::Tr)]
pub mod fb_instance {
    pub trait Tr<A> {
        fn depth(&self) -> usize;
    }
    pub struct List<T>(pub T, pub usize);
    pub struct Sub<'r, T>(pub &'r List<T>);

    impl<T, A> crate::fb_instance::Tr<A> for List<T>
    where
        for<'r> Sub<'r, T>: crate::fb_instance::Tr<A>,
    {
        fn depth(&self) -> usize {
            if self.1 == 0 {
                0
            } else {
                1 + <Sub<'_, T> as Tr<A>>::depth(&Sub(self))
            }
        }
    }
    impl<'r, T, A> crate::fb_instance::Tr<A> for Sub<'r, T>
    where
        List<T>: crate::fb_instance::Tr<A>,
        &'r T: Clone,
    {
        fn depth(&self) -> usize {
            let t: &'r T = &self.0 .0;
            let _copy = t.clone();
            self.0 .1 + 100
        }
    }
}

#[test]
fn flatten_bounds_drops_a_stated_instance() {
    use fb_instance::{List, Tr};
    assert_eq!(<List<u8> as Tr<u8>>::depth(&List(1, 1)), 102);
}

/// A bound on a tuple, or on a reference, is followed through the impls of the module for them,
/// which have no node, as the engine follows it (`E0275` before: they were not followed).
#[expand_bridge::flatten_bounds_with_graph(crate::fb_no_node::Tr)]
pub mod fb_no_node {
    pub trait Tr {
        fn count(&self) -> usize;
    }
    pub struct Stmt(pub Option<Box<(Expr, u8)>>);
    pub struct Expr(pub Stmt);
    pub struct Node(pub Option<Box<Leaf>>);
    pub struct Leaf(pub Node);

    impl<A: crate::fb_no_node::Tr, B: crate::fb_no_node::Tr> crate::fb_no_node::Tr for (A, B) {
        fn count(&self) -> usize {
            self.0.count() + self.1.count()
        }
    }
    impl<T: crate::fb_no_node::Tr + ?Sized> crate::fb_no_node::Tr for &T {
        fn count(&self) -> usize {
            (**self).count()
        }
    }
    impl crate::fb_no_node::Tr for u8 {
        fn count(&self) -> usize {
            *self as usize
        }
    }
    impl crate::fb_no_node::Tr for Stmt
    where
        (Expr, u8): crate::fb_no_node::Tr,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |pair| Tr::count(&**pair))
        }
    }
    impl crate::fb_no_node::Tr for Expr
    where
        Stmt: crate::fb_no_node::Tr,
    {
        fn count(&self) -> usize {
            1 + self.0.count()
        }
    }
    impl crate::fb_no_node::Tr for Node
    where
        for<'a> &'a Leaf: crate::fb_no_node::Tr,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |l| Tr::count(&&**l))
        }
    }
    impl crate::fb_no_node::Tr for Leaf
    where
        Node: crate::fb_no_node::Tr,
    {
        fn count(&self) -> usize {
            1 + self.0.count()
        }
    }
}

#[test]
fn flatten_bounds_follows_impls_with_no_node() {
    use fb_no_node::{Expr, Leaf, Node, Stmt, Tr};
    // Stmt(1) + (Expr(1) + Stmt(1), 10)
    assert_eq!(Stmt(Some(Box::new((Expr(Stmt(None)), 10)))).count(), 13);
    // Node(1) + Leaf(1) + Node(1)
    assert_eq!(Node(Some(Box::new(Leaf(Node(None))))).count(), 3);
}

/// `module` after `flatten_bounds::process_module_with_graph`, over the graph of
/// `analyze_announced` (`announced`) or `analyze_items`, for the trait `Tr`, as text.
fn flatten_bounds_output(module: &syn::ItemMod, announced: bool) -> String {
    use decycle::analysis::{analyze_announced, analyze_items, peel_generic_args, PathKey};
    let traits = [PathKey::new(syn::parse_quote!(Tr))].into();
    let items = &module.content.as_ref().unwrap().1;
    let graph = if announced {
        analyze_announced(items, &traits, &Default::default()).unwrap()
    } else {
        analyze_items(items, &traits, peel_generic_args)
    };
    decycle::flatten_bounds::process_module_with_graph(
        module.clone(),
        &graph,
        &syn::parse_quote!(::decycle),
    )
    .to_string()
}

/// The impls of `module` after `flatten_bounds::process_module_with_graph`, over the graph of
/// `analyze_announced` (`announced`) or `analyze_items`, for the trait `Tr`: each as
/// `self type => where clause`, squished.
fn flatten_bounds_where_clauses(module: &syn::ItemMod, announced: bool) -> Vec<String> {
    let out: syn::ItemMod = syn::parse_str(&flatten_bounds_output(module, announced)).unwrap();
    let squish = |t: &dyn quote::ToTokens| -> String {
        t.to_token_stream().to_string().split_whitespace().collect()
    };
    out.content
        .unwrap()
        .1
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(im) => Some(format!(
                "{} => {}",
                squish(&im.self_ty),
                squish(&im.generics.where_clause)
            )),
            _ => None,
        })
        .collect()
}

/// Only a bound on a cycle is replaced, where the impl writes it, by what the cycle needs: the
/// leaves of its nodes (`Stmt: Clone`, from `Wrap`'s impl), and the bounds that leave it
/// (`Wrap<u8>: Tr`, which the impl states already). `u8: Tr` holds, and is not written.
#[test]
fn flatten_bounds_replaces_a_bound_on_a_cycle_by_what_the_cycle_needs() {
    let module: syn::ItemMod = syn::parse_quote! {
        mod m {
            #[decycle]
            pub trait Tr {}
            pub struct Wrap<T>(pub T);
            pub struct Stmt;
            impl Tr for u8 {}
            impl<T: Tr + Clone> Tr for Wrap<T> {}
            impl Tr for Stmt where Wrap<Stmt>: Tr, Wrap<u8>: Tr, Stmt: Default {}
        }
    };
    assert_eq!(
        flatten_bounds_where_clauses(&module, true),
        [
            "u8 => ",
            "Wrap<T> => ",
            "Stmt => whereStmt:Clone,Wrap<u8>:Tr,Stmt:Default",
        ]
    );
}

/// A cycle through a bound under `for<'r>`: the leaf it needs keeps the `for<..>`, renamed in the
/// impl that has a `'r`, where the bound it states already is dropped.
#[test]
fn flatten_bounds_writes_a_leaf_under_for() {
    let module: syn::ItemMod = syn::parse_quote! {
        mod m {
            pub struct List;
            pub struct Sub<'r>(&'r u8);
            impl<A> Tr<A> for List where for<'r> Sub<'r>: Tr<A> {}
            impl<'r, A> Tr<A> for Sub<'r> where List: Tr<A>, &'r u8: Show {}
        }
    };
    assert_eq!(
        flatten_bounds_where_clauses(&module, true),
        [
            "List => wherefor<'r>&'ru8:Show",
            "Sub<'r> => wherefor<'r1>&'r1u8:Show",
        ]
    );
}

/// A graph of `analyze_items` stores no leaves, and fills in nothing through a generic impl: it
/// does not show the `Stmt<S>: Clone` that `Wrap`'s impl needs, where the graph of
/// `analyze_announced` has it. Without it, `Stmt<S>: Tr` would hold for every `S`, so a body or a
/// caller could pick another method, and the program compile and do something else. The rewrite
/// reads what the node needs from `Wrap`'s impl, and it is an error.
#[test]
fn flatten_bounds_with_a_graph_of_analyze_items_rejects_a_missing_leaf() {
    let module: syn::ItemMod = syn::parse_quote! {
        mod m {
            pub struct Wrap<T>(pub T);
            pub struct Stmt<S>(pub S);
            impl<T: Tr + Clone> Tr for Wrap<T> {}
            impl<S> Tr for Stmt<S> where Wrap<Stmt<S>>: Tr {}
        }
    };
    assert_eq!(
        flatten_bounds_where_clauses(&module, true),
        ["Wrap<T> => ", "Stmt<S> => whereStmt<S>:Clone"]
    );
    let out = flatten_bounds_output(&module, false);
    assert!(
        out.contains(
            "decycle: this bound is on a cycle through `Wrap<Stmt<S>>: Tr`, and \
             `impl<T: Tr + Clone> Tr for Wrap<T>` needs `Stmt<S>: Clone` for it, which the graph \
             does not show"
        ),
        "{out}"
    );
}

/// A graph of `analyze_announced` leaves the where clause of a node whose proof leaves something
/// out `None`: here `T::Out: Clone`, which cannot be written once `T` is `Stmt<S>`. The rewrite
/// reads it from `Wrap`'s impl, and it is an error, as in the engine: without it, `Stmt<S>: Tr`
/// would hold for every `S`.
#[test]
fn flatten_bounds_rejects_a_cycle_that_leaves_a_bound_out() {
    let module: syn::ItemMod = syn::parse_quote! {
        mod m {
            pub struct Wrap<T>(pub T);
            pub struct Stmt<S>(pub S);
            impl<T: Tr> Tr for Wrap<T> where T::Out: Clone {}
            impl<S> Tr for Stmt<S> where Wrap<Stmt<S>>: Tr {}
        }
    };
    let out = flatten_bounds_output(&module, true);
    assert!(
        out.contains(
            "decycle: this bound is on a cycle through `Wrap<Stmt<S>>: Tr`, and what proves that \
             needs `T::Out: Clone`, a bound on an associated type of a parameter"
        ),
        "{out}"
    );
}

/// A bound on an associated type of a node on the impl's own cycle: rustc proves the node to read
/// the type, which needs the impl again (`E0275` before).
#[test]
fn flatten_bounds_rejects_a_projection_of_a_node_on_the_cycle() {
    let module: syn::ItemMod = syn::parse_quote! {
        mod m {
            pub struct A;
            pub struct B;
            impl Tr for A where B: Tr, <B as Tr>::Out: Clone {}
            impl Tr for B where A: Tr {}
        }
    };
    let out = flatten_bounds_output(&module, true);
    assert!(
        out.contains(
            "decycle: this bound names `<B as Tr>::Out`, an associated type of `B: Tr`, which is \
             on a cycle with this impl"
        ),
        "{out}"
    );
}

/// A bound with an associated-type constraint on a cycle, toward an impl with no parameters: the
/// constraint would be lost (`B`'s impl may give `Out` another type), so it is an error, as in the
/// engine.
#[test]
fn flatten_bounds_rejects_a_constraint_on_a_cycle() {
    let module: syn::ItemMod = syn::parse_quote! {
        mod m {
            pub struct A;
            pub struct B;
            impl Tr for A where B: Tr<Out = u8> {}
            impl Tr for B where A: Tr {}
        }
    };
    let out = flatten_bounds_output(&module, true);
    assert!(
        out.contains(
            "decycle: this bound is on a cycle through `B: Tr<Out = u8>`, whose associated-type \
             constraint would be lost when the bounds on the cycle are replaced"
        ),
        "{out}"
    );
}

/// `Self` in a node of `A`'s impl is `A`. `B`'s rewrite goes through `A`, which has no parameters:
/// its bound `Vec<Self::Out>: Tr` is left out, not written in `B`, where `Self` is `B`. `A` states
/// it. Before, `B` got `Vec<Self::Out>: Tr`.
#[test]
fn flatten_bounds_does_not_carry_self_of_another_impl() {
    let module: syn::ItemMod = syn::parse_quote! {
        mod m {
            pub struct A;
            pub struct B;
            impl<T: Tr> Tr for Vec<T> {}
            impl Tr for A where B: Tr, Vec<Self::Out>: Tr {}
            impl Tr for B where A: Tr {}
        }
    };
    assert_eq!(
        flatten_bounds_where_clauses(&module, true),
        ["Vec<T> => ", "A => whereVec<Self::Out>:Tr", "B => ",]
    );
}

/// An impl with an elided lifetime in its header (`&Foo`) has a parameter: the rewrite does not
/// see through it, so its `Self: Copy` is not carried into `Bar` as `&Foo: Copy`, which cannot be
/// written there (`E0637`). `Bar` gets what its cycle needs, `&'static Foo: Copy`.
#[test]
fn flatten_bounds_does_not_see_through_an_elided_header() {
    let module: syn::ItemMod = syn::parse_quote! {
        mod m {
            pub struct Foo;
            pub struct Bar;
            impl Tr for &Foo where Bar: Tr, Self: Copy {}
            impl Tr for Bar where &'static Foo: Tr {}
        }
    };
    let clauses = flatten_bounds_where_clauses(&module, true);
    assert_eq!(clauses[1], "Bar => where&'staticFoo:Copy");
}

/// A malformed graph is a compile error, with the module as given, its markers taken.
#[test]
fn flatten_bounds_rejects_a_malformed_graph() {
    use decycle::analysis::safegraph::graph::Graph as _;
    use decycle::analysis::{Graph, ObligationNode};
    let module: syn::ItemMod = syn::parse_quote! {
        mod m {
            #[decycle]
            pub trait Tr {}
            pub struct List;
            impl Tr for List {}
        }
    };
    let mut graph = Graph::default();
    graph.scope_mut(|mut ctx| {
        ctx.insert_node(ObligationNode {
            in_module: true,
            generics: Default::default(),
            ty: syn::parse_quote!(&List),
            trait_path: syn::parse_quote!(Tr),
            binder: None,
        })
        .unwrap();
    });
    let out = decycle::flatten_bounds::process_module_with_graph(
        module,
        &graph,
        &syn::parse_quote!(::decycle),
    )
    .to_string();
    assert!(out.contains("which is not a path"), "{out}");
    assert!(out.contains("pub struct List"), "{out}");
    assert!(!out.contains("decycle ]"), "{out}");
}
