//! A cyclic bound more general than the impls of the type it names: `A: Tr<V>` where `A` has only
//! `impl<T> Tr<Vec<T>> for A`. The structural engine keeps such a bound as a premise, since `A`'s
//! impl proves it only for some `V`, and strips only the bounds the cycle proves. Plain Rust
//! overflows on these cycles (E0275).
//!
//! Each scenario recurses 300 levels. Where the ranked engine handles it too, it runs under both.

#![allow(dead_code)]

macro_rules! under {
    ($name:ident [$($engine:ident)?] { $($items:tt)* }) => {
        #[decycle::decycle($($engine)?)]
        pub mod $name {
            $($items)*
        }
    };
}

// `X: Tr<V>` needs `A: Tr<V>`, which only `impl<T> Tr<Vec<T>> for A` can prove.
macro_rules! two_members {
    ($name:ident $(, $engine:ident)?) => {
        under! { $name [$($engine)?] {
            #[decycle]
            pub trait Tr<V> {
                fn count(&self) -> usize;
            }
            pub struct X(pub Option<Box<A>>);
            pub struct A(pub Option<Box<X>>);
            impl<V> Tr<V> for X
            where
                A: Tr<V>,
            {
                fn count(&self) -> usize {
                    1 + self.0.as_ref().map_or(0, |a| <A as Tr<V>>::count(a))
                }
            }
            impl<T> Tr<Vec<T>> for A
            where
                X: Tr<Vec<T>>,
            {
                fn count(&self) -> usize {
                    1 + self.0.as_ref().map_or(0, |x| <X as Tr<Vec<T>>>::count(x))
                }
            }
        } }
    };
}
two_members!(two_members_ranked);
two_members!(two_members_structural, structural);

#[test]
fn a_bound_more_general_than_the_header_is_kept() {
    macro_rules! check {
        ($m:ident) => {{
            use $m::*;
            fn need<T: Tr<Vec<u8>>>(t: &T) -> usize {
                t.count()
            }
            let mut x = X(None);
            for _ in 0..150 {
                x = X(Some(Box::new(A(Some(Box::new(x))))));
            }
            assert_eq!(need(&x), 301);
            assert_eq!(need(&A(Some(Box::new(x)))), 302);
        }};
    }
    check!(two_members_ranked);
    check!(two_members_structural);
}

// The same with both impls naming their parameter `V`. The kept bound `A: Tr<V>` must not be
// shared by name into `A`'s impl, where `V` means something else: there it would read
// `A: Tr<V>` for `Tr<Vec<V>>`, which never holds.
macro_rules! same_name {
    ($name:ident $(, $engine:ident)?) => {
        under! { $name [$($engine)?] {
            #[decycle]
            pub trait Tr<V> {
                fn count(&self) -> usize;
            }
            pub struct X(pub Option<Box<A>>);
            pub struct A(pub Option<Box<X>>);
            impl<V> Tr<V> for X
            where
                A: Tr<V>,
            {
                fn count(&self) -> usize {
                    1 + self.0.as_ref().map_or(0, |a| <A as Tr<V>>::count(a))
                }
            }
            impl<V> Tr<Vec<V>> for A
            where
                X: Tr<Vec<V>>,
            {
                fn count(&self) -> usize {
                    1 + self.0.as_ref().map_or(0, |x| <X as Tr<Vec<V>>>::count(x))
                }
            }
        } }
    };
}
same_name!(same_name_ranked);
same_name!(same_name_structural, structural);

#[test]
fn a_kept_bound_is_not_shared_by_name() {
    macro_rules! check {
        ($m:ident) => {{
            use $m::*;
            let mut x = X(None);
            for _ in 0..150 {
                x = X(Some(Box::new(A(Some(Box::new(x))))));
            }
            assert_eq!(<X as Tr<Vec<u8>>>::count(&x), 301);
        }};
    }
    check!(same_name_ranked);
    check!(same_name_structural);
}

// Three members, with the general bound in the middle: `A: Tr<V>` needs `B: Tr<V>`, and `B` has
// only `impl<T> Tr<(T, u8)> for B`. `X` reaches `A` through a stripped bound, so `X`'s impl needs
// the kept `B: Tr<V>` too: it is shared along the bound. Structural only: the ranked engine panics
// past its floor here.
under! { three_members_structural [structural] {
    #[decycle]
    pub trait Tr<V> {
        fn count(&self) -> usize;
    }
    pub struct X(pub Option<Box<A>>);
    pub struct A(pub Option<Box<B>>);
    pub struct B(pub Option<Box<X>>);
    impl<V> Tr<V> for X
    where
        A: Tr<V>,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |a| Tr::<V>::count(&**a))
        }
    }
    impl<V> Tr<V> for A
    where
        B: Tr<V>,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |b| <B as Tr<V>>::count(b))
        }
    }
    impl<T> Tr<(T, u8)> for B
    where
        X: Tr<(T, u8)>,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |x| <X as Tr<(T, u8)>>::count(x))
        }
    }
} }

#[test]
fn a_kept_bound_is_shared_along_the_bounds() {
    use three_members_structural::*;
    let mut x = X(None);
    for _ in 0..100 {
        x = X(Some(Box::new(A(Some(Box::new(B(Some(Box::new(x)))))))));
    }
    assert_eq!(<X as Tr<(u16, u8)>>::count(&x), 301);
    assert_eq!(<A as Tr<(u16, u8)>>::count(&A(None)), 1);
}
