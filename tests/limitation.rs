//! Runtime limits of the ranked engine. The compile-time rejections are in `tests/ui.rs`.
//!
//! Some cycles cannot register a re-entry fn, or run in bounded mode past `recurse_level`. They
//! compile, and fail closed at the floor with a clear panic. The panic must not poison the
//! registry: other cycles keep working on the same thread and on new threads. Each test checks
//! the panic message and that nothing is poisoned.
#![allow(dead_code)]

use decycle::decycle;

/// Extract a panic payload's message (`String` or `&str`).
fn panic_msg(e: Box<dyn std::any::Any + Send>) -> String {
    e.downcast_ref::<String>()
        .cloned()
        .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// A healthy cycle. It still works after each fail-closed panic, so the registry is not poisoned.
#[decycle(recurse_level = 1)]
mod mutual_l1 {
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
    {
        fn ca(&self, n: usize) -> usize {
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

/// A `Copy` marker type carried as a generic method argument, to force a per-instantiation key.
pub trait Name: Copy {
    const NAME: &'static str;
}
#[derive(Clone, Copy)]
pub struct X;
impl Name for X {
    const NAME: &'static str = "X";
}

// ---------------------------------------------------------------------------------------------
// The not-registered panic must not poison the registry. The lookup releases its borrow before
// it panics.
//
// `residual_trigger` runs: the caller's own `M` names the generic method's instantiation, so the
// cross edge is registered. `rankeater` below still fails closed: its generic method is reached
// from a non-generic caller, so nothing in scope can name the type argument.
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 1)]
mod residual_trigger {
    #[decycle]
    pub trait Gn {
        fn gn<M: crate::Name>(&self, m: M, n: usize) -> &'static str;
    }
    pub struct P;
    pub struct Q;
    impl Gn for P
    where
        Q: Gn,
    {
        fn gn<M: crate::Name>(&self, m: M, n: usize) -> &'static str {
            if n == 0 {
                M::NAME
            } else {
                Q.gn(m, n - 1)
            }
        }
    }
    impl Gn for Q
    where
        P: Gn,
    {
        fn gn<M: crate::Name>(&self, m: M, n: usize) -> &'static str {
            if n == 0 {
                M::NAME
            } else {
                P.gn(m, n - 1)
            }
        }
    }
}

#[test]
fn residual_panic_is_isolated() {
    use mutual_l1::Ca;
    use rankeater::TrA;
    use residual_trigger::Gn;
    assert_eq!(mutual_l1::A.ca(500), 500);
    // The caller names the instantiation, so this is registered.
    assert_eq!(residual_trigger::P.gn(X, 5), "X");
    // `bg::<u8>` is reached from the non-generic `a`, so its floor fails closed.
    let e = std::panic::catch_unwind(|| rankeater::A0.a(5)).unwrap_err();
    assert!(
        panic_msg(e).contains("re-entry fn not registered"),
        "expected the actionable not-registered panic"
    );
    assert_eq!(mutual_l1::A.ca(500), 500);
    let fresh = std::thread::spawn(|| {
        use mutual_l1::Ca;
        mutual_l1::A.ca(500)
    })
    .join()
    .unwrap();
    assert_eq!(fresh, 500);
}

// ---------------------------------------------------------------------------------------------
// A generic sibling method (`bg`) first reached at the floor, with no earlier frame of the same
// instantiation, panics cleanly and stays isolated.
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 3)]
mod rankeater {
    #[decycle]
    pub trait TrA {
        fn a(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait TrB {
        fn bg<M: Default>(&self, n: usize) -> usize;
    }
    pub struct A0;
    pub struct B0;
    impl TrA for A0
    where
        A0: TrA,
        B0: TrB,
    {
        fn a(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else if n % 3 == 0 {
                B0.bg::<u8>(n - 1) + 1
            } else {
                A0.a(n - 1) + 1
            }
        }
    }
    impl TrB for B0
    where
        A0: TrA,
    {
        fn bg<M: Default>(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A0.a(n - 1) + 1
            }
        }
    }
}

#[test]
fn rank_eater_panics_clean_and_isolated() {
    use mutual_l1::Ca;
    use rankeater::TrA;
    // a(5)@r3 -> a(4)@r2 -> a(3)@r1 -> bg::<u8>(2) at the floor, no bg frame ran yet.
    let e = std::panic::catch_unwind(|| rankeater::A0.a(5)).unwrap_err();
    assert!(
        panic_msg(e).contains("re-entry fn not registered"),
        "expected the actionable not-registered panic"
    );
    // No poison: the same module keeps working, a good input heals the bad one, and an
    // unrelated cycle is unaffected.
    assert_eq!(rankeater::A0.a(4), 4);
    assert_eq!(rankeater::A0.a(5), 5);
    assert_eq!(rankeater::A0.a(3000), 3000);
    assert_eq!(mutual_l1::A.ca(500), 500);
}

// ---------------------------------------------------------------------------------------------
// A cyclic bound on a bare type param (`impl<T: Cb> Ca for Wrap<T>`). The ranked frame cannot
// prove `Self: Ca`, so it skips registration but must still compile. Calls that stay above the
// floor work. A floor crossing gives the isolated panic.
// ---------------------------------------------------------------------------------------------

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
    impl Ca for Leaf {
        fn ca(&self, _n: usize) -> usize {
            0
        }
    }
    impl Cb for Leaf {
        fn cb(&self, _n: usize) -> usize {
            0
        }
    }
}

#[test]
fn bare_param_bound_compiles_and_fails_closed() {
    use bareparam::Ca;
    use mutual_l1::Ca as _;
    let v = bareparam::Wrap(bareparam::Wrap(bareparam::Leaf));
    assert_eq!(v.ca(0), 0);
    let e = std::panic::catch_unwind(|| {
        use bareparam::Ca;
        bareparam::Wrap(bareparam::Wrap(bareparam::Leaf)).ca(50)
    })
    .unwrap_err();
    assert!(
        panic_msg(e).contains("re-entry fn not registered"),
        "expected the actionable not-registered panic"
    );
    assert_eq!(mutual_l1::A.ca(500), 500);
}

// ---------------------------------------------------------------------------------------------
// Each impl has a different side bound that names `Self` (`Self: Send` on `A`, `Self: Sync` on
// `B`). The ranked engine does not carry these to the other impl, so a deep crossing fails
// closed. Side bounds on `T` are carried and run past the floor (see `unbounded_reentry.rs`).
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 3)]
mod hetero_side_bounds {
    #[decycle]
    pub trait Ca {
        fn ca(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }
    pub struct A<T>(pub T);
    pub struct B<T>(pub T);

    impl<T: Clone> Ca for A<T>
    where
        B<T>: Cb,
        Self: Send,
    {
        fn ca(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                B(self.0.clone()).cb(n - 1) + 1
            }
        }
    }
    impl<T: Default> Cb for B<T>
    where
        A<T>: Ca,
        Self: Sync,
    {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A(T::default()).ca(n - 1) + 1
            }
        }
    }
}

#[test]
fn hetero_side_bounds_deep_fails_closed() {
    use hetero_side_bounds::Ca;
    let e = std::panic::catch_unwind(|| hetero_side_bounds::A(1i32).ca(50)).unwrap_err();
    assert!(
        panic_msg(e).contains("re-entry fn not registered"),
        "expected the actionable not-registered panic"
    );
    // Not poisoned: an unrelated cycle keeps working.
    use mutual_l1::Ca as _;
    assert_eq!(mutual_l1::A.ca(500), 500);
}

// ---------------------------------------------------------------------------------------------
// Bounded mode (`support_infinite_cycle = false`) has no registry. A call past `recurse_level`
// hits the leaf's `unimplemented!("decycle: cycle limit reached")`.
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 2, support_infinite_cycle = false)]
mod bounded_past_limit {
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
    {
        fn ca(&self, n: usize) -> usize {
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
fn bounded_mode_past_limit_panics_with_documented_message() {
    use bounded_past_limit::Ca;
    // Within recurse_level: no floor crossing, no panic.
    assert_eq!(bounded_past_limit::A.ca(0), 0);
    // Past recurse_level: hits the fixed-depth leaf's `unimplemented!`.
    let e = std::panic::catch_unwind(|| bounded_past_limit::A.ca(50)).unwrap_err();
    assert!(
        panic_msg(e).contains("decycle: cycle limit reached"),
        "expected the documented bounded-mode panic message"
    );
}
