//! Premises shared by parameter name, in both engines.
//!
//! Besides carrying a premise along the cycle's bounds with the parameters mapped, the engines copy
//! a sibling's premise as written when the receiving impl declares the parameters it names. Two
//! impls may use one name for different things, so a premise is copied by name only when the
//! bounds from the receiving impl to the sibling map each of those parameters to itself. Otherwise
//! the mapped copy is the right one, and a copy by name would be a bound the impl does not need.
//!
//! Each case runs on the ranked engine at the default `recurse_level` and at 1, past the floor
//! where it recurses, and on the structural engine.

#![allow(dead_code)]

/// Not `Clone`.
pub struct Bare;

/// Run `f` on a thread of its own, whose re-entry registry is empty. A re-entry fn that an earlier
/// run on the thread registered stays registered, and would stand in for the one missing.
fn fresh(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(f).join().unwrap();
}

/// Emit `$items` in a ranked module at the default `recurse_level`, at `recurse_level = 1`, and in
/// a structural module.
macro_rules! engines {
    ($name:ident { $($items:tt)* }) => {
        mod $name {
            #[decycle::decycle]
            pub mod ranked {
                #[allow(unused_imports)]
                use super::super::*;
                $($items)*
            }
            #[decycle::decycle(recurse_level = 1)]
            pub mod ranked_l1 {
                #[allow(unused_imports)]
                use super::super::*;
                $($items)*
            }
            #[decycle::decycle(structural)]
            pub mod structural {
                #[allow(unused_imports)]
                use super::super::*;
                $($items)*
            }
        }
    };
}

// The type heads form a cycle (`A` → `B` → `A`), but no instance does, so the module compiles
// without decycle. `B<(T, u16)>`'s `T` is not `A`'s `T`: its bound reaches `A<u16>`, so it needs
// `u16: Clone`, not `T: Clone`. Copied by name, `T: Clone` rejected `B<(Bare, u16)>` (E0599).
engines!(other_meaning {
    use ::core::marker::PhantomData;
    #[decycle]
    pub trait Tr {
        fn f(&self, n: u32) -> u32;
    }
    pub struct A<T>(pub PhantomData<T>);
    pub struct B<T>(pub PhantomData<T>);
    impl<T> Tr for A<T>
    where
        B<u8>: Tr,
        T: Clone,
    {
        fn f(&self, n: u32) -> u32 {
            B::<u8>(PhantomData).f(n) + 1
        }
    }
    impl Tr for B<u8> {
        fn f(&self, _n: u32) -> u32 {
            0
        }
    }
    impl<T> Tr for B<(T, u16)>
    where
        A<u16>: Tr,
    {
        fn f(&self, n: u32) -> u32 {
            A::<u16>(PhantomData).f(n) + 1
        }
    }
});

#[test]
fn a_parameter_of_the_same_name_that_the_cycle_maps_elsewhere_takes_no_premise() {
    use core::marker::PhantomData;
    {
        use other_meaning::ranked::{Tr, B};
        assert_eq!(B::<(Bare, u16)>(PhantomData).f(3), 2);
    }
    {
        use other_meaning::ranked_l1::{Tr, B};
        assert_eq!(B::<(Bare, u16)>(PhantomData).f(3), 2);
    }
    {
        use other_meaning::structural::{Tr, B};
        assert_eq!(B::<(Bare, u16)>(PhantomData).f(3), 2);
    }
}

// The same, with an instance cycle (`A<u8>` ↔ `B<u8>`) to recurse past the floor. `B<u8>` gets
// `u8: Clone` along its bound, and `B<(T, u16)>` gets `u16: Clone`.
engines!(other_meaning_deep {
    use ::core::marker::PhantomData;
    #[decycle]
    pub trait Tr {
        fn f(&self, n: u32) -> u32;
    }
    pub struct A<T>(pub PhantomData<T>);
    pub struct B<T>(pub PhantomData<T>);
    impl<T> Tr for A<T>
    where
        B<u8>: Tr,
        T: Clone,
    {
        fn f(&self, n: u32) -> u32 {
            if n == 0 { 0 } else { B::<u8>(PhantomData).f(n - 1) + 1 }
        }
    }
    impl Tr for B<u8>
    where
        A<u8>: Tr,
    {
        fn f(&self, n: u32) -> u32 {
            if n == 0 { 0 } else { A::<u8>(PhantomData).f(n - 1) + 1 }
        }
    }
    impl<T> Tr for B<(T, u16)>
    where
        A<u16>: Tr,
    {
        fn f(&self, n: u32) -> u32 {
            A::<u16>(PhantomData).f(n) + 1
        }
    }
});

macro_rules! other_meaning_deep {
    ($m:ident) => {{
        use core::marker::PhantomData;
        use other_meaning_deep::$m::{Tr, A, B};
        fresh(|| assert_eq!(B::<(Bare, u16)>(PhantomData).f(100), 101));
        fresh(|| assert_eq!(A::<u32>(PhantomData).f(100), 100));
        fresh(|| assert_eq!(B::<u8>(PhantomData).f(100), 100));
    }};
}

#[test]
fn a_parameter_of_the_same_name_that_the_cycle_maps_elsewhere_takes_no_premise_past_the_floor() {
    other_meaning_deep!(ranked);
    other_meaning_deep!(ranked_l1);
    other_meaning_deep!(structural);
}

/// A trait outside the modules, for a premise on a projection.
pub trait HasOut {
    type Out;
}

impl HasOut for u8 {
    type Out = u8;
}

// The counterweight: where the cycle maps `T` to itself, a premise is still copied by name. The
// ranked engine carries no premise on a projection along the bounds (`T::Out: Clone`), so without
// the copy `A`'s frames could not register `B`'s re-entry fn (a compile error since the coverage
// pass).
engines!(same_meaning {
    use ::core::marker::PhantomData;
    #[decycle]
    pub trait Tr {
        fn f(&self, n: u32) -> u32;
    }
    pub struct A<T>(pub PhantomData<T>);
    pub struct B<T>(pub PhantomData<T>);
    impl<T: HasOut> Tr for A<T>
    where
        B<T>: Tr,
    {
        fn f(&self, n: u32) -> u32 {
            if n == 0 { 0 } else { B::<T>(PhantomData).f(n - 1) + 1 }
        }
    }
    impl<T: HasOut> Tr for B<T>
    where
        A<T>: Tr,
        T::Out: Clone,
    {
        fn f(&self, n: u32) -> u32 {
            if n == 0 { 0 } else { A::<T>(PhantomData).f(n - 1) + 1 }
        }
    }
});

macro_rules! same_meaning {
    ($m:ident) => {{
        use core::marker::PhantomData;
        use same_meaning::$m::{Tr, A, B};
        fresh(|| assert_eq!(A::<u8>(PhantomData).f(100), 100));
        fresh(|| assert_eq!(B::<u8>(PhantomData).f(100), 100));
    }};
}

#[test]
fn a_parameter_the_cycle_maps_to_itself_still_takes_the_premise_by_name() {
    same_meaning!(ranked);
    same_meaning!(ranked_l1);
    same_meaning!(structural);
}

// A header the matcher cannot take apart (`fn(T)`), spelled as the bound is, maps each parameter
// to itself too. Structural only: the ranked engine cannot tell whether such an impl states what
// its bound needs, and reports the floor it would reach.
#[decycle::decycle(structural)]
mod unreadable_header {
    use ::core::marker::PhantomData;
    #[decycle]
    pub trait Tr {
        fn f(&self, n: u32) -> u32;
    }
    pub struct A<T>(pub PhantomData<T>);
    pub struct B<T>(pub PhantomData<T>);
    impl<T> Tr for A<fn(T)>
    where
        B<fn(T)>: Tr,
    {
        fn f(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                B::<fn(T)>(PhantomData).f(n - 1) + 1
            }
        }
    }
    impl<T> Tr for B<fn(T)>
    where
        A<fn(T)>: Tr,
        T: Clone,
    {
        fn f(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                A::<fn(T)>(PhantomData).f(n - 1) + 1
            }
        }
    }
}

#[test]
fn a_header_spelled_as_the_bound_takes_the_premise_by_name() {
    use core::marker::PhantomData;
    use unreadable_header::{Tr, A};
    assert_eq!(A::<fn(u8)>(PhantomData).f(100), 100);
}
