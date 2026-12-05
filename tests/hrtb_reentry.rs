//! A concrete, in-module HRTB cyclic where-bound, `for<'a> Wrap<&'a A>: Cb`, where `Wrap` is a
//! plain generic struct of this module (not a projection).
//!
//! The register-once fn's `register::<Mk<Wrap<&'a A>>>(..)` call needs the `for<'a>` binder, or
//! `'a` is undeclared (E0261). The binder is renamed to `'__dcl_hr_N` and declared as a generic of
//! the register-once fn. The fn is called without a lifetime argument, so inference fills it in.
//! That is sound because the registry key is lifetime-erased.
//!
//! The cycle re-enters unbounded, well past the default `recurse_level` (10).

use decycle::decycle;

#[decycle]
mod hrtb_concrete {
    #[decycle]
    pub trait Ca {
        fn ca(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }

    pub struct A;
    pub struct Wrap<T>(pub T);

    impl Ca for A
    where
        for<'a> Wrap<&'a A>: Cb,
    {
        fn ca(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                Wrap(&A).cb(n - 1) + 1
            }
        }
    }

    // A final impl generic over the binder lifetime, so `Wrap<&'a A>: Cb` holds for every `'a`,
    // as the register-once fn needs. The named `'a` is the point, so clippy's elision lint is off.
    #[allow(clippy::needless_lifetimes)]
    impl<'a> Cb for Wrap<&'a A>
    where
        A: Ca,
    {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A.ca(n - 1) + 1
            }
        }
    }
}

#[test]
fn hrtb_binder_target_compiles_and_runs_unbounded() {
    use hrtb_concrete::Ca;
    // `recurse_level` defaults to 10, so 2000 re-enters far past the floor.
    assert_eq!(hrtb_concrete::A.ca(2000), 2000);
}
