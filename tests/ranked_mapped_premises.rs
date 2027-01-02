//! Premises carried along a cycle's bounds, for the ranked engine's re-entry registrations.
//!
//! A frame of the ranked engine registers the re-entry fn of each impl its bounds reach, and the
//! registration compiles only if the frame's impl states that impl's premises. Premise sharing
//! carries them along the bounds, with the parameters renamed to the receiving impl's. Here they
//! are premises the ranked engine used to leave out: a `for<..>` bound, under parameters named
//! differently on each impl, and a bound on `Self`. A run past the floor then found no re-entry fn
//! and panicked. Each case runs well past the floor, at the default `recurse_level` and at 1,
//! along every path, and on the structural engine too.
//!
//! Each run starts on a fresh thread. A re-entry fn that an earlier run on the thread registered
//! stays registered, and would stand in for the one missing.

#![allow(dead_code)]

use core::fmt::Debug;

/// Run `f` on a thread of its own, whose re-entry registry is empty.
fn fresh(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(f).join().unwrap();
}

/// Emit `$items` in a ranked module at the default `recurse_level`, at `recurse_level = 1`, and in
/// a structural module, and run `$body` against each.
macro_rules! engines {
    ($name:ident { $($items:tt)* } run $body:block) => {
        mod $name {
            #[decycle::decycle]
            pub mod ranked {
                #[allow(unused_imports)]
                use super::super::*;
                $($items)*
            }
            #[decycle::decycle(recurse_level = 1)]
            pub mod ranked_l1 {
                #[allow(unused_imports)]
                use super::super::*;
                $($items)*
            }
            #[decycle::decycle(structural)]
            pub mod structural {
                #[allow(unused_imports)]
                use super::super::*;
                $($items)*
            }
        }
        #[test]
        fn $name() {
            {
                use $name::ranked::*;
                $body
            }
            {
                use $name::ranked_l1::*;
                $body
            }
            {
                use $name::structural::*;
                $body
            }
        }
    };
}

/// `Clone + Debug`.
#[derive(Clone, Debug)]
pub struct Tok(pub u8);

pub trait Frob {
    fn frob(&self) -> i64;
}

#[allow(clippy::needless_lifetimes)]
impl<'x> Frob for &'x i64 {
    fn frob(&self) -> i64 {
        **self
    }
}

// ---- parameters named differently on each impl -------------------------------------------

/// A parser over input `A`, with its wrapper impls outside the modules, as generated code has them.
pub mod parse {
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
}

// The premise is `Group`'s `for<'x> &'x A: Debug`. `Stmt` reaches `Group`, and `Expr` reaches
// `Stmt`, each under another parameter name, so it is carried as `for<'x> &'x B: Debug` and
// `for<'x> &'x C: Debug`. The second run goes down `Neg` to a `Group` that no `Group` frame is
// above: only `Stmt`'s frame can register `Group`'s re-entry fn.
macro_rules! grammar {
    ($m:ident [$($args:tt)*]) => {
        #[decycle::decycle($($args)*)]
        pub mod $m {
            #[decycle]
            use crate::parse::Parse;

            pub enum Expr {
                Lit(i64),
                Neg(Box<Expr>),
                Block(Vec<Stmt>),
            }

            pub enum Stmt {
                Expr(Expr),
                Group(Group),
            }

            pub struct Group {
                pub items: Vec<Expr>,
            }

            impl<C> Parse<C> for Expr
            where
                Box<Expr>: Parse<C>,
                Vec<Stmt>: Parse<C>,
            {
                fn parse(&self, input: &C) -> i64 {
                    match self {
                        Expr::Lit(n) => *n,
                        Expr::Neg(e) => -e.parse(input),
                        Expr::Block(stmts) => stmts.iter().map(|s| s.parse(input)).sum(),
                    }
                }
            }

            impl<B> Parse<B> for Stmt
            where
                Expr: Parse<B>,
                Group: Parse<B>,
            {
                fn parse(&self, input: &B) -> i64 {
                    match self {
                        Stmt::Expr(e) => e.parse(input),
                        Stmt::Group(g) => g.parse(input),
                    }
                }
            }

            impl<A> Parse<A> for Group
            where
                Vec<Expr>: Parse<A>,
                A: ::core::clone::Clone,
                for<'x> &'x A: ::core::fmt::Debug,
            {
                fn parse(&self, input: &A) -> i64 {
                    let copy = input.clone();
                    let _shown = ::std::format!("{:?}", &copy);
                    self.items.iter().map(|e| e.parse(&copy)).sum()
                }
            }
        }
    };
}

grammar!(renamed_ranked []);
grammar!(renamed_ranked_l1[recurse_level = 1]);
grammar!(renamed_structural[structural]);

macro_rules! parse_deep {
    ($m:ident) => {{
        use crate::parse::Parse;
        use $m::{Expr, Group, Stmt};
        fresh(|| {
            let mut nested = Expr::Lit(1);
            for _ in 0..40 {
                nested = Expr::Block(vec![Stmt::Group(Group {
                    items: vec![nested],
                })]);
            }
            assert_eq!(nested.parse(&Tok(0)), 1, "{}", stringify!($m));
        });
        fresh(|| {
            let mut negated = Expr::Block(vec![Stmt::Group(Group {
                items: vec![Expr::Lit(2)],
            })]);
            for _ in 0..40 {
                negated = Expr::Neg(Box::new(negated));
            }
            assert_eq!(negated.parse(&Tok(0)), 2, "{}", stringify!($m));
        });
    }};
}

#[test]
fn renamed_parameters() {
    parse_deep!(renamed_ranked);
    parse_deep!(renamed_ranked_l1);
    parse_deep!(renamed_structural);
}

// ---- the other premises -------------------------------------------------------------------

// `Expr<'x>` declares the lifetime that `Term`'s premise binds, so the premise arrives with its
// binder renamed apart (`for<'x__decycle_hr> &'x__decycle_hr T: Debug`). The ranked engine reads
// a `for<..>` up to the names it binds, so `Expr`'s frame still registers `Term`'s re-entry fn.
engines! {
    binder_renamed_apart {
        #[decycle] pub trait Eval<T> { fn eval(&self, t: &T) -> usize; }
        pub enum Expr<'x> { Leaf(&'x str), Neg(Box<Expr<'x>>), Term(Box<Term<'x>>) }
        pub struct Term<'t>(pub Box<Expr<'t>>);
        impl<'x, T> Eval<T> for Expr<'x> where Expr<'x>: Eval<T>, Term<'x>: Eval<T> {
            fn eval(&self, t: &T) -> usize {
                match self {
                    Expr::Leaf(s) => s.len(),
                    Expr::Neg(e) => e.eval(t) + 1,
                    Expr::Term(term) => term.eval(t),
                }
            }
        }
        impl<'t, U> Eval<U> for Term<'t> where Expr<'t>: Eval<U>, for<'x> &'x U: Debug {
            fn eval(&self, t: &U) -> usize {
                let _shown = format!("{:?}", t);
                self.0.eval(t)
            }
        }
    }
    run {
        fresh(|| {
            let text = String::from("ab");
            let mut e = Expr::Term(Box::new(Term(Box::new(Expr::Leaf(&text)))));
            for _ in 0..40 {
                e = Expr::Neg(Box::new(e));
            }
            assert_eq!(e.eval(&Tok(0)), 42);
        });
        fresh(|| {
            let text = String::from("ab");
            let mut e = Expr::Leaf(&text);
            for _ in 0..40 {
                e = Expr::Term(Box::new(Term(Box::new(e))));
            }
            assert_eq!(e.eval(&Tok(0)), 2);
        });
    }
}

// A `for<..>` premise that names no parameter, across two traits: `B` reaches `A`, whose impl
// needs `for<'a> &'a i64: Frob`. At `recurse_level = 1` a call on `B` meets `A`'s floor at once,
// so only `B`'s frame can register it.
engines! {
    parameterless_binder_across_traits {
        #[decycle] pub trait Ca { fn ca(&self, n: usize) -> usize; }
        #[decycle] pub trait Cb { fn cb(&self, n: usize) -> usize; }
        pub struct A;
        pub struct B;
        impl Ca for A where B: Cb, for<'a> &'a i64: crate::Frob {
            fn ca(&self, n: usize) -> usize {
                let v: i64 = 7;
                let _ = crate::Frob::frob(&&v);
                if n == 0 { 0 } else { B.cb(n - 1) + 1 }
            }
        }
        impl Cb for B where A: Ca {
            fn cb(&self, n: usize) -> usize {
                if n == 0 { 0 } else { A.ca(n - 1) + 1 }
            }
        }
    }
    run {
        fresh(|| assert_eq!(A.ca(500), 500));
        fresh(|| assert_eq!(B.cb(500), 500));
    }
}

// Each impl has a bound on `Self` of its own (`Self: Send` on `A`, `Self: Sync` on `B`). Each is
// carried to the other impl as a bound on the other's self type (`B<T>: Sync` on `A`'s impl).
engines! {
    bounds_on_self {
        #[decycle] pub trait Ca { fn ca(&self, n: usize) -> usize; }
        #[decycle] pub trait Cb { fn cb(&self, n: usize) -> usize; }
        pub struct A<T>(pub T);
        pub struct B<T>(pub T);
        impl<T: Clone> Ca for A<T> where B<T>: Cb, Self: Send {
            fn ca(&self, n: usize) -> usize {
                if n == 0 { 0 } else { B(self.0.clone()).cb(n - 1) + 1 }
            }
        }
        impl<T: Default> Cb for B<T> where A<T>: Ca, Self: Sync {
            fn cb(&self, n: usize) -> usize {
                if n == 0 { 0 } else { A(T::default()).ca(n - 1) + 1 }
            }
        }
    }
    run {
        fresh(|| assert_eq!(A(1i32).ca(50), 50));
        fresh(|| assert_eq!(B(1i32).cb(50), 50));
    }
}

// `Group`'s premise `for<'x> &'x A: Debug` reaches `Stmt` with `A = &'x str`, and `'x` is `Stmt`'s
// own lifetime. It arrives with its binder renamed apart
// (`for<'x__decycle_hr> &'x__decycle_hr &'x str: Debug`). It used to be left out, and decycle
// reported the bound, with a hint whose binder captured `Stmt`'s `'x` (`for<'x> &'x &'x str`).
// Ranked only: the structural engine drops `Group`'s bound `Stmt: Parse<A>`, which only
// `A = &'x str` meets. Not at `recurse_level = 1`: there a run that enters at `Group` meets
// `Stmt`'s floor at once, and no frame can register `Stmt`'s fn before it (`Group`'s cannot, as no
// impl covers `Stmt: Parse<A>` for every `A`), so decycle reports the bound.
macro_rules! own_lifetime {
    ($m:ident [$($args:tt)*]) => {
        #[decycle::decycle($($args)*)]
        pub mod $m {
            #[decycle]
            pub trait Parse<A> {
                fn parse(&self, input: &A, n: u32) -> i64;
            }
            pub struct Stmt;
            pub struct Group;
            impl<'x> Parse<&'x str> for Stmt where Group: Parse<&'x str> {
                fn parse(&self, input: &&'x str, n: u32) -> i64 {
                    if n == 0 { 0 } else { Group.parse(input, n - 1) + 1 }
                }
            }
            impl<A> Parse<A> for Group
            where
                Stmt: Parse<A>,
                for<'x> &'x A: ::core::fmt::Debug,
            {
                fn parse(&self, input: &A, n: u32) -> i64 {
                    let _shown = ::std::format!("{:?}", &input);
                    if n == 0 { 0 } else { Stmt.parse(input, n - 1) + 1 }
                }
            }
        }
    };
}

own_lifetime!(own_lifetime_ranked []);
own_lifetime!(own_lifetime_ranked_l2[recurse_level = 2]);

macro_rules! parse_own_lifetime {
    ($m:ident) => {{
        use $m::{Parse, Stmt};
        fresh(|| {
            let s = String::from("a");
            assert_eq!(Stmt.parse(&s.as_str(), 30), 30, "{}", stringify!($m));
        });
    }};
}

#[test]
fn own_lifetime_in_the_reached_argument() {
    parse_own_lifetime!(own_lifetime_ranked);
    parse_own_lifetime!(own_lifetime_ranked_l2);
}
