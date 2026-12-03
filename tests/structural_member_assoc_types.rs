//! In a structural body, another member's associated type is the one its impl defines.
//!
//! The engine keeps a bare cyclic bound (`Stmt<S>: Tr<A>`) as a where-clause on the impl that runs
//! the body, and a where-clause hides the member's impl: `<Stmt<S> as Tr<A>>::Error` was an opaque
//! projection there, so a body needing it to equal its own error failed (`E0277`, "`?` couldn't
//! convert the error"). The kept bound now states the member's associated types
//! (`Stmt<S>: Tr<A, Error = ..>`), as callers had to write by hand.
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

/// A non-cycle leaf whose impls are atom-specific, so its error is known only per atom.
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

/// Each member's error is the leaf's, and each body converts the other member's error into its own
/// with `?`. The calls use the bare trait name and method syntax alike.
#[decycle(structural)]
pub mod issue {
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
            Expr::<S>::run(a, depth - 1)?;
            Ok(Stmt(PhantomData))
        }
    }
}

/// The member's impl names its parameters differently (`B`, `T` for `A`, `S`), and its associated
/// type is built from them: the body needs `<Stmt<S> as Collect<A>>::Out` to be `Vec<S>`.
#[decycle(structural)]
pub mod renamed {
    #[decycle]
    pub trait Collect<A> {
        type Out;
        fn collect(&self, n: u32) -> Self::Out;
    }

    pub struct Expr<S>(pub S);
    pub struct Stmt<S>(pub S);

    impl<A, S: Clone> Collect<A> for Expr<S>
    where
        Stmt<S>: Collect<A>,
    {
        type Out = Vec<S>;
        fn collect(&self, n: u32) -> Vec<S> {
            if n == 0 {
                return vec![self.0.clone()];
            }
            let mut out: Vec<S> = Stmt(self.0.clone()).collect(n - 1);
            out.push(self.0.clone());
            out
        }
    }

    impl<B, T: Clone> Collect<B> for Stmt<T>
    where
        Expr<T>: Collect<B>,
    {
        type Out = Vec<T>;
        fn collect(&self, n: u32) -> Vec<T> {
            if n == 0 {
                return vec![self.0.clone()];
            }
            let mut out: Vec<T> = Expr(self.0.clone()).collect(n - 1);
            out.push(self.0.clone());
            out
        }
    }
}

/// The binding written by hand, the workaround callers used: it is kept as written, not doubled.
#[decycle(structural)]
pub mod hand_written {
    use super::Leaf;
    #[decycle]
    use super::Tr;
    use ::core::marker::PhantomData;

    pub struct Expr<S>(pub PhantomData<S>);
    pub struct Stmt<S>(pub PhantomData<S>);

    impl<A, S> Tr<A> for Expr<S>
    where
        Leaf: crate::Tr<A>,
        Stmt<S>: Tr<A, Error = <Leaf as crate::Tr<A>>::Error>,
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
            <Expr<S> as Tr<A>>::run(a, depth - 1)?;
            Ok(Stmt(PhantomData))
        }
    }
}

#[test]
fn a_member_error_converts_with_question_mark() {
    assert!(<issue::Expr<()> as Tr<u8>>::run(&b'x', 3).is_ok());
    assert!(<issue::Stmt<()> as Tr<char>>::run(&'x', 4).is_ok());
    assert!(<issue::Expr<()> as Tr<u8>>::run(&b'x', 200).is_ok());
}

#[test]
fn a_member_associated_type_maps_through_renamed_parameters() {
    use renamed::{Collect, Expr, Stmt};
    assert_eq!(<Expr<u8> as Collect<()>>::collect(&Expr(7), 0), vec![7]);
    assert_eq!(<Expr<u8> as Collect<()>>::collect(&Expr(7), 3), vec![7; 4]);
    assert_eq!(
        <Stmt<char> as Collect<u8>>::collect(&Stmt('x'), 200).len(),
        201
    );
}

#[test]
fn a_hand_written_binding_still_compiles() {
    assert!(<hand_written::Expr<()> as Tr<u8>>::run(&b'x', 3).is_ok());
    assert!(<hand_written::Stmt<()> as Tr<char>>::run(&'x', 200).is_ok());
}
