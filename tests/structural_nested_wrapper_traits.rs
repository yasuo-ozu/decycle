//! A cyclic bound on a nested wrapper whose impl asks each part for several traits. The walks over
//! what the module's wrappers demand reach the same part under the same trait along `k^d` ways, so
//! before they remembered nothing, expanding `deep` took minutes (and `every` half a minute on
//! main). Both modules are generated: `M0`'s impl of each trait `Ti` is bounded by a tuple
//! `((M0, L), L)..` nested `d` deep, and each tuple impl asks both parts for all `k` traits.
//!
//! - `deep`: `d = 8`, `k = 5`, a generic trait, each bound naming its own trait. `L`'s impls are
//!   in the module, so the bound is replaced with what the tuples demand.
//! - `every`: `d = 7`, `k = 4`, each bound naming all four traits. `L`'s impls are outside the
//!   module, so `L` gets no premise.
//!
//! `M0`'s method at depth `n` is `d * n`.

#![allow(dead_code)]

const DEPTH: u32 = if cfg!(miri) { 3 } else { 50 };

pub struct L;

#[decycle::decycle(structural)]
pub mod deep {
    use super::L;
    impl T0<u8> for L {
        fn f0(&self, _: u32) -> u32 {
            1
        }
    }
    impl T1<u8> for L {
        fn f1(&self, _: u32) -> u32 {
            1
        }
    }
    impl T2<u8> for L {
        fn f2(&self, _: u32) -> u32 {
            1
        }
    }
    impl T3<u8> for L {
        fn f3(&self, _: u32) -> u32 {
            1
        }
    }
    impl T4<u8> for L {
        fn f4(&self, _: u32) -> u32 {
            1
        }
    }
    #[decycle]
    pub trait T0<A> {
        fn f0(&self, d: u32) -> u32;
    }
    impl<A, X: T0<A> + T1<A> + T2<A> + T3<A> + T4<A>, Y: T0<A> + T1<A> + T2<A> + T3<A> + T4<A>>
        T0<A> for (X, Y)
    {
        fn f0(&self, d: u32) -> u32 {
            self.0.f0(d) + self.1.f0(d)
        }
    }
    #[decycle]
    pub trait T1<A> {
        fn f1(&self, d: u32) -> u32;
    }
    impl<A, X: T0<A> + T1<A> + T2<A> + T3<A> + T4<A>, Y: T0<A> + T1<A> + T2<A> + T3<A> + T4<A>>
        T1<A> for (X, Y)
    {
        fn f1(&self, d: u32) -> u32 {
            self.0.f1(d) + self.1.f1(d)
        }
    }
    #[decycle]
    pub trait T2<A> {
        fn f2(&self, d: u32) -> u32;
    }
    impl<A, X: T0<A> + T1<A> + T2<A> + T3<A> + T4<A>, Y: T0<A> + T1<A> + T2<A> + T3<A> + T4<A>>
        T2<A> for (X, Y)
    {
        fn f2(&self, d: u32) -> u32 {
            self.0.f2(d) + self.1.f2(d)
        }
    }
    #[decycle]
    pub trait T3<A> {
        fn f3(&self, d: u32) -> u32;
    }
    impl<A, X: T0<A> + T1<A> + T2<A> + T3<A> + T4<A>, Y: T0<A> + T1<A> + T2<A> + T3<A> + T4<A>>
        T3<A> for (X, Y)
    {
        fn f3(&self, d: u32) -> u32 {
            self.0.f3(d) + self.1.f3(d)
        }
    }
    #[decycle]
    pub trait T4<A> {
        fn f4(&self, d: u32) -> u32;
    }
    impl<A, X: T0<A> + T1<A> + T2<A> + T3<A> + T4<A>, Y: T0<A> + T1<A> + T2<A> + T3<A> + T4<A>>
        T4<A> for (X, Y)
    {
        fn f4(&self, d: u32) -> u32 {
            self.0.f4(d) + self.1.f4(d)
        }
    }
    pub struct M0;
    impl<A> T0<A> for M0
    where
        ((((((((M0, L), L), L), L), L), L), L), L): T0<A>,
    {
        fn f0(&self, d: u32) -> u32 {
            if d == 0 {
                0
            } else {
                <((((((((M0, L), L), L), L), L), L), L), L) as T0<A>>::f0(
                    &((((((((M0, L), L), L), L), L), L), L), L),
                    d - 1,
                )
            }
        }
    }
    impl<A> T1<A> for M0
    where
        ((((((((M0, L), L), L), L), L), L), L), L): T1<A>,
    {
        fn f1(&self, d: u32) -> u32 {
            if d == 0 {
                0
            } else {
                <((((((((M0, L), L), L), L), L), L), L), L) as T1<A>>::f1(
                    &((((((((M0, L), L), L), L), L), L), L), L),
                    d - 1,
                )
            }
        }
    }
    impl<A> T2<A> for M0
    where
        ((((((((M0, L), L), L), L), L), L), L), L): T2<A>,
    {
        fn f2(&self, d: u32) -> u32 {
            if d == 0 {
                0
            } else {
                <((((((((M0, L), L), L), L), L), L), L), L) as T2<A>>::f2(
                    &((((((((M0, L), L), L), L), L), L), L), L),
                    d - 1,
                )
            }
        }
    }
    impl<A> T3<A> for M0
    where
        ((((((((M0, L), L), L), L), L), L), L), L): T3<A>,
    {
        fn f3(&self, d: u32) -> u32 {
            if d == 0 {
                0
            } else {
                <((((((((M0, L), L), L), L), L), L), L), L) as T3<A>>::f3(
                    &((((((((M0, L), L), L), L), L), L), L), L),
                    d - 1,
                )
            }
        }
    }
    impl<A> T4<A> for M0
    where
        ((((((((M0, L), L), L), L), L), L), L), L): T4<A>,
    {
        fn f4(&self, d: u32) -> u32 {
            if d == 0 {
                0
            } else {
                <((((((((M0, L), L), L), L), L), L), L), L) as T4<A>>::f4(
                    &((((((((M0, L), L), L), L), L), L), L), L),
                    d - 1,
                )
            }
        }
    }
}

impl every::T0 for L {
    fn f0(&self, _: u32) -> u32 {
        1
    }
}
impl every::T1 for L {
    fn f1(&self, _: u32) -> u32 {
        1
    }
}
impl every::T2 for L {
    fn f2(&self, _: u32) -> u32 {
        1
    }
}
impl every::T3 for L {
    fn f3(&self, _: u32) -> u32 {
        1
    }
}
#[decycle::decycle(structural)]
pub mod every {
    use super::L;
    #[decycle]
    pub trait T0 {
        fn f0(&self, d: u32) -> u32;
    }
    impl<X: T0 + T1 + T2 + T3, Y: T0 + T1 + T2 + T3> T0 for (X, Y) {
        fn f0(&self, d: u32) -> u32 {
            self.0.f0(d) + self.1.f0(d)
        }
    }
    #[decycle]
    pub trait T1 {
        fn f1(&self, d: u32) -> u32;
    }
    impl<X: T0 + T1 + T2 + T3, Y: T0 + T1 + T2 + T3> T1 for (X, Y) {
        fn f1(&self, d: u32) -> u32 {
            self.0.f1(d) + self.1.f1(d)
        }
    }
    #[decycle]
    pub trait T2 {
        fn f2(&self, d: u32) -> u32;
    }
    impl<X: T0 + T1 + T2 + T3, Y: T0 + T1 + T2 + T3> T2 for (X, Y) {
        fn f2(&self, d: u32) -> u32 {
            self.0.f2(d) + self.1.f2(d)
        }
    }
    #[decycle]
    pub trait T3 {
        fn f3(&self, d: u32) -> u32;
    }
    impl<X: T0 + T1 + T2 + T3, Y: T0 + T1 + T2 + T3> T3 for (X, Y) {
        fn f3(&self, d: u32) -> u32 {
            self.0.f3(d) + self.1.f3(d)
        }
    }
    pub struct M0;
    impl T0 for M0
    where
        (((((((M0, L), L), L), L), L), L), L): T0 + T1 + T2 + T3,
    {
        fn f0(&self, d: u32) -> u32 {
            if d == 0 {
                0
            } else {
                <(((((((M0, L), L), L), L), L), L), L) as T0>::f0(
                    &(((((((M0, L), L), L), L), L), L), L),
                    d - 1,
                )
            }
        }
    }
    impl T1 for M0
    where
        (((((((M0, L), L), L), L), L), L), L): T0 + T1 + T2 + T3,
    {
        fn f1(&self, d: u32) -> u32 {
            if d == 0 {
                0
            } else {
                <(((((((M0, L), L), L), L), L), L), L) as T1>::f1(
                    &(((((((M0, L), L), L), L), L), L), L),
                    d - 1,
                )
            }
        }
    }
    impl T2 for M0
    where
        (((((((M0, L), L), L), L), L), L), L): T0 + T1 + T2 + T3,
    {
        fn f2(&self, d: u32) -> u32 {
            if d == 0 {
                0
            } else {
                <(((((((M0, L), L), L), L), L), L), L) as T2>::f2(
                    &(((((((M0, L), L), L), L), L), L), L),
                    d - 1,
                )
            }
        }
    }
    impl T3 for M0
    where
        (((((((M0, L), L), L), L), L), L), L): T0 + T1 + T2 + T3,
    {
        fn f3(&self, d: u32) -> u32 {
            if d == 0 {
                0
            } else {
                <(((((((M0, L), L), L), L), L), L), L) as T3>::f3(
                    &(((((((M0, L), L), L), L), L), L), L),
                    d - 1,
                )
            }
        }
    }
}

#[test]
fn a_deep_wrapper_asking_several_traits() {
    use deep::*;
    assert_eq!(<M0 as T0<u8>>::f0(&M0, DEPTH), 8 * DEPTH);
    assert_eq!(<M0 as T4<u8>>::f4(&M0, DEPTH), 8 * DEPTH);
}

#[test]
fn a_deep_wrapper_with_every_trait_in_each_bound() {
    use every::*;
    assert_eq!(M0.f0(DEPTH), 7 * DEPTH);
    assert_eq!(M0.f3(DEPTH), 7 * DEPTH);
}
