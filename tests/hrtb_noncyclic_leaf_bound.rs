//! A non-cyclic (leaf) HRTB where-predicate keeps its `for<'a>` binder on every generated impl,
//! and stays usable.
//!
//! `hrtb_reentry.rs` covers an HRTB bound that is the cyclic edge. Here the HRTB bound
//! (`for<'a> &'a i64: Frob`) is a plain leaf obligation next to the cyclic bound. Dropping its
//! binder on the ranked impls would give E0261. `ca` uses the bound at run time, and the cycle
//! re-enters well past the floor.

use decycle::decycle;

pub trait Frob {
    fn frob(&self) -> i64;
}

// The explicit binder mirrors the HRTB under test, so clippy's elision lint is off.
#[allow(clippy::needless_lifetimes)]
impl<'x> Frob for &'x i64 {
    fn frob(&self) -> i64 {
        **self
    }
}

#[decycle]
mod m {
    #[decycle]
    pub trait Ca {
        fn ca(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }

    pub struct A;
    pub struct B;

    impl Ca for A
    where
        B: Cb,
        for<'a> &'a i64: crate::Frob,
    {
        fn ca(&self, n: usize) -> usize {
            // Uses the HRTB leaf bound, so dropping its binder fails to compile.
            let v: i64 = 7;
            let _ = (&v).frob();
            if n == 0 {
                0
            } else {
                B.cb(n - 1) + 1
            }
        }
    }

    impl Cb for B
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
fn noncyclic_hrtb_leaf_bound_survives_and_runs_unbounded() {
    use m::Ca;
    assert_eq!(m::A.ca(2000), 2000);
}
