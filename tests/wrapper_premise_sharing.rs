//! A bound on a wrapper around a cycle member (`Tag<Term>: Size<T>`) passes on the member's
//! premises only when the wrapper's impl needs the member. When the module implements the
//! wrapper, the engines read that impl: `impl<T, X> Size<T> for Tag<X>` needs nothing of `X`, so
//! `Expr` must not gain `Term`'s `T: Clone`, and a caller may pass a `T` that is not `Clone`. A
//! wrapper whose impl is outside the module is taken to need every member inside it.
//!
//! Where a scenario runs under the ranked engine, it recurses past the floor (40 levels).

#![allow(dead_code)]

/// Not `Clone`.
pub struct Bare;

/// Run `f` on a thread of its own, whose re-entry registry is empty. A re-entry fn that an earlier
/// run on the thread registered stays registered, and would stand in for the one missing.
fn fresh(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(f).join().unwrap();
}

macro_rules! under {
    ($name:ident [$($args:tt)*] { $($items:tt)* }) => {
        #[decycle::decycle($($args)*)]
        pub mod $name {
            #[allow(unused_imports)]
            use super::*;
            $($items)*
        }
    };
}

// The module's `Tag` impl needs nothing of its argument, so `Expr` does not need `T: Clone`.
macro_rules! tag_needs_nothing {
    ($name:ident $(, $engine:ident)?) => {
        under! { $name [$($engine)?] {
            #[decycle]
            pub trait Size<T> { fn size(&self, t: &T, n: u32) -> u32; }
            pub struct Tag<X>(pub Option<X>);
            pub struct Term;
            pub struct Expr;
            impl<T, X> Size<T> for Tag<X> {
                fn size(&self, _t: &T, _n: u32) -> u32 { 0 }
            }
            impl<T> Size<T> for Expr where Tag<Term>: Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 { Tag::<Term>(None).size(t, n) + 1 }
            }
            impl<T> Size<T> for Term where Expr: Size<T>, T: Clone {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(&t.clone(), n - 1) + 1 }
                }
            }
        } }
    };
}
tag_needs_nothing!(tag_needs_nothing_ranked);
tag_needs_nothing!(tag_needs_nothing_structural, structural);

#[test]
fn a_wrapper_whose_impl_needs_nothing_passes_on_nothing() {
    {
        use tag_needs_nothing_ranked::*;
        assert_eq!(Expr.size(&Bare, 5), 1);
        assert_eq!(Term.size(&0u8, 5), 2);
    }
    {
        use tag_needs_nothing_structural::*;
        assert_eq!(Expr.size(&Bare, 5), 1);
        assert_eq!(Term.size(&0u8, 5), 2);
    }
}

// The same with a tuple, whose impl needs nothing of its elements. The ranked engine keeps the
// bound `(Term, u8): Size<T>` whole, with no edge to `Term` (`ranked::peel`).
macro_rules! tuple_needs_nothing {
    ($name:ident [$($args:tt)*]) => {
        under! { $name [$($args)*] {
            #[decycle]
            pub trait Size<T> { fn size(&self, t: &T, n: u32) -> u32; }
            pub struct Term;
            pub struct Expr;
            impl<T, X, Y> Size<T> for (X, Y) {
                fn size(&self, _t: &T, _n: u32) -> u32 { 0 }
            }
            impl<T> Size<T> for Expr where (Term, u8): Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 { (Term, 0u8).size(t, n) + 1 }
            }
            impl<T> Size<T> for Term where Expr: Size<T>, T: Clone {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(&t.clone(), n - 1) + 1 }
                }
            }
        } }
    };
}
tuple_needs_nothing!(tuple_needs_nothing_ranked []);
tuple_needs_nothing!(tuple_needs_nothing_ranked_l1[recurse_level = 1]);
tuple_needs_nothing!(tuple_needs_nothing_structural[structural]);

#[test]
fn a_tuple_whose_impl_needs_nothing_passes_on_nothing() {
    {
        use tuple_needs_nothing_ranked::*;
        assert_eq!(Expr.size(&Bare, 5), 1);
        assert_eq!(Term.size(&0u8, 5), 2);
    }
    {
        use tuple_needs_nothing_ranked_l1::*;
        assert_eq!(Expr.size(&Bare, 5), 1);
        assert_eq!(Term.size(&0u8, 5), 2);
    }
    {
        use tuple_needs_nothing_structural::*;
        assert_eq!(Expr.size(&Bare, 5), 1);
        assert_eq!(Term.size(&0u8, 5), 2);
    }
}

// A pair whose impl bounds its first element only. `Expr` reaches `Term` through it, and not
// `Leaf`, so it must not gain `Leaf`'s `T: Clone`. The chain recurses past the floor through the
// pair, whose re-entry fn and `Term`'s only `Expr`'s frame registers. The nested case reaches
// `Term` through a pair inside a pair, each kept whole or read through its impl.
macro_rules! pair_bounds_its_first {
    ($name:ident [$($args:tt)*] $pair:ty, $value:expr) => {
        under! { $name [$($args)*] {
            #[decycle]
            pub trait Size<T> { fn size(&self, t: &T, n: u32) -> u32; }
            pub struct Term;
            pub struct Leaf;
            pub struct Expr;
            impl<T, X: Size<T>, Y> Size<T> for (X, Y) {
                fn size(&self, t: &T, n: u32) -> u32 { self.0.size(t, n) }
            }
            impl<T> Size<T> for Expr where $pair: Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { $value.size(t, n - 1) + 1 }
                }
            }
            impl<T> Size<T> for Term where Expr: Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(t, n - 1) + 1 }
                }
            }
            impl<T> Size<T> for Leaf where Expr: Size<T>, T: Clone {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(&t.clone(), n - 1) + 1 }
                }
            }
        } }
    };
}
pair_bounds_its_first!(pair_ranked [] (Term, Leaf), (Term, Leaf));
pair_bounds_its_first!(pair_ranked_l1[recurse_level = 1](Term, Leaf), (Term, Leaf));
pair_bounds_its_first!(pair_structural[structural](Term, Leaf), (Term, Leaf));
pair_bounds_its_first!(nested_ranked [] ((Term, Leaf), u8), ((Term, Leaf), 0u8));
pair_bounds_its_first!(
    nested_ranked_l1[recurse_level = 1]((Term, Leaf), u8),
    ((Term, Leaf), 0u8)
);
pair_bounds_its_first!(
    nested_structural[structural]((Term, Leaf), u8),
    ((Term, Leaf), 0u8)
);

macro_rules! pair_deep {
    ($m:ident) => {
        fresh(|| assert_eq!($m::Expr.size(&Bare, 100), 100, "{}", stringify!($m)));
        fresh(|| assert_eq!($m::Term.size(&Bare, 100), 100, "{}", stringify!($m)));
        fresh(|| assert_eq!($m::Leaf.size(&0u8, 100), 100, "{}", stringify!($m)));
    };
}

#[test]
fn a_pair_whose_impl_bounds_one_member_passes_on_that_members_premises_only() {
    use pair_ranked::Size as _;
    use pair_ranked_l1::Size as _;
    use pair_structural::Size as _;
    pair_deep!(pair_ranked);
    pair_deep!(pair_ranked_l1);
    pair_deep!(pair_structural);
}

#[test]
fn a_nested_pair_whose_impl_bounds_one_member_passes_on_that_members_premises_only() {
    use nested_ranked::Size as _;
    use nested_ranked_l1::Size as _;
    use nested_structural::Size as _;
    pair_deep!(nested_ranked);
    pair_deep!(nested_ranked_l1);
    pair_deep!(nested_structural);
}

// The pair's impl demands its first element through another trait. `Expr` reaches `Term` under
// `Other`, not `Size`, and not `Leaf` at all. Ranked only: the structural engine overflows on this
// module (E0275).
macro_rules! pair_needs_another_trait {
    ($name:ident [$($args:tt)*]) => {
        under! { $name [$($args)*] {
            #[decycle]
            pub trait Size<T> { fn size(&self, t: &T, n: u32) -> u32; }
            #[decycle]
            pub trait Other<T> { fn other(&self, t: &T, n: u32) -> u32; }
            pub struct Term;
            pub struct Leaf;
            pub struct Expr;
            impl<T, X: Other<T>, Y> Size<T> for (X, Y) {
                fn size(&self, t: &T, n: u32) -> u32 { self.0.other(t, n) }
            }
            impl<T> Size<T> for Expr where (Term, Leaf): Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { (Term, Leaf).size(t, n - 1) + 1 }
                }
            }
            impl<T> Other<T> for Term where Expr: Size<T> {
                fn other(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(t, n - 1) + 1 }
                }
            }
            impl<T> Other<T> for Leaf where Expr: Size<T>, T: Clone {
                fn other(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(&t.clone(), n - 1) + 1 }
                }
            }
        } }
    };
}
pair_needs_another_trait!(another_trait_ranked []);
pair_needs_another_trait!(another_trait_ranked_l1[recurse_level = 1]);

#[test]
fn a_pair_whose_impl_needs_another_trait_of_a_member_reaches_it_under_that_trait() {
    use another_trait_ranked::{Other as _, Size as _};
    use another_trait_ranked_l1::{Other as _, Size as _};
    fresh(|| assert_eq!(another_trait_ranked::Expr.size(&Bare, 100), 100));
    fresh(|| assert_eq!(another_trait_ranked_l1::Expr.size(&Bare, 100), 100));
    fresh(|| assert_eq!(another_trait_ranked::Term.other(&Bare, 100), 100));
    fresh(|| assert_eq!(another_trait_ranked_l1::Leaf.other(&0u8, 100), 100));
}

// The pair's impl bounds a member itself (`where Term: Size<T>`), whatever its elements. That is
// an edge from `Expr` to `Term`, so `Expr` needs `Term`'s `T: Clone`.
macro_rules! pair_bounds_a_member_itself {
    ($name:ident [$($args:tt)*]) => {
        under! { $name [$($args)*] {
            #[decycle]
            pub trait Size<T> { fn size(&self, t: &T, n: u32) -> u32; }
            pub struct Term;
            pub struct Expr;
            impl<T, X, Y> Size<T> for (X, Y) where Term: Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 { Term.size(t, n) }
            }
            impl<T> Size<T> for Expr where (Term, u8): Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { (Term, 0u8).size(t, n - 1) + 1 }
                }
            }
            impl<T> Size<T> for Term where Expr: Size<T>, T: Clone {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(&t.clone(), n - 1) + 1 }
                }
            }
        } }
    };
}
pair_bounds_a_member_itself!(member_itself_ranked []);
pair_bounds_a_member_itself!(member_itself_ranked_l1[recurse_level = 1]);
pair_bounds_a_member_itself!(member_itself_structural[structural]);

#[test]
fn a_pair_whose_impl_bounds_a_member_itself_passes_on_its_premises() {
    use member_itself_ranked::Size as _;
    use member_itself_ranked_l1::Size as _;
    use member_itself_structural::Size as _;
    fresh(|| assert_eq!(member_itself_ranked::Expr.size(&0u8, 100), 100));
    fresh(|| assert_eq!(member_itself_ranked_l1::Expr.size(&0u8, 100), 100));
    fresh(|| assert_eq!(member_itself_structural::Expr.size(&0u8, 100), 100));
    fresh(|| assert_eq!(member_itself_ranked::Term.size(&0u8, 100), 100));
    fresh(|| assert_eq!(member_itself_ranked_l1::Term.size(&0u8, 100), 100));
}

// The module's `Keep` impl bounds its argument, so `Expr` reaches `Term` through it and needs
// `T: Clone`. Without that premise this module does not compile (`E0277`). The ranked engine
// follows `Keep`'s bound on `X` to `Term`, as the structural engine reads `Keep`'s impl.
macro_rules! keep_bounds_its_argument {
    ($name:ident [$($args:tt)*]) => {
        under! { $name [$($args)*] {
            #[decycle]
            pub trait Size<T> { fn size(&self, t: &T, n: u32) -> u32; }
            pub struct Keep<X>(pub X);
            pub struct Term;
            pub struct Expr;
            impl<T, X: Size<T>> Size<T> for Keep<X> {
                fn size(&self, t: &T, n: u32) -> u32 { self.0.size(t, n) }
            }
            impl<T> Size<T> for Expr where Keep<Term>: Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Keep(Term).size(t, n - 1) + 1 }
                }
            }
            impl<T> Size<T> for Term where Expr: Size<T>, T: Clone {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(&t.clone(), n - 1) + 1 }
                }
            }
        } }
    };
}
keep_bounds_its_argument!(keep_ranked[]);
keep_bounds_its_argument!(keep_ranked_l1[recurse_level = 1]);
keep_bounds_its_argument!(keep_structural[structural]);

#[test]
fn a_wrapper_whose_impl_bounds_its_argument_passes_on_the_premise() {
    use keep_ranked::Size as _;
    use keep_ranked_l1::Size as _;
    use keep_structural::Size as _;
    fresh(|| assert_eq!(keep_ranked::Expr.size(&0u8, 100), 100));
    fresh(|| assert_eq!(keep_ranked_l1::Expr.size(&0u8, 100), 100));
    fresh(|| assert_eq!(keep_ranked::Term.size(&0u8, 100), 100));
    fresh(|| assert_eq!(keep_ranked_l1::Term.size(&0u8, 100), 100));
    assert_eq!(keep_structural::Expr.size(&0u8, 100), 100);
    assert_eq!(keep_structural::Term.size(&0u8, 100), 100);
}

// The ranked engine follows a reached impl's parameter bounds in turn: through `Keep` twice, into
// a tuple whose impl bounds the member's element, and through another trait. Each `Term` names its
// parameter `U`, so the premise is mapped, not copied by name.
macro_rules! keep_followed {
    ($name:ident [$($args:tt)*] {$($ty:tt)*}, $value:expr) => {
        under! { $name [$($args)*] {
            #[decycle]
            pub trait Size<T> { fn size(&self, t: &T, n: u32) -> u32; }
            #[decycle]
            pub trait Other<T> { fn other(&self, t: &T, n: u32) -> u32; }
            pub struct Keep<X>(pub X);
            pub struct Via<X>(pub X);
            pub struct Term;
            pub struct Expr;
            impl<T, X: Size<T>> Size<T> for Keep<X> {
                fn size(&self, t: &T, n: u32) -> u32 { self.0.size(t, n) }
            }
            impl<T, X: Other<T>> Size<T> for Via<X> {
                fn size(&self, t: &T, n: u32) -> u32 { self.0.other(t, n) }
            }
            impl<T, X: Size<T>, Y> Size<T> for (X, Y) {
                fn size(&self, t: &T, n: u32) -> u32 { self.0.size(t, n) }
            }
            impl<T> Size<T> for Expr where $($ty)*: Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { $value.size(t, n - 1) + 1 }
                }
            }
            impl<U> Size<U> for Term where Expr: Size<U>, U: Clone {
                fn size(&self, t: &U, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(&t.clone(), n - 1) + 1 }
                }
            }
            impl<U> Other<U> for Term where Expr: Size<U>, U: Clone {
                fn other(&self, t: &U, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(&t.clone(), n - 1) + 1 }
                }
            }
        } }
        #[test]
        fn $name() {
            use $name::Size as _;
            fresh(|| assert_eq!($name::Expr.size(&0u8, 100), 100));
            fresh(|| assert_eq!($name::Term.size(&0u8, 100), 100));
        }
    };
}
keep_followed!(keep_keep_ranked[] { Keep<Keep<Term>> }, Keep(Keep(Term)));
keep_followed!(keep_keep_ranked_l1[recurse_level = 1] { Keep<Keep<Term>> }, Keep(Keep(Term)));
keep_followed!(keep_tuple_ranked[] { Keep<(Term, u8)> }, Keep((Term, 0u8)));
keep_followed!(keep_tuple_ranked_l1[recurse_level = 1] { Keep<(Term, u8)> }, Keep((Term, 0u8)));
keep_followed!(via_other_ranked[] { Via<Term> }, Via(Term));
keep_followed!(via_other_ranked_l1[recurse_level = 1] { Via<Term> }, Via(Term));

// `Keep` around a pair whose impl bounds its first element only: `Expr` reaches `Term` through
// both, and not `Leaf`, so it must not gain `Leaf`'s `T: Clone`.
macro_rules! keep_pair_first {
    ($name:ident [$($args:tt)*]) => {
        under! { $name [$($args)*] {
            #[decycle]
            pub trait Size<T> { fn size(&self, t: &T, n: u32) -> u32; }
            pub struct Keep<X>(pub X);
            pub struct Term;
            pub struct Leaf;
            pub struct Expr;
            impl<T, X: Size<T>> Size<T> for Keep<X> {
                fn size(&self, t: &T, n: u32) -> u32 { self.0.size(t, n) }
            }
            impl<T, X: Size<T>, Y> Size<T> for (X, Y) {
                fn size(&self, t: &T, n: u32) -> u32 { self.0.size(t, n) }
            }
            impl<T> Size<T> for Expr where Keep<(Term, Leaf)>: Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Keep((Term, Leaf)).size(t, n - 1) + 1 }
                }
            }
            impl<T> Size<T> for Term where Expr: Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(t, n - 1) + 1 }
                }
            }
            impl<T> Size<T> for Leaf where Expr: Size<T>, T: Clone {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(&t.clone(), n - 1) + 1 }
                }
            }
        } }
    };
}
keep_pair_first!(keep_pair_first_ranked[]);
keep_pair_first!(keep_pair_first_ranked_l1[recurse_level = 1]);

#[test]
fn a_wrapper_around_a_pair_passes_on_the_premises_of_the_member_the_pair_bounds_only() {
    use keep_pair_first_ranked::Size as _;
    use keep_pair_first_ranked_l1::Size as _;
    pair_deep!(keep_pair_first_ranked);
    pair_deep!(keep_pair_first_ranked_l1);
}

// The same with a tuple whose impl bounds the member's element only, under both engines.
macro_rules! tuple_bounds_its_member {
    ($name:ident $(, $engine:ident)?) => {
        under! { $name [$($engine)?] {
            #[decycle]
            pub trait Size<T> { fn size(&self, t: &T, n: u32) -> u32; }
            pub struct Term;
            pub struct Expr;
            impl<T, X: Size<T>, Y> Size<T> for (X, Y) {
                fn size(&self, t: &T, n: u32) -> u32 { self.0.size(t, n) }
            }
            impl<T> Size<T> for Expr where (Term, u8): Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { (Term, 0u8).size(t, n - 1) + 1 }
                }
            }
            impl<T> Size<T> for Term where Expr: Size<T>, T: Clone {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(&t.clone(), n - 1) + 1 }
                }
            }
        } }
    };
}
tuple_bounds_its_member!(tuple_bounds_its_member_ranked);
tuple_bounds_its_member!(tuple_bounds_its_member_structural, structural);

#[test]
fn a_tuple_whose_impl_bounds_the_member_passes_on_the_premise() {
    {
        use tuple_bounds_its_member_ranked::*;
        assert_eq!(Expr.size(&0u8, 100), 100);
        assert_eq!(Term.size(&0u8, 100), 100);
    }
    {
        use tuple_bounds_its_member_structural::*;
        assert_eq!(Expr.size(&0u8, 100), 100);
        assert_eq!(Term.size(&0u8, 100), 100);
    }
}

/// A wrapper whose impl is outside the module: taken to need its member.
pub struct Wrap1<X>(pub X);

// `Expr` reaches `Term` through `Wrap1`'s impl, which decycle does not see, and needs
// `T: Clone`. The body calls through the wrapper by the trait's path: in a ranked body the bare
// name of a `#[decycle]` trait reaches only the cycle members.
macro_rules! wrapper_outside {
    ($name:ident $(, $engine:ident)?) => {
        under! { $name [$($engine)?] {
            #[decycle]
            pub trait Size<T> { fn size(&self, t: &T, n: u32) -> u32; }
            pub struct Term;
            pub struct Expr;
            impl<T> Size<T> for Expr where crate::Wrap1<Term>: Size<T> {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        crate::$name::Size::size(&crate::Wrap1(Term), t, n - 1) + 1
                    }
                }
            }
            impl<T> Size<T> for Term where Expr: Size<T>, T: Clone {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 { 0 } else { Expr.size(&t.clone(), n - 1) + 1 }
                }
            }
        } }
        impl<T, X: $name::Size<T>> $name::Size<T> for Wrap1<X> {
            fn size(&self, t: &T, n: u32) -> u32 { self.0.size(t, n) }
        }
    };
}
wrapper_outside!(wrapper_outside_ranked);
wrapper_outside!(wrapper_outside_structural, structural);

#[test]
fn a_wrapper_whose_impl_is_outside_the_module_passes_on_the_premise() {
    {
        use wrapper_outside_ranked::*;
        assert_eq!(Expr.size(&0u8, 100), 100);
        assert_eq!(Term.size(&0u8, 100), 100);
    }
    {
        use wrapper_outside_structural::*;
        assert_eq!(Expr.size(&0u8, 100), 100);
        assert_eq!(Term.size(&0u8, 100), 100);
    }
}

// `(Leaf, B): Loop` is kept whole, and the pair's impl bounds only its first element, so the bound
// is no edge to `B`. But `A`'s body calls `B` itself, which needs `B: Loop`, as without decycle. So
// `B` is an edge all the same. Without it the ranked copy of that call could not tell its rank
// (`E0283`). Each way to call `B` plainly counts. The pair's impl still passes on nothing of `B`
// for a body that does not call it (`a_tuple_whose_impl_needs_nothing_passes_on_nothing`).
macro_rules! direct_call_beside_a_pair {
    ($name:ident [$($args:tt)*] |$n:ident| $($call:tt)*) => {
        under! { $name [$($args)*] {
            #[decycle]
            pub trait Loop { fn step(&self, n: u32) -> u32; }
            pub struct A;
            pub struct B;
            pub struct Leaf;
            impl Loop for Leaf { fn step(&self, _n: u32) -> u32 { 100 } }
            impl<X: Loop, Y> Loop for (X, Y) { fn step(&self, n: u32) -> u32 { self.0.step(n) } }
            impl Loop for A where (Leaf, B): Loop {
                fn step(&self, $n: u32) -> u32 {
                    if $n == 0 { (Leaf, B).step(0) } else { $($call)* + 1 }
                }
            }
            impl Loop for B where A: Loop {
                fn step(&self, n: u32) -> u32 { if n == 0 { 0 } else { A.step(n - 1) + 1 } }
            }
        } }
    };
}
direct_call_beside_a_pair!(direct_method [] |n| B.step(n - 1));
direct_call_beside_a_pair!(direct_method_l1[recurse_level = 1] | n | B.step(n - 1));
direct_call_beside_a_pair!(direct_method_l2[recurse_level = 2] | n | B.step(n - 1));
direct_call_beside_a_pair!(direct_method_structural[structural] | n | B.step(n - 1));
direct_call_beside_a_pair!(direct_qualified [] |n| <B as Loop>::step(&B, n - 1));
direct_call_beside_a_pair!(
    direct_qualified_l1[recurse_level = 1] | n | <B as Loop>::step(&B, n - 1)
);
direct_call_beside_a_pair!(direct_trait_path [] |n| Loop::step(&B, n - 1));
direct_call_beside_a_pair!(direct_trait_path_l1[recurse_level = 1] | n | Loop::step(&B, n - 1));

macro_rules! direct_deep {
    ($m:ident) => {
        fresh(|| {
            use $m::Loop as _;
            assert_eq!($m::A.step(50), 150, "{}", stringify!($m));
        });
        fresh(|| {
            use $m::Loop as _;
            assert_eq!($m::B.step(51), 151, "{}", stringify!($m));
        });
    };
}

#[test]
fn a_member_the_body_calls_beside_a_kept_pair_is_an_edge() {
    direct_deep!(direct_method);
    direct_deep!(direct_method_l1);
    direct_deep!(direct_method_l2);
    direct_deep!(direct_method_structural);
    direct_deep!(direct_qualified);
    direct_deep!(direct_qualified_l1);
    direct_deep!(direct_trait_path);
    direct_deep!(direct_trait_path_l1);
}
