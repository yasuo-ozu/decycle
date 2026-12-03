//! A recursive call through a fully qualified, crate-rooted qself path
//! (`<A as crate::Loop>::step(..)`) is routed through the ranked engine, like `.step()` and
//! `Loop::step(..)`.
//!
//! `legacy_fixes.rs` covers the `self::Loop` qself form and the two-segment `Loop::step(..)`
//! path. The trait is declared at the file's top level, so `crate::Loop` resolves inside the
//! generated shadow module. It enters the module with `#[decycle] use crate::Loop;`.

use decycle::decycle;

#[decycle::announce::announce(announce = ::decycle::announce)]
pub trait Loop {
    fn step(&self, n: usize) -> usize;
}

#[decycle]
mod m {
    #[decycle]
    use crate::Loop;

    pub struct A;
    pub struct B;

    impl Loop for A
    where
        B: Loop,
    {
        fn step(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                <B as crate::Loop>::step(&B, n - 1) + 1
            }
        }
    }

    impl Loop for B
    where
        A: Loop,
    {
        fn step(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                <A as crate::Loop>::step(&A, n - 1) + 1
            }
        }
    }
}

#[test]
fn crate_qualified_qself_call_is_rewritten_and_unbounded() {
    use m::A;
    assert_eq!(A.step(2000), 2000);
}
