//! An atom-span tie, `A: Spanned<Span = Self::Sp>`, in a method bound.
//!
//! A wrapper macro's `#[recurse]`-style attribute exposes the span type through a `Self`
//! projection in a method where-clause. The free re-entry fn has no `Self`, so `Self` must be
//! substituted in the where-clause copied onto it, projections included (else E0411). Here a
//! trait has an associated type `Sp` and a method generic `At: Spanned<Span = Self::Sp>`, in a
//! two-trait cycle. It must compile and run past `recurse_level`.
//!
//! `Spanned` is a plain trait, not `#[decycle]`. It stays an unranked leaf bound, so its `Span =`
//! equality is never rewritten (which would give an E0271 rank mismatch).

#![allow(dead_code)]

use decycle::decycle;

/// A small stand-in for a `Spanned` leaf trait.
pub trait Spanned {
    type Span;
    fn span(&self) -> Self::Span;
}

/// Two (atom, span) pairs used past the floor. The re-entry key holds `Self` and the trait and
/// method type args, not the where-clause-only `Sp`, and still keeps them apart.
pub struct Sp1(pub u32);
pub struct Sp2(pub u64);
pub struct Atom1;
pub struct Atom2;
impl Spanned for Atom1 {
    type Span = Sp1;
    fn span(&self) -> Sp1 {
        Sp1(1)
    }
}
impl Spanned for Atom2 {
    type Span = Sp2;
    fn span(&self) -> Sp2 {
        Sp2(2)
    }
}

#[decycle(recurse_level = 2)]
mod span_tying_m {
    // `m` is never on the recursive path, but re-entry items are built for every method, so
    // this already checks the defect at compile time.
    #[decycle]
    pub trait Pr {
        type Sp;
        fn m<At>(&self, a: At, n: usize) -> usize
        where
            At: crate::Spanned<Span = Self::Sp>;
        fn step(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }
    pub struct Node;
    pub struct Other;
    impl Pr for Node
    where
        Other: Cb,
    {
        type Sp = crate::Sp1;
        fn m<At>(&self, a: At, n: usize) -> usize
        where
            At: crate::Spanned<Span = Self::Sp>,
        {
            // Uses the atom's span, so the bound is really needed.
            let _sp: crate::Sp1 = a.span();
            n
        }
        fn step(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                Other.cb(n - 1) + 1
            }
        }
    }
    impl Cb for Other
    where
        Node: Pr,
    {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                Node.step(n - 1) + 1
            }
        }
    }
}

// A second cycle with a different `Sp` (`Sp2`), so both (atom, span) pairs exist in one binary.
#[decycle(recurse_level = 2)]
mod span_tying_m2 {
    #[decycle]
    pub trait Pr {
        type Sp;
        fn m<At>(&self, a: At, n: usize) -> usize
        where
            At: crate::Spanned<Span = Self::Sp>;
        fn step(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }
    pub struct Node;
    pub struct Other;
    impl Pr for Node
    where
        Other: Cb,
    {
        type Sp = crate::Sp2;
        fn m<At>(&self, a: At, n: usize) -> usize
        where
            At: crate::Spanned<Span = Self::Sp>,
        {
            let _sp: crate::Sp2 = a.span();
            n
        }
        fn step(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                Other.cb(n - 1) + 1
            }
        }
    }
    impl Cb for Other
    where
        Node: Pr,
    {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                Node.step(n - 1) + 1
            }
        }
    }
}

#[test]
fn span_tying_reentry_compiles_and_runs_unbounded() {
    use span_tying_m::Pr;
    // Well past the `recurse_level = 2` floor.
    assert_eq!(span_tying_m::Node.step(2000), 2000);
    // `m` called from outside, at a concrete `Self`, so `Self::Sp` is `Sp1`.
    assert_eq!(span_tying_m::Node.m(Atom1, 5), 5);
}

#[test]
fn span_tying_reentry_second_instantiation_is_isolated() {
    use span_tying_m2::Pr;
    assert_eq!(span_tying_m2::Node.step(2000), 2000);
    assert_eq!(span_tying_m2::Node.m(Atom2, 7), 7);
}
