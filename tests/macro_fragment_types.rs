//! A type that reaches a `#[decycle]` module through a `macro_rules!` fragment (`$t:ty`) is read as
//! the same tokens written out.
//!
//! Such a fragment arrives as an invisible group around the type. The engines read the group as a
//! type with no head: the ranked engine took `Pair<Item, Sep>: Tr<A>` for a wrapper the module does
//! not implement, so the parts outside the cycle got no premise (`E0277`), and a member inside a
//! wrapper whose impl needs nothing of it was bounded anyway (`E0277` on a missing `Clone`). The
//! structural engine dropped such a bound on a member, which the body needed to infer a call
//! (`E0282`). An impl whose self type was a fragment was not taken over at all (`E0275`).
//!
//! Each ranked scenario runs past the floor (40 levels), at the default `recurse_level` and at 1, on
//! a thread of its own.

#![allow(dead_code)]

/// Not `Clone`.
pub struct Bare;

pub mod other {
    pub struct Sep;
    pub struct Pair<T, P>(pub T, pub P);
}

/// Run `f` on a thread of its own, whose re-entry registry is empty.
fn fresh(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(f).join().unwrap();
}

// Issue 12's shapes, with the bound's type, or a part of it, as a fragment. The wrapper's impl needs
// nothing of `Term`, so `Expr` must not take `Term`'s `T: Clone`.
macro_rules! needs_nothing {
    ($name:ident [$($args:tt)*] $w:ty, $value:expr) => {
        #[decycle::decycle($($args)*)]
        pub mod $name {
            #[decycle]
            pub trait Size<T> { fn size(&self, t: &T, n: u32) -> u32; }
            pub struct Term;
            pub struct Expr;
            pub struct Tag<X>(pub Option<X>);
            impl<T, X, Y> Size<T> for (X, Y) {
                fn size(&self, _t: &T, _n: u32) -> u32 { 0 }
            }
            impl<T, X> Size<T> for Tag<X> {
                fn size(&self, _t: &T, _n: u32) -> u32 { 0 }
            }
            impl<T> Size<T> for Expr where $w: Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 { $value.size(t, n) + 1 }
            }
            impl<T> Size<T> for Term where Expr: Size<T>, T: Clone {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(&t.clone(), n - 1) + 1 }
                }
            }
        }
    };
}
// The member inside the tuple as a fragment of its own.
macro_rules! part {
    ($name:ident [$($args:tt)*] $t:ty) => {
        needs_nothing!($name [$($args)*] ($t, u8), (Term, 0u8));
    };
}
needs_nothing!(tuple_ranked[] (Term, u8), (Term, 0u8));
needs_nothing!(tuple_ranked_l1[recurse_level = 1](Term, u8), (Term, 0u8));
needs_nothing!(tuple_structural[structural](Term, u8), (Term, 0u8));
needs_nothing!(tag_ranked[] Tag<Term>, Tag::<Term>(None));
needs_nothing!(tag_ranked_l1[recurse_level = 1] Tag<Term>, Tag::<Term>(None));
needs_nothing!(tag_structural[structural] Tag<Term>, Tag::<Term>(None));
part!(part_ranked[] Term);
part!(part_ranked_l1[recurse_level = 1] Term);
part!(part_structural[structural] Term);

#[test]
fn a_wrapper_whose_impl_needs_nothing_passes_on_nothing() {
    macro_rules! check {
        ($($m:ident),*) => {$(
            fresh(|| {
                use $m::*;
                assert_eq!(Expr.size(&Bare, 5), 1);
                assert_eq!(Term.size(&0u8, 40), 2);
            });
        )*};
    }
    check!(tuple_ranked, tuple_ranked_l1, tuple_structural);
    check!(tag_ranked, tag_ranked_l1, tag_structural);
    check!(part_ranked, part_ranked_l1, part_structural);
}

// PR #19's shapes: a named wrapper the module implements, whose part outside the cycle (`Sep`) gets
// the premise `Sep: Tr<A>`, alone, inside a tuple, with a tuple inside it, and as a fragment inside
// the bound's type.
macro_rules! named {
    ($name:ident [$($args:tt)*] $ty:ty, $value:expr, $expect:expr) => {
        #[decycle::decycle($($args)*)]
        pub mod $name {
            use crate::other::{Pair, Sep};
            #[decycle]
            pub trait Tr<A> { fn run(&self, a: &A, depth: u32) -> u32; }
            pub struct List;
            pub struct Item;
            impl<A> Tr<A> for Item where List: Tr<A> {
                fn run(&self, a: &A, depth: u32) -> u32 {
                    if depth == 0 { 0 } else { List.run(a, depth - 1) + 1 }
                }
            }
            impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P> {
                fn run(&self, a: &A, depth: u32) -> u32 { self.0.run(a, depth) + self.1.run(a, 0) }
            }
            impl<A, X: Tr<A>, Y> Tr<A> for (X, Y) {
                fn run(&self, a: &A, depth: u32) -> u32 { self.0.run(a, depth) }
            }
            impl<A> Tr<A> for List where $ty: Tr<A> {
                fn run(&self, a: &A, depth: u32) -> u32 { $value.run(a, depth) }
            }
        }
        impl $name::Tr<u8> for other::Sep { fn run(&self, _: &u8, _: u32) -> u32 { 100 } }
        #[test]
        fn $name() {
            use $name::Tr as _;
            fresh(|| assert_eq!($name::List.run(&0u8, 40), $expect));
            fresh(|| assert_eq!($name::Item.run(&0u8, 41), $expect + 1));
        }
    };
}
macro_rules! named_inside {
    ($name:ident [$($args:tt)*] $p:ty) => {
        named!($name [$($args)*] ($p, u8), (Pair(Item, Sep), 0u8), 100 * 41 + 40);
    };
}
named!(pair_ranked[] Pair<Item, Sep>, Pair(Item, Sep), 100 * 41 + 40);
named!(pair_ranked_l1[recurse_level = 1] Pair<Item, Sep>, Pair(Item, Sep), 100 * 41 + 40);
named!(pair_in_tuple_ranked[] (Pair<Item, Sep>, u8), (Pair(Item, Sep), 0u8), 100 * 41 + 40);
named!(
    pair_in_tuple_ranked_l1[recurse_level = 1] (Pair<Item, Sep>, u8),
    (Pair(Item, Sep), 0u8),
    100 * 41 + 40
);
named!(tuple_in_pair_ranked[] Pair<(Item, Sep), Sep>, Pair((Item, Sep), Sep), 100 * 41 + 40);
named!(
    tuple_in_pair_ranked_l1[recurse_level = 1] Pair<(Item, Sep), Sep>,
    Pair((Item, Sep), Sep),
    100 * 41 + 40
);
named_inside!(pair_fragment_in_tuple_ranked[] Pair<Item, Sep>);
named_inside!(pair_fragment_in_tuple_ranked_l1[recurse_level = 1] Pair<Item, Sep>);

// A member's bound, and an impl's self type, as fragments. The method's `A` is pinned only by the
// bound, so the body needs it as a bound on the member.
macro_rules! member {
    ($name:ident [$($args:tt)*] $e:ty, $s:ty) => {
        #[decycle::decycle($($args)*)]
        pub mod $name {
            use ::core::marker::PhantomData;
            #[decycle]
            pub trait Tr<A> { fn run(&self, n: u32) -> u32; }
            pub struct Expr<S>(pub PhantomData<S>);
            pub struct Stmt<S>(pub PhantomData<S>);
            impl<A, S> Tr<A> for $e where $s: Tr<A> {
                fn run(&self, n: u32) -> u32 {
                    if n == 0 { 0 } else { Stmt::<S>(PhantomData).run(n - 1) + 1 }
                }
            }
            impl<A, S> Tr<A> for $s where $e: Tr<A> {
                fn run(&self, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr::<S>(PhantomData).run(n - 1) + 1 }
                }
            }
        }
    };
}
member!(member_ranked[] Expr<S>, Stmt<S>);
member!(member_ranked_l1[recurse_level = 1] Expr<S>, Stmt<S>);
member!(member_structural[structural] Expr<S>, Stmt<S>);

#[test]
fn a_member_bound_and_a_self_type_read_as_written_out() {
    macro_rules! check {
        ($($m:ident),*) => {$(
            fresh(|| {
                let expr = $m::Expr::<()>(Default::default());
                assert_eq!(<$m::Expr<()> as $m::Tr<u8>>::run(&expr, 40), 40);
            });
        )*};
    }
    check!(member_ranked, member_ranked_l1, member_structural);
}

// ---- a `dyn A + B` fragment behind `&` --------------------------------------------------------

pub trait Leafy {
    fn leafy(&self) -> u32;
}

impl Leafy for &'static (dyn Fn(u8) -> u8 + Send + Sync) {
    fn leafy(&self) -> u32 {
        (self)(1) as u32
    }
}

#[decycle::decycle]
pub trait Pick<F> {
    fn pick(&self, f: &F, d: u32) -> u32;
}

// `$t = dyn Fn(u8) -> u8 + Send + Sync` behind `&'static`, in a premise, in the trait's arguments
// and in a signature. The engines emit the impl again, where rustc did not read the fragment's
// invisible group as delimiting the `+` (`ambiguous `+` in a type`). It is emitted as
// `&'static (dyn ..)`.
macro_rules! dyn_behind_ref {
    ($name:ident [$($args:tt)*] $t:ty) => {
        #[decycle::decycle($($args)*)]
        pub mod $name {
            #[decycle]
            use super::Pick;
            use super::Leafy;
            pub struct A;
            pub struct B;
            impl Pick<&'static $t> for A
            where
                B: Pick<&'static $t>,
                &'static $t: Leafy,
            {
                fn pick(&self, f: &&'static $t, d: u32) -> u32 {
                    if d == 0 { f.leafy() } else { B.pick(f, d - 1) }
                }
            }
            impl Pick<&'static $t> for B
            where
                A: Pick<&'static $t>,
            {
                fn pick(&self, f: &&'static $t, d: u32) -> u32 {
                    let g: &'static $t = *f;
                    if d == 0 { 0 } else { A.pick(&g, d - 1) }
                }
            }
        }
    };
}
dyn_behind_ref!(dyn_ref_ranked [] dyn Fn(u8) -> u8 + Send + Sync);
dyn_behind_ref!(dyn_ref_ranked_l1 [recurse_level = 1] dyn Fn(u8) -> u8 + Send + Sync);
dyn_behind_ref!(dyn_ref_structural [structural] dyn Fn(u8) -> u8 + Send + Sync);

#[test]
fn a_dyn_fragment_behind_a_reference_keeps_its_bounds_together() {
    static F: fn(u8) -> u8 = |x| x + 10;
    fn f() -> &'static (dyn Fn(u8) -> u8 + Send + Sync) {
        &F
    }
    use Pick as _;
    fresh(|| assert_eq!(dyn_ref_ranked::A.pick(&f(), 40), 11));
    fresh(|| assert_eq!(dyn_ref_ranked_l1::A.pick(&f(), 40), 11));
    assert_eq!(dyn_ref_structural::A.pick(&f(), 40), 11);
}
