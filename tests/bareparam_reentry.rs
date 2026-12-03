//! A bare-param cyclic bound (`impl<T: Cb> Ca for Wrap<T>` and its mirror) registers its re-entry
//! fn from the final delegating impl.
//!
//! No ranked frame can register `Wrap<Leaf>`'s own `Self: Cb`. Its rank-0 floor is reached only as
//! a cross edge from another type's step: here the outer `Wrap<Wrap<Leaf>>` takes one step at
//! `recurse_level = 1` and needs `Wrap<Leaf>: CbRanked<()>`. The delegating impl is outside the
//! rank rewrite, where `Self: Cb` is assumed, so it can register. Entering `Wrap<Leaf>` once
//! through `Cb` (priming) registers it, and each re-entry registers it again on the way down. The
//! outer wrapper then runs unbounded.

use decycle::decycle;

#[decycle(recurse_level = 1)]
mod bareparam {
    #[decycle]
    pub trait Ca {
        fn ca(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }
    pub struct Wrap<T>(pub T);
    pub struct Leaf;

    // The bare-param wrapper under test, like a wrapper macro's container shim
    // `impl<T: __ParseDyn> __ParseDyn for Vec<T>`.
    impl<T: Cb> Ca for Wrap<T> {
        fn ca(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                self.0.cb(n - 1) + 1
            }
        }
    }
    impl<T: Ca> Cb for Wrap<T> {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                self.0.ca(n - 1) + 1
            }
        }
    }

    // A non-cyclic base case that returns `n` unchanged, so the result can be checked exactly.
    impl Ca for Leaf {
        fn ca(&self, n: usize) -> usize {
            n
        }
    }
    impl Cb for Leaf {
        fn cb(&self, n: usize) -> usize {
            n
        }
    }
}

#[test]
fn bareparam_wrap_reentry_is_unbounded_once_primed() {
    use bareparam::{Ca, Cb};

    // Prime `Wrap<Leaf>` by entering it through the original `Cb` trait. This runs the
    // registration under test. Also prime `Leaf` (an ordinary registration): its floor is reached
    // at rank 0 too, since `Wrap<Leaf>` uses the whole `recurse_level = 1` budget in one step.
    assert_eq!(bareparam::Wrap(bareparam::Leaf).cb(0), 0);
    assert_eq!(bareparam::Leaf.ca(0), 0);
    assert_eq!(bareparam::Leaf.cb(0), 0);

    // Drive the outer `Wrap<Wrap<Leaf>>` well past `recurse_level = 1`. Its one step needs
    // `Wrap<Leaf>`'s own floor, which priming registered, so it runs unbounded instead of
    // panicking with "re-entry fn not registered". `Leaf` returns `n`, so the result is `n`.
    let v = bareparam::Wrap(bareparam::Wrap(bareparam::Leaf));
    for n in [0usize, 1, 2, 50, 2000] {
        assert_eq!(
            v.ca(n),
            n,
            "unbounded descent must still compute correctly at n={n}"
        );
    }
}
