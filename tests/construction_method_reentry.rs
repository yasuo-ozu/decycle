//! A trait method with no `self` receiver, driven unbounded past the floor through associated-fn
//! paths (`A::build(..)` / `<A as Build>::build(..)`).
//!
//! `advanced_cycles.rs` calls receiver-less methods only once, never past the floor. Here the
//! re-entry fn has no `self` param but must still register before it descends, and re-enter.
//! `build` adds 1 on each hop of a two-type cycle, so a correct descent returns `n`.

use decycle::decycle;

#[decycle]
mod builder {
    #[decycle]
    pub trait Build {
        fn build(n: usize) -> usize;
    }

    pub struct A;
    pub struct B;

    impl Build for A
    where
        B: Build,
    {
        fn build(n: usize) -> usize {
            if n == 0 {
                0
            } else {
                // Cross-edge via an associated-fn path, no receiver.
                <B as Build>::build(n - 1) + 1
            }
        }
    }

    impl Build for B
    where
        A: Build,
    {
        fn build(n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A::build(n - 1) + 1
            }
        }
    }
}

#[test]
fn receiverless_construction_reentry_is_unbounded() {
    use builder::Build;
    assert_eq!(<builder::A as Build>::build(2000), 2000);
    assert_eq!(builder::B::build(2001), 2001);
}
