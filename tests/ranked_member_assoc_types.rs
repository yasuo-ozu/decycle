//! In a ranked body, a qualified path to another member's associated type, or to a method whose
//! signature names one, goes to the public trait. There the associated type is the member's own.
//!
//! The engine rank-lowers a cyclic bound (`Stmt<S>: Tr<A>`) to `Stmt<S>: TrRanked<Rank, A>`. At a
//! generic `Rank`, `<Stmt<S> as TrRanked<Rank, A>>::Error` has only the trait's bounds, so a body
//! that needed it to be `Stmt`'s own error failed with `E0277` on `?`. Only a method whose signature
//! names an associated type is moved: any other call still goes down the rank chain. Each scenario
//! runs past the floor (40 levels), at the default `recurse_level` and at 1.
#![allow(dead_code)]

use decycle::decycle;

#[decycle]
pub trait Tr<A>: ::core::marker::Sized {
    type Error: ::core::convert::Into<::std::string::String>;
    fn run(a: &A, depth: u32) -> ::core::result::Result<Self, Self::Error>;
}

pub struct LeafErr;
impl From<LeafErr> for String {
    fn from(_: LeafErr) -> String {
        "leaf".into()
    }
}

/// A leaf outside the cycle whose impls are atom-specific, so its error is known only per atom.
pub struct Leaf;
impl Tr<u8> for Leaf {
    type Error = LeafErr;
    fn run(_: &u8, _: u32) -> Result<Self, LeafErr> {
        Ok(Leaf)
    }
}
impl Tr<char> for Leaf {
    type Error = LeafErr;
    fn run(_: &char, _: u32) -> Result<Self, LeafErr> {
        Ok(Leaf)
    }
}

/// Run `f` on a thread of its own, whose re-entry registry is empty.
fn fresh(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(f).join().unwrap();
}

// Each member's error is the leaf's, and each body converts the other member's error into its own
// with `?`: by the bare trait name, and with `self::`.
macro_rules! issue {
    ($name:ident [$($args:tt)*]) => {
        #[decycle($($args)*)]
        pub mod $name {
            use super::Leaf;
            #[decycle]
            use super::Tr;
            use ::core::marker::PhantomData;

            pub struct Expr<S>(pub PhantomData<S>);
            pub struct Stmt<S>(pub PhantomData<S>);

            impl<A, S> Tr<A> for Expr<S>
            where
                Leaf: crate::Tr<A>,
                Stmt<S>: Tr<A>,
            {
                type Error = <Leaf as crate::Tr<A>>::Error;
                fn run(a: &A, depth: u32) -> Result<Self, Self::Error> {
                    if depth == 0 {
                        <Leaf as crate::Tr<A>>::run(a, 0)?;
                        return Ok(Expr(PhantomData));
                    }
                    <Stmt<S> as Tr<A>>::run(a, depth - 1)?;
                    Ok(Expr(PhantomData))
                }
            }

            impl<A, S> Tr<A> for Stmt<S>
            where
                Leaf: crate::Tr<A>,
                Expr<S>: Tr<A>,
            {
                type Error = <Leaf as crate::Tr<A>>::Error;
                fn run(a: &A, depth: u32) -> Result<Self, Self::Error> {
                    if depth == 0 {
                        <Leaf as crate::Tr<A>>::run(a, 0)?;
                        return Ok(Stmt(PhantomData));
                    }
                    <Expr<S> as self::Tr<A>>::run(a, depth - 1)?;
                    Ok(Stmt(PhantomData))
                }
            }
        }
    };
}
issue!(issue_ranked[]);
issue!(issue_ranked_l1[recurse_level = 1]);

#[test]
fn a_member_error_converts_with_question_mark() {
    fresh(|| assert!(<issue_ranked::Expr<()> as Tr<u8>>::run(&b'x', 40).is_ok()));
    fresh(|| assert!(<issue_ranked::Stmt<()> as Tr<char>>::run(&'x', 41).is_ok()));
    fresh(|| assert!(<issue_ranked_l1::Expr<()> as Tr<u8>>::run(&b'x', 40).is_ok()));
    fresh(|| assert!(<issue_ranked_l1::Stmt<()> as Tr<char>>::run(&'x', 41).is_ok()));
}

// The body names the other member's associated type too, and converts it through the trait's
// bound. The type and the call both go to the public trait, so they agree.
macro_rules! named_type {
    ($name:ident [$($args:tt)*]) => {
        #[decycle($($args)*)]
        pub mod $name {
            use super::Leaf;
            #[decycle]
            use super::Tr;
            use ::core::marker::PhantomData;

            pub struct Expr<S>(pub PhantomData<S>);
            pub struct Stmt<S>(pub PhantomData<S>);

            impl<A, S> Tr<A> for Expr<S>
            where
                Leaf: crate::Tr<A>,
                Stmt<S>: Tr<A>,
            {
                type Error = String;
                fn run(a: &A, depth: u32) -> Result<Self, String> {
                    if depth == 0 {
                        <Leaf as crate::Tr<A>>::run(a, 0).map_err(Into::into)?;
                        return Ok(Expr(PhantomData));
                    }
                    <Stmt<S> as Tr<A>>::run(a, depth - 1)
                        .map_err(<<Stmt<S> as Tr<A>>::Error as Into<String>>::into)?;
                    Ok(Expr(PhantomData))
                }
            }

            impl<A, S> Tr<A> for Stmt<S>
            where
                Leaf: crate::Tr<A>,
                Expr<S>: Tr<A>,
            {
                type Error = String;
                fn run(a: &A, depth: u32) -> Result<Self, String> {
                    if depth == 0 {
                        <Leaf as crate::Tr<A>>::run(a, 0).map_err(Into::into)?;
                        return Ok(Stmt(PhantomData));
                    }
                    let r: Result<Expr<S>, <Expr<S> as Tr<A>>::Error> =
                        <Expr<S> as Tr<A>>::run(a, depth - 1);
                    r?;
                    Ok(Stmt(PhantomData))
                }
            }
        }
    };
}
named_type!(named_type_ranked[]);
named_type!(named_type_ranked_l1[recurse_level = 1]);

#[test]
fn a_member_associated_type_named_in_the_body_is_the_members_own() {
    fresh(|| assert!(<named_type_ranked::Expr<()> as Tr<u8>>::run(&b'x', 40).is_ok()));
    fresh(|| assert!(<named_type_ranked_l1::Stmt<()> as Tr<char>>::run(&'x', 41).is_ok()));
}

// A call on `Self` by a qualified path: through the rank-lowered `Self` bound its error was opaque
// too.
macro_rules! self_call {
    ($name:ident [$($args:tt)*]) => {
        #[decycle($($args)*)]
        pub mod $name {
            use super::Leaf;
            #[decycle]
            use super::Tr;
            use ::core::marker::PhantomData;

            pub struct Expr<S>(pub PhantomData<S>);

            impl<A, S> Tr<A> for Expr<S>
            where
                Leaf: crate::Tr<A>,
                Self: Tr<A>,
            {
                type Error = <Leaf as crate::Tr<A>>::Error;
                fn run(a: &A, depth: u32) -> Result<Self, Self::Error> {
                    if depth == 0 {
                        <Leaf as crate::Tr<A>>::run(a, 0)?;
                        return Ok(Expr(PhantomData));
                    }
                    <Self as Tr<A>>::run(a, depth - 1)?;
                    Ok(Expr(PhantomData))
                }
            }
        }
    };
}
self_call!(self_call_ranked[]);
self_call!(self_call_ranked_l1[recurse_level = 1]);

#[test]
fn a_call_on_self_sees_its_own_error() {
    fresh(|| assert!(<self_call_ranked::Expr<()> as Tr<u8>>::run(&b'x', 40).is_ok()));
    fresh(|| assert!(<self_call_ranked_l1::Expr<()> as Tr<u8>>::run(&b'x', 40).is_ok()));
}

/// A second trait, whose `Error` has no bound at all.
#[decycle]
pub trait Parse<A>: ::core::marker::Sized {
    type Error;
    fn parse(a: &A, depth: u32) -> ::core::result::Result<Self, Self::Error>;
}

// Across two traits: `Expr: Tr<A>` calls `Stmt: Parse<A>`, and the other way round.
macro_rules! cross_trait {
    ($name:ident [$($args:tt)*]) => {
        #[decycle($($args)*)]
        pub mod $name {
            #[decycle]
            use super::{Parse, Tr};
            use ::core::marker::PhantomData;

            pub struct Expr<S>(pub PhantomData<S>);
            pub struct Stmt<S>(pub PhantomData<S>);

            impl<A, S> Tr<A> for Expr<S>
            where
                Stmt<S>: Parse<A>,
            {
                type Error = String;
                fn run(a: &A, depth: u32) -> Result<Self, String> {
                    if depth > 0 {
                        <Stmt<S> as Parse<A>>::parse(a, depth - 1)?;
                    }
                    Ok(Expr(PhantomData))
                }
            }

            impl<A, S> Parse<A> for Stmt<S>
            where
                Expr<S>: Tr<A>,
            {
                type Error = String;
                fn parse(a: &A, depth: u32) -> Result<Self, String> {
                    if depth > 0 {
                        <Expr<S> as Tr<A>>::run(a, depth - 1)?;
                    }
                    Ok(Stmt(PhantomData))
                }
            }
        }
    };
}
cross_trait!(cross_trait_ranked[]);
cross_trait!(cross_trait_ranked_l1[recurse_level = 1]);

#[test]
fn a_member_error_converts_across_traits() {
    fresh(|| assert!(<cross_trait_ranked::Expr<()> as Tr<u8>>::run(&b'x', 40).is_ok()));
    fresh(|| assert!(<cross_trait_ranked_l1::Stmt<()> as Parse<u8>>::parse(&b'x', 41).is_ok()));
}

// `out` names `Self::Out` and goes to the public trait, so it runs at any depth, also without the
// re-entry registry. `size` names no associated type and stays on the ranked twin, so without the
// registry it stops at the floor, two levels down, as any ranked call does.
#[decycle(recurse_level = 2, support_infinite_cycle = false)]
pub mod fixed_depth {
    #[decycle]
    pub trait Walk {
        type Out;
        fn out(&self, n: u32) -> Self::Out;
        fn size(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Walk for A
    where
        B: Walk,
    {
        type Out = u32;
        fn out(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                <B as Walk>::out(&B, n - 1) + 1
            }
        }
        fn size(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                <B as Walk>::size(&B, n - 1) + 1
            }
        }
    }

    impl Walk for B
    where
        A: Walk,
    {
        type Out = u32;
        fn out(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                <A as Walk>::out(&A, n - 1) + 1
            }
        }
        fn size(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                <A as Walk>::size(&A, n - 1) + 1
            }
        }
    }
}

#[test]
fn a_method_naming_an_associated_type_reaches_the_public_trait() {
    use fixed_depth::Walk;
    assert_eq!(fixed_depth::A.out(40), 40);
    assert_eq!(fixed_depth::A.size(1), 1);
}

#[test]
#[should_panic(expected = "decycle: cycle limit reached")]
fn a_method_naming_no_associated_type_stays_ranked() {
    use fixed_depth::Walk;
    fixed_depth::A.size(40);
}
