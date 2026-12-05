//! Regression tests for the bounded (legacy) machinery. Each mod is a minimal repro of one fix.
//!
//! Tests sit in a `mod tests` directly inside the `#[decycle]` module. The generated impls
//! glob-import two levels up (`use super::super::*;`), so a trait `use` in an outer wrapper
//! would leak in and make method calls ambiguous.

// `mut_pattern_param` writes `mut n: u32` on purpose. The generated delegate copy keeps the `mut`
// but never mutates `n`, and an inner `#[allow]` cannot reach that copy.
#![allow(unused_mut)]
// `crate_path_generic_bounds` writes `crate::` bounds that decycle re-quotes inside a generated
// `macro_rules!`, which trips `crate_in_macro_def` on generated tokens. Its `__A` impl generic
// needs `non_camel_case_types`. The compile-only mods have unused structs.
#![allow(clippy::crate_in_macro_def, non_camel_case_types, dead_code)]

/// A crate-root trait that `crate_path_generic_bounds` names as `crate::CrateRootBound`.
pub trait CrateRootBound<A> {
    type S;
}

/// `#[decycle] use super::T as R;` keeps the impls of the renamed trait.
mod rename_tracking {
    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub trait RenameBase {
        fn outer(&self) -> u32;
    }

    #[decycle::decycle(support_infinite_cycle = false)]
    pub mod inner {
        #[decycle]
        use super::RenameBase as Renamed;

        #[decycle]
        pub trait Helper {
            fn inner(&self) -> u32;
        }

        pub struct A;
        pub struct B;
        pub struct C;

        // Nothing else in the module refers to `Renamed`.
        impl Renamed for C {
            fn outer(&self) -> u32 {
                99
            }
        }

        impl Helper for B
        where
            A: Helper,
        {
            fn inner(&self) -> u32 {
                A.inner() + 39
            }
        }

        impl Helper for A {
            fn inner(&self) -> u32 {
                1
            }
        }

        #[cfg(test)]
        mod tests {
            use super::*;

            #[test]
            fn renamed_use_impl_is_not_dropped() {
                assert_eq!(C.outer(), 99);
                assert_eq!(B.inner(), 40);
            }
        }
    }
}

/// A non-cyclic multi-segment where-bound (`Self: ::core::fmt::Debug`) is kept.
// `support_infinite_cycle = false` tests the bounded path only. The default-mode twin is
// `self_bound_hoisted_registration`.
#[decycle::decycle(support_infinite_cycle = false)]
mod multi_segment_where_bound {
    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Loop for A
    where
        B: Loop,
        Self: ::core::fmt::Debug,
    {
        fn step(&self, n: u32) -> u32 {
            // Uses the bound, so stripping it fails with E0277.
            let _ = format!("{:?}", self);
            if n == 0 {
                0
            } else {
                B.step(n - 1) + 1
            }
        }
    }

    impl Loop for B
    where
        A: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                A.step(n - 1) + 1
            }
        }
    }

    impl ::core::fmt::Debug for A {
        fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            write!(f, "A")
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn multi_segment_where_bound_survives() {
            assert_eq!(A.step(4), 4);
        }
    }
}

/// A default method body stays on the ranked trait, so an impl can rely on it (else E0046).
#[decycle::decycle]
mod defaulted_trait_method {
    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
        fn double_step(&self, n: u32) -> u32 {
            self.step(n) * 2
        }
    }

    pub struct A;
    pub struct B;

    impl Loop for A
    where
        B: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                B.step(n - 1) + 1
            }
        }
        // `double_step` uses the default.
    }

    impl Loop for B
    where
        A: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                A.step(n - 1) + 1
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn defaulted_method_falls_back_to_default() {
            assert_eq!(A.step(4), 4);
            assert_eq!(A.double_step(4), 8);
        }
    }
}

/// A `self::`-qualified trait path works like the bare name: in the impl's trait path, in a
/// where-bound, and in `<T as self::Trait>::method`.
#[decycle::decycle]
mod self_qualified {
    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl self::Loop for A
    where
        B: self::Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                <B as self::Loop>::step(&B, n - 1) + 1
            }
        }
    }

    impl Loop for B
    where
        A: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                A.step(n - 1) + 1
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn self_qualified_impl_bound_and_qself_work() {
            assert_eq!(A.step(4), 4);
        }
    }
}

/// A two-segment `Trait::method(..)` path is rewritten to the ranked trait, not left on the
/// shadow dummy trait.
#[decycle::decycle]
mod two_segment_trait_method {
    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Loop for A
    where
        B: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Loop::step(&B, n - 1) + 1
            }
        }
    }

    impl Loop for B
    where
        A: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Loop::step(&A, n - 1) + 1
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn two_segment_trait_method_call_is_rewritten() {
            assert_eq!(A.step(4), 4);
        }
    }
}

/// Two `#[decycle] trait Foo` items in different modules get different exported macro names
/// (else E0428).
mod duplicate_trait_name {
    mod dup_a {
        #[decycle::decycle]
        pub mod m {
            #[decycle]
            pub trait Foo {
                fn a(&self) -> u32;
            }
            pub struct X;
            pub struct Y;
            impl Foo for X
            where
                Y: Foo,
            {
                fn a(&self) -> u32 {
                    1
                }
            }
            impl Foo for Y
            where
                X: Foo,
            {
                fn a(&self) -> u32 {
                    X.a() + 1
                }
            }
        }
    }

    mod dup_b {
        #[decycle::decycle]
        pub mod m {
            #[decycle]
            pub trait Foo {
                fn b(&self) -> u32;
            }
            pub struct X;
            pub struct Y;
            impl Foo for X
            where
                Y: Foo,
            {
                fn b(&self) -> u32 {
                    10
                }
            }
            impl Foo for Y
            where
                X: Foo,
            {
                fn b(&self) -> u32 {
                    X.b() + 1
                }
            }
        }
    }

    use dup_a::m::Foo as _;
    use dup_b::m::Foo as _;

    #[test]
    fn duplicate_trait_names_across_modules_compile() {
        assert_eq!(dup_a::m::X.a(), 1);
        assert_eq!(dup_a::m::Y.a(), 2);
        assert_eq!(dup_b::m::X.b(), 10);
        assert_eq!(dup_b::m::Y.b(), 11);
    }
}

/// A `mut n: u32` param is passed on as `n`, not `mut n`, in generated calls.
// `support_infinite_cycle = false` tests the delegate impl's call. The default-mode twin is
// `mut_pattern_param_unbounded`.
#[decycle::decycle(support_infinite_cycle = false)]
mod mut_pattern_param {
    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Loop for A
    where
        B: Loop,
    {
        fn step(&self, mut n: u32) -> u32 {
            n += 0;
            if n == 0 {
                0
            } else {
                B.step(n - 1) + 1
            }
        }
    }

    impl Loop for B
    where
        A: Loop,
    {
        fn step(&self, mut n: u32) -> u32 {
            n += 0;
            if n == 0 {
                0
            } else {
                A.step(n - 1) + 1
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn mut_pattern_param_compiles_and_runs() {
            assert_eq!(A.step(4), 4);
        }
    }
}

/// Default-mode twin of `mut_pattern_param`. The floor's call and the re-entry fn's forwarding
/// call must also pass `n`, not `mut n`. Depth 25 crosses the default floor of 10.
#[decycle::decycle]
mod mut_pattern_param_unbounded {
    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Loop for A
    where
        B: Loop,
    {
        fn step(&self, mut n: u32) -> u32 {
            n += 0;
            if n == 0 {
                0
            } else {
                B.step(n - 1) + 1
            }
        }
    }

    impl Loop for B
    where
        A: Loop,
    {
        fn step(&self, mut n: u32) -> u32 {
            n += 0;
            if n == 0 {
                0
            } else {
                A.step(n - 1) + 1
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn mut_pattern_param_unbounded_compiles_and_runs_past_floor() {
            assert_eq!(A.step(25), 25);
        }
    }
}

/// Default-mode twin of `multi_segment_where_bound`. The kept `Self: Debug` bound is copied onto
/// the hoisted `__dcl_register_once_*` free fn. A free fn has no `Self`, so `Self` must be
/// replaced by the impl's self type (else E0411).
#[decycle::decycle]
mod self_bound_hoisted_registration {
    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Loop for A
    where
        B: Loop,
        Self: ::core::fmt::Debug,
    {
        fn step(&self, n: u32) -> u32 {
            // Uses the bound, so dropping it instead of substituting `Self` fails to compile.
            let _ = format!("{:?}", self);
            if n == 0 {
                0
            } else {
                B.step(n - 1) + 1
            }
        }
    }

    impl Loop for B
    where
        A: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                A.step(n - 1) + 1
            }
        }
    }

    impl ::core::fmt::Debug for A {
        fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            write!(f, "A")
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn self_bound_compiles_and_runs_past_floor() {
            // Depth 25 crosses the default floor of 10.
            assert_eq!(A.step(25), 25);
        }
    }
}

/// The delegate impl's GAT keeps its own params (`path::Assoc<T2>`, not `path::Assoc`).
#[decycle::decycle]
mod gat_delegation {
    #[decycle]
    pub trait Container {
        type Item<T2>;
        fn wrap<T2>(&self, value: T2) -> Self::Item<T2>;
        fn step(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Container for A
    where
        B: Container,
    {
        type Item<T2> = Option<T2>;
        fn wrap<T2>(&self, value: T2) -> Self::Item<T2> {
            Some(value)
        }
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                B.step(n - 1) + 1
            }
        }
    }

    impl Container for B
    where
        A: Container,
    {
        type Item<T2> = Option<T2>;
        fn wrap<T2>(&self, value: T2) -> Self::Item<T2> {
            Some(value)
        }
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                A.step(n - 1) + 1
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn gat_delegation_keeps_own_params() {
            assert_eq!(A.wrap(5u32), Some(5u32));
            assert_eq!(A.step(3), 3);
        }
    }
}

/// An associated type named like its trait, a method with its own lifetime, and an impl for a
/// const-generic struct with two lifetimes.
mod assoc_name_and_generics {
    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub trait NameClash<'a> {
        type NameClash;
        type T;
        fn f<'b>(&'a self, _: &'b [u8]) -> usize {
            0
        }
    }
    impl NameClash<'static> for () {
        type NameClash = ();
        type T = ();
    }
    #[decycle::decycle]
    pub mod inner {
        #[decycle]
        use super::NameClash;
        #[derive(Default)]
        pub struct A<'a, 'b, const N: usize, T>(
            pub ::core::marker::PhantomData<(&'a T, &'b [(); N])>,
        );
        #[derive(Default)]
        pub struct B<'a, T>(pub ::core::marker::PhantomData<&'a T>);
        impl<'a, 'b, const N: usize, T> NameClash<'a> for A<'a, 'b, N, T> {
            type NameClash = T;
            type T = T;
            fn f<'c>(&'a self, _: &'c [u8]) -> usize {
                0
            }
        }
        impl<'a, T> NameClash<'a> for B<'a, T> {
            type NameClash = T;
            type T = T;
            fn f<'c>(&'a self, _: &'c [u8]) -> usize {
                0
            }
        }
        #[cfg(test)]
        mod tests {
            use super::*;
            #[test]
            fn assoc_name_lifetimes_const_generics() {
                let s: A<'static, 'static, 123, ()> = Default::default();
                assert_eq!(s.f(&[]), 0);
            }
        }
    }
}

/// A UFCS call with an inferred `Self` (`<_ as Trait>::method(self, ..)`) is rewritten.
mod ufcs_self_call {
    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub trait Recurse {
        fn go(&self, n: usize) -> usize;
    }
    #[decycle::decycle]
    pub mod inner {
        #[decycle]
        use super::Recurse;
        pub struct A;
        pub struct B;
        impl Recurse for A {
            fn go(&self, n: usize) -> usize {
                if n == 0 {
                    0
                } else {
                    <_ as Recurse>::go(self, n - 1) + 1
                }
            }
        }
        impl Recurse for B {
            fn go(&self, n: usize) -> usize {
                if n == 0 {
                    0
                } else {
                    <_ as Recurse>::go(self, n - 1) + 1
                }
            }
        }
        #[cfg(test)]
        mod tests {
            use super::*;
            #[test]
            fn ufcs_inferred_self_recursion() {
                assert_eq!(A.go(5), 5);
                assert_eq!(B.go(3), 3);
            }
        }
    }
}

/// A `crate::` bound on a method generic, and an `impl Trait` argument with an associated-type
/// equality. Both pass through decycle's macro carrier, where a naive `$crate` would point to the
/// wrong crate. Compile-only.
mod crate_path_generic_bounds {
    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub trait Sink<A> {
        fn sink<S: crate::CrateRootBound<A, S = S>>(sink: &mut S);
        fn f(sink: impl crate::CrateRootBound<A, S = A>);
    }
    #[decycle::decycle]
    pub mod inner {
        #[decycle]
        use super::Sink;
        pub struct A {}
        pub struct B {}
        impl<__A> Sink<__A> for A {
            fn sink<S: crate::CrateRootBound<__A, S = S>>(_: &mut S) {}
            fn f(_: impl crate::CrateRootBound<__A, S = __A>) {}
        }
        impl<__A> Sink<__A> for B {
            fn sink<S: crate::CrateRootBound<__A, S = S>>(_: &mut S) {}
            fn f(_: impl crate::CrateRootBound<__A, S = __A>) {}
        }
    }
}

/// A trait with a `Sized` supertrait and a generic method bounded by `Iterator<Item = _>`.
/// Compile-only.
mod supertrait_and_iter_method {
    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub trait Consume<Item>: ::core::marker::Sized {
        fn consume<I: ::core::iter::Iterator<Item = Item>>(stream: I);
    }
    #[decycle::decycle]
    pub mod inner {
        #[decycle]
        use super::Consume;
        pub struct A;
        pub struct B;
        impl<Item> Consume<Item> for A {
            fn consume<I: ::core::iter::Iterator<Item = Item>>(_: I) {}
        }
        impl<Item> Consume<Item> for B {
            fn consume<I: ::core::iter::Iterator<Item = Item>>(_: I) {}
        }
    }
}
