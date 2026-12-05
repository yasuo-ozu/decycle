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

macro_rules! under {
    ($name:ident [$($engine:ident)?] { $($items:tt)* }) => {
        #[decycle::decycle($($engine)?)]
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

// The same with a tuple. Structural only: the ranked engine re-targets the bound
// `(Term, u8): Size<T>` at `Term` itself (`ranked::peel`), so there `Expr` needs `Term: Size<T>`.
under! { tuple_needs_nothing_structural [structural] {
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

#[test]
fn a_tuple_whose_impl_needs_nothing_passes_on_nothing() {
    use tuple_needs_nothing_structural::*;
    assert_eq!(Expr.size(&Bare, 5), 1);
    assert_eq!(Term.size(&0u8, 5), 2);
}

// The module's `Keep` impl bounds its argument, so `Expr` reaches `Term` through it and needs
// `T: Clone`. Without that premise this module does not compile (`E0277`). Structural only: the
// ranked engine stops at `Keep`'s own impl, whose bound on `X` names no particular impl.
under! { keep_bounds_its_argument_structural [structural] {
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

#[test]
fn a_wrapper_whose_impl_bounds_its_argument_passes_on_the_premise() {
    use keep_bounds_its_argument_structural::*;
    assert_eq!(Expr.size(&0u8, 100), 100);
    assert_eq!(Term.size(&0u8, 100), 100);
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
