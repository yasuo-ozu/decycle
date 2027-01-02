//! A cyclic bound on a wrapper whose impl in the module demands a member under another trait of
//! the cycle: `(Term, Leaf): Size<T>` with `impl<T, X: Other<T>, Y> Size<T> for (X, Y)`, and
//! `(Term, Other)` in the cycle. The bound names no member under `Size`, so the structural engine
//! kept it as a premise. Shared with `Term`, it made `Term`'s impl demand itself, and a use
//! overflowed (E0275). Now the bound is replaced with what the wrapper's impl demands
//! (`Term: Other<T>`), as for a wrapper of the member's own trait.
//!
//! Each scenario recurses `DEPTH` levels. Where the ranked engine handles it too, it runs under
//! both.

#![allow(dead_code)]

/// How deep the tests drive each cycle. Miri is about 100x slower, and the layout cast it checks
/// is the same at any depth.
#[cfg(not(miri))]
const DEPTH: u32 = 1000;
#[cfg(miri)]
const DEPTH: u32 = 20;

/// A type argument with no impls.
pub struct Bare;

/// A type argument that is `Clone`.
#[derive(Clone)]
pub struct Cl;

// The pair's impl asks `X: Other<T>` and nothing of `Y`.
#[decycle::decycle(structural)]
pub mod pair {
    #[decycle]
    pub trait Size<T> {
        fn size(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other<T> {
        fn other(&self, t: &T, n: u32) -> u32;
    }
    pub struct Term;
    pub struct Leaf;
    pub struct Expr;
    impl<T, X: Other<T>, Y> Size<T> for (X, Y) {
        fn size(&self, t: &T, n: u32) -> u32 {
            self.0.other(t, n)
        }
    }
    impl<T> Size<T> for Expr
    where
        (Term, Leaf): Size<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                (Term, Leaf).size(t, n - 1) + 1
            }
        }
    }
    impl<T> Other<T> for Term
    where
        Expr: Size<T>,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(t, n - 1) + 1
            }
        }
    }
    // Outside the cycle: nothing asks `Leaf: Other<T>`.
    impl<T> Other<T> for Leaf
    where
        Expr: Size<T>,
        T: Clone,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(&t.clone(), n - 1) + 1
            }
        }
    }
}

#[test]
fn a_pair_that_demands_a_member_through_another_trait() {
    use pair::*;
    assert_eq!(Expr.size(&Bare, DEPTH), DEPTH);
    assert_eq!(Term.other(&Bare, DEPTH), DEPTH);
    assert_eq!(Leaf.other(&0u8, DEPTH), DEPTH);
    assert_eq!((Term, Leaf).size(&Bare, DEPTH), DEPTH);
}

// Wrappers inside wrappers: `Tag<(Term, Leaf)>: Size<T>` demands `(Term, Leaf): Size<T>`, which
// demands `Term: Other<T>`. `(Tag<Leaf>, Term): Size<T>` demands `Tag<Leaf>: Other<T>`, which
// demands `Leaf: Other<T>`.
#[decycle::decycle(structural)]
pub mod nested {
    #[decycle]
    pub trait Size<T> {
        fn size(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other<T> {
        fn other(&self, t: &T, n: u32) -> u32;
    }
    pub struct Term;
    pub struct Leaf;
    pub struct Expr;
    pub struct Tag<X>(pub X);
    impl<T, X: Other<T>, Y> Size<T> for (X, Y) {
        fn size(&self, t: &T, n: u32) -> u32 {
            self.0.other(t, n)
        }
    }
    impl<T, X: Size<T>> Size<T> for Tag<X> {
        fn size(&self, t: &T, n: u32) -> u32 {
            self.0.size(t, n)
        }
    }
    impl<T, X: Other<T>> Other<T> for Tag<X> {
        fn other(&self, t: &T, n: u32) -> u32 {
            self.0.other(t, n)
        }
    }
    impl<T> Size<T> for Expr
    where
        Tag<(Term, Leaf)>: Size<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Tag((Term, Leaf)).size(t, n - 1) + 1
            }
        }
    }
    impl<T> Other<T> for Term
    where
        (Tag<Leaf>, Term): Size<T>,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                (Tag(Leaf), Term).size(t, n - 1) + 1
            }
        }
    }
    impl<T> Other<T> for Leaf
    where
        Expr: Size<T>,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(t, n - 1) + 1
            }
        }
    }
}

#[test]
fn nested_wrappers_that_demand_members_through_another_trait() {
    use nested::*;
    assert_eq!(Expr.size(&Bare, DEPTH), DEPTH);
    assert_eq!(Term.other(&Bare, DEPTH), DEPTH);
    assert_eq!(Leaf.other(&Bare, DEPTH), DEPTH);
    assert_eq!(Tag((Term, Leaf)).size(&Bare, DEPTH), DEPTH);
}

// Through a third trait: the pair asks `X: Third<T>`, and `Tag`'s impl of `Third` asks
// `X: Other<T>`. No member implements `Third`.
#[decycle::decycle(structural)]
pub mod third {
    #[decycle]
    pub trait Size<T> {
        fn size(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other<T> {
        fn other(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Third<T> {
        fn third(&self, t: &T, n: u32) -> u32;
    }
    pub struct Term;
    pub struct Leaf;
    pub struct Expr;
    pub struct Tag<X>(pub X);
    impl<T, X: Third<T>, Y> Size<T> for (X, Y) {
        fn size(&self, t: &T, n: u32) -> u32 {
            self.0.third(t, n)
        }
    }
    impl<T, X: Other<T>> Third<T> for Tag<X> {
        fn third(&self, t: &T, n: u32) -> u32 {
            self.0.other(t, n)
        }
    }
    impl<T> Size<T> for Expr
    where
        (Tag<Term>, Leaf): Size<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                (Tag(Term), Leaf).size(t, n - 1) + 1
            }
        }
    }
    impl<T> Other<T> for Term
    where
        Expr: Size<T>,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(t, n - 1) + 1
            }
        }
    }
}

#[test]
fn a_demand_through_a_third_trait() {
    use third::*;
    assert_eq!(Expr.size(&Bare, DEPTH), DEPTH);
    assert_eq!(Term.other(&Bare, DEPTH), DEPTH);
    assert_eq!(Tag(Term).third(&Bare, DEPTH), DEPTH);
}

// A cycle over three traits, entered through the pair.
#[decycle::decycle(structural)]
pub mod three {
    #[decycle]
    pub trait Size<T> {
        fn size(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other<T> {
        fn other(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Third<T> {
        fn third(&self, t: &T, n: u32) -> u32;
    }
    pub struct Term;
    pub struct Leaf;
    pub struct Expr;
    impl<T, X: Other<T>, Y> Size<T> for (X, Y) {
        fn size(&self, t: &T, n: u32) -> u32 {
            self.0.other(t, n)
        }
    }
    impl<T> Size<T> for Expr
    where
        (Term, Leaf): Size<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                (Term, Leaf).size(t, n - 1) + 1
            }
        }
    }
    impl<T> Other<T> for Term
    where
        Leaf: Third<T>,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Leaf.third(t, n - 1) + 1
            }
        }
    }
    impl<T> Third<T> for Leaf
    where
        Expr: Size<T>,
    {
        fn third(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(t, n - 1) + 1
            }
        }
    }
}

#[test]
fn a_cycle_over_three_traits_through_a_pair() {
    use three::*;
    assert_eq!(Expr.size(&Bare, DEPTH), DEPTH);
    assert_eq!(Term.other(&Bare, DEPTH), DEPTH);
    assert_eq!(Leaf.third(&Bare, DEPTH), DEPTH);
}

// The pair asks both parts for `Other<T>`, so `Leaf` is in the cycle, and its `T: Clone` is
// needed of `Expr` and `Term` too.
#[decycle::decycle(structural)]
pub mod both {
    #[decycle]
    pub trait Size<T> {
        fn size(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other<T> {
        fn other(&self, t: &T, n: u32) -> u32;
    }
    pub struct Term;
    pub struct Leaf;
    pub struct Expr;
    impl<T, X: Other<T>, Y: Other<T>> Size<T> for (X, Y) {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n % 2 == 0 {
                self.0.other(t, n)
            } else {
                self.1.other(t, n)
            }
        }
    }
    impl<T> Size<T> for Expr
    where
        (Term, Leaf): Size<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                (Term, Leaf).size(t, n - 1) + 1
            }
        }
    }
    impl<T> Other<T> for Term
    where
        Expr: Size<T>,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(t, n - 1) + 1
            }
        }
    }
    impl<T> Other<T> for Leaf
    where
        Expr: Size<T>,
        T: Clone,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(&t.clone(), n - 1) + 1
            }
        }
    }
}

#[test]
fn both_parts_in_the_cycle_share_their_premises() {
    use both::*;
    fn size_of<T, E: Size<T>>(e: &E, t: &T) -> u32 {
        e.size(t, DEPTH)
    }
    assert_eq!(size_of(&Expr, &Cl), DEPTH);
    assert_eq!(Term.other(&0u8, DEPTH), DEPTH);
    assert_eq!(Leaf.other(&Cl, DEPTH), DEPTH);
}

pub mod other {
    pub struct Sep;
}

// A part outside the cycle: the pair also asks `Y: Size<T>`, and `Sep` implements `Size<u8>`
// only, in the module. `Sep: Size<T>` stays a premise of `Expr`, and `Term` gets it too.
#[decycle::decycle(structural)]
pub mod premise {
    use crate::other::Sep;
    #[decycle]
    pub trait Size<T> {
        fn size(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other<T> {
        fn other(&self, t: &T, n: u32) -> u32;
    }
    pub struct Term;
    pub struct Expr;
    impl Size<u8> for Sep {
        fn size(&self, _: &u8, _: u32) -> u32 {
            100
        }
    }
    impl<T, X: Other<T>, Y: Size<T>> Size<T> for (X, Y) {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                self.1.size(t, n)
            } else {
                self.0.other(t, n)
            }
        }
    }
    impl<T> Size<T> for Expr
    where
        (Term, Sep): Size<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                (Term, Sep).size(t, n - 1) + 1
            }
        }
    }
    impl<T> Other<T> for Term
    where
        Expr: Size<T>,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(t, n - 1) + 1
            }
        }
    }
}

#[test]
fn a_part_outside_the_cycle_stays_a_premise() {
    use premise::*;
    // An even depth ends at `Expr`. An odd one ends at the pair, whose `Sep` gives 100.
    assert_eq!(Expr.size(&0u8, DEPTH), DEPTH);
    assert_eq!(Expr.size(&0u8, DEPTH + 1), DEPTH + 101);
    assert_eq!(Term.other(&0u8, DEPTH), DEPTH + 100);
}

// Generic members: `(Term<S>, Leaf): Size<T>`.
#[decycle::decycle(structural)]
pub mod generic {
    #[decycle]
    pub trait Size<T> {
        fn size(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other<T> {
        fn other(&self, t: &T, n: u32) -> u32;
    }
    pub struct Term<S>(pub S);
    pub struct Leaf;
    pub struct Expr<S>(pub S);
    impl<T, X: Other<T>, Y> Size<T> for (X, Y) {
        fn size(&self, t: &T, n: u32) -> u32 {
            self.0.other(t, n)
        }
    }
    impl<T, S: Copy> Size<T> for Expr<S>
    where
        (Term<S>, Leaf): Size<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                (Term(self.0), Leaf).size(t, n - 1) + 1
            }
        }
    }
    impl<T, S: Copy> Other<T> for Term<S>
    where
        Expr<S>: Size<T>,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr(self.0).size(t, n - 1) + 1
            }
        }
    }
}

#[test]
fn generic_members_behind_a_pair() {
    use generic::*;
    assert_eq!(Expr(7u8).size(&Bare, DEPTH), DEPTH);
    assert_eq!(Term('c').other(&Bare, DEPTH), DEPTH);
}

// The pair's demand states the other trait's associated type (`X: Other<T, Out = u32>`).
#[decycle::decycle(structural)]
pub mod assoc {
    #[decycle]
    pub trait Size<T> {
        fn size(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other<T> {
        type Out;
        fn other(&self, t: &T, n: u32) -> Self::Out;
    }
    pub struct Term;
    pub struct Leaf;
    pub struct Expr;
    impl<T, X: Other<T, Out = u32>, Y> Size<T> for (X, Y) {
        fn size(&self, t: &T, n: u32) -> u32 {
            self.0.other(t, n)
        }
    }
    impl<T> Size<T> for Expr
    where
        (Term, Leaf): Size<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                (Term, Leaf).size(t, n - 1) + 1
            }
        }
    }
    impl<T> Other<T> for Term
    where
        Expr: Size<T>,
    {
        type Out = u32;
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(t, n - 1) + 1
            }
        }
    }
}

#[test]
fn a_demand_that_states_an_associated_type() {
    use assoc::*;
    assert_eq!(Expr.size(&Bare, DEPTH), DEPTH);
    assert_eq!(Term.other(&Bare, DEPTH), DEPTH);
}

// Through a blanket impl: `Term: Third<T>` is met by `impl<T, X: Other<T>> Third<T> for X`. The
// ranked engine handles this one too.
macro_rules! blanket {
    ($name:ident $(, $engine:ident)?) => {
        #[decycle::decycle($($engine)?)]
        pub mod $name {
            #[decycle]
            pub trait Size<T> {
                fn size(&self, t: &T, n: u32) -> u32;
            }
            #[decycle]
            pub trait Other<T> {
                fn other(&self, t: &T, n: u32) -> u32;
            }
            #[decycle]
            pub trait Third<T> {
                fn third(&self, t: &T, n: u32) -> u32;
            }
            pub struct Term;
            pub struct Expr;
            impl<T, X: Other<T>> Third<T> for X {
                fn third(&self, t: &T, n: u32) -> u32 {
                    self.other(t, n)
                }
            }
            impl<T> Size<T> for Expr
            where
                Term: Third<T>,
            {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        Term.third(t, n - 1) + 1
                    }
                }
            }
            impl<T> Other<T> for Term
            where
                Expr: Size<T>,
            {
                fn other(&self, t: &T, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        Expr.size(t, n - 1) + 1
                    }
                }
            }
        }
    };
}
blanket!(blanket_ranked);
blanket!(blanket_structural, structural);

#[test]
fn a_demand_through_a_blanket_impl() {
    macro_rules! check {
        ($m:ident) => {{
            use $m::*;
            assert_eq!(Expr.size(&Bare, DEPTH), DEPTH);
            assert_eq!(Term.other(&Bare, DEPTH), DEPTH);
            assert_eq!(Term.third(&Bare, DEPTH), DEPTH);
        }};
    }
    check!(blanket_ranked);
    check!(blanket_structural);
}

// No cycle through the pair: `Term: Other<T>` needs only `T: Clone`, so `(Term, Leaf): Size<T>`
// stays a premise of `Expr`, which is in a cycle with `Stmt`.
#[decycle::decycle(structural)]
pub mod control {
    #[decycle]
    pub trait Size<T> {
        fn size(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other<T> {
        fn other(&self, t: &T, n: u32) -> u32;
    }
    pub struct Term;
    pub struct Leaf;
    pub struct Expr;
    pub struct Stmt;
    impl<T, X: Other<T>, Y> Size<T> for (X, Y) {
        fn size(&self, t: &T, n: u32) -> u32 {
            self.0.other(t, n)
        }
    }
    impl<T> Size<T> for Expr
    where
        (Term, Leaf): Size<T>,
        Stmt: Size<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                (Term, Leaf).size(t, 0)
            } else {
                Stmt.size(t, n - 1) + 1
            }
        }
    }
    impl<T> Size<T> for Stmt
    where
        Expr: Size<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(t, n - 1) + 1
            }
        }
    }
    impl<T: Clone> Other<T> for Term {
        fn other(&self, t: &T, n: u32) -> u32 {
            let _copy = t.clone();
            n + 7
        }
    }
}

#[test]
fn a_demand_through_another_trait_that_does_not_lead_back() {
    use control::*;
    // An even depth ends at `Expr`, whose pair gives 7.
    assert_eq!(Expr.size(&Cl, DEPTH), DEPTH + 7);
    assert_eq!(Stmt.size(&0u8, DEPTH + 1), DEPTH + 8);
}

// The pair's demand is on `Box<Term>`, whose impl is outside the module. `(Box<Term>, Leaf): Size`
// becomes `Box<Term>: Other`, which is dropped like any bound on a wrapper around a member, with
// the check `for<E: Other> Box<E>: Other`.
#[decycle::decycle(structural)]
pub mod boxed {
    #[decycle]
    pub trait Size {
        fn size(&self, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other {
        fn other(&self, n: u32) -> u32;
    }
    pub struct Term;
    pub struct Leaf;
    pub struct Expr;
    impl<X: Other, Y> Size for (X, Y) {
        fn size(&self, n: u32) -> u32 {
            self.0.other(n)
        }
    }
    impl Size for Expr
    where
        (Box<Term>, Leaf): Size,
    {
        fn size(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                (Box::new(Term), Leaf).size(n - 1) + 1
            }
        }
    }
    impl Other for Term
    where
        Expr: Size,
    {
        fn other(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(n - 1) + 1
            }
        }
    }
}

impl<X: boxed::Other> boxed::Other for Box<X> {
    fn other(&self, n: u32) -> u32 {
        (**self).other(n)
    }
}

// The same with a type parameter, which the check skips.
#[decycle::decycle(structural)]
pub mod boxed_generic {
    #[decycle]
    pub trait Size<T> {
        fn size(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other<T> {
        fn other(&self, t: &T, n: u32) -> u32;
    }
    pub struct Term;
    pub struct Leaf;
    pub struct Expr;
    impl<T, X: Other<T>, Y> Size<T> for (X, Y) {
        fn size(&self, t: &T, n: u32) -> u32 {
            self.0.other(t, n)
        }
    }
    impl<T> Size<T> for Expr
    where
        (Box<Term>, Leaf): Size<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                (Box::new(Term), Leaf).size(t, n - 1) + 1
            }
        }
    }
    impl<T> Other<T> for Term
    where
        Expr: Size<T>,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(t, n - 1) + 1
            }
        }
    }
}

impl<T, X: boxed_generic::Other<T>> boxed_generic::Other<T> for Box<X> {
    fn other(&self, t: &T, n: u32) -> u32 {
        (**self).other(t, n)
    }
}

#[test]
fn a_demand_on_a_box_around_a_member() {
    {
        use boxed::*;
        assert_eq!(Expr.size(DEPTH), DEPTH);
        assert_eq!(Term.other(DEPTH), DEPTH);
    }
    {
        use boxed_generic::*;
        assert_eq!(Expr.size(&Bare, DEPTH), DEPTH);
        assert_eq!(Term.other(&Bare, DEPTH), DEPTH);
    }
}

// A pair implemented outside the module is not read, so the engine cannot see that it demands
// `Term: Other<T>`. Writing that bound instead of the pair's works.
#[decycle::decycle(structural)]
pub mod outside {
    #[decycle]
    pub trait Size<T> {
        fn size(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other<T> {
        fn other(&self, t: &T, n: u32) -> u32;
    }
    pub struct Term;
    pub struct Leaf;
    pub struct Expr;
    impl<T> Size<T> for Expr
    where
        Term: Other<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                (Term, Leaf).size(t, n - 1) + 1
            }
        }
    }
    impl<T> Other<T> for Term
    where
        Expr: Size<T>,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(t, n - 1) + 1
            }
        }
    }
}

impl<T, X: outside::Other<T>, Y> outside::Size<T> for (X, Y) {
    fn size(&self, t: &T, n: u32) -> u32 {
        self.0.other(t, n)
    }
}

#[test]
fn a_pair_outside_the_module_with_the_demand_written_by_hand() {
    use outside::*;
    assert_eq!(Expr.size(&Bare, DEPTH), DEPTH);
    assert_eq!(Term.other(&Bare, DEPTH), DEPTH);
}

// The pair asks `X: OtherAlias<T>`, a trait alias whose blanket impl asks `Other<T>`, or spells
// `Other` by path. The member's demand is left out, as for the pair's own trait, and the bound is
// still replaced: kept, it would be shared with `Term` and overflow there.
macro_rules! through {
    ($name:ident, $demand:path) => {
        #[decycle::decycle(structural)]
        pub mod $name {
            #[decycle]
            pub trait Size<T> {
                fn size(&self, t: &T, n: u32) -> u32;
            }
            #[decycle]
            pub trait Other<T> {
                fn other(&self, t: &T, n: u32) -> u32;
            }
            pub trait OtherAlias<T>: Other<T> {}
            impl<T, X: Other<T>> OtherAlias<T> for X {}
            pub struct Term;
            pub struct Leaf;
            pub struct Expr;
            impl<T, X: $demand, Y> Size<T> for (X, Y) {
                fn size(&self, t: &T, n: u32) -> u32 {
                    self.0.other(t, n)
                }
            }
            impl<T> Size<T> for Expr
            where
                (Term, Leaf): Size<T>,
            {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        (Term, Leaf).size(t, n - 1) + 1
                    }
                }
            }
            impl<T> Other<T> for Term
            where
                Expr: Size<T>,
            {
                fn other(&self, t: &T, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        Expr.size(t, n - 1) + 1
                    }
                }
            }
        }
    };
}
through!(alias, OtherAlias<T>);
through!(by_path, crate::by_path::Other<T>);

#[test]
fn a_demand_through_a_trait_alias_or_a_path() {
    {
        use alias::*;
        assert_eq!(Expr.size(&Bare, DEPTH), DEPTH);
        assert_eq!(Term.other(&Bare, DEPTH), DEPTH);
    }
    {
        use by_path::*;
        assert_eq!(Expr.size(&Bare, DEPTH), DEPTH);
        assert_eq!(Term.other(&Bare, DEPTH), DEPTH);
    }
}

// The pair also asks `Y: Size<T>`, and `Leaf`'s impl is outside the module and needs `Expr`. `Leaf`
// gets no premise: shared with `Term`, it would make `Term`'s impl need itself through `Leaf`'s.
pub mod leaf_back {
    pub struct Leaf;
}

impl<T> back::Size<T> for leaf_back::Leaf
where
    back::Expr: back::Size<T>,
{
    fn size(&self, t: &T, n: u32) -> u32 {
        100 + if n > 0 { back::Expr.size(t, n - 1) } else { 0 }
    }
}

#[decycle::decycle(structural)]
pub mod back {
    #[decycle]
    pub trait Size<T> {
        fn size(&self, t: &T, n: u32) -> u32;
    }
    #[decycle]
    pub trait Other<T> {
        fn other(&self, t: &T, n: u32) -> u32;
    }
    pub struct Term;
    pub struct Expr;
    impl<T, X: Other<T>, Y: Size<T>> Size<T> for (X, Y) {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                self.1.size(t, n)
            } else {
                self.0.other(t, n)
            }
        }
    }
    impl<T> Size<T> for Expr
    where
        (Term, crate::leaf_back::Leaf): Size<T>,
    {
        fn size(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                (Term, crate::leaf_back::Leaf).size(t, n - 1) + 1
            }
        }
    }
    impl<T> Other<T> for Term
    where
        Expr: Size<T>,
    {
        fn other(&self, t: &T, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Expr.size(t, n - 1) + 1
            }
        }
    }
}

#[test]
fn a_parts_impl_outside_the_module_that_needs_a_member() {
    use back::*;
    // An even depth ends at `Expr`. An odd one ends at the pair, whose `Leaf` gives 100.
    assert_eq!(Expr.size(&Bare, DEPTH), DEPTH);
    assert_eq!(Expr.size(&Bare, 1), 101);
    assert_eq!(Term.other(&0u8, DEPTH), DEPTH + 100);
}
