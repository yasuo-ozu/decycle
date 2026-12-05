//! Regression tests for three unsoundness classes.
//!
//! The first two tests use closures, so they hit the closure-key rejection and never reach a
//! floor. `tests/scope_guard_pin.rs` covers the floor with named block-local types instead.
//!
//! The last two fail only under miri:
//!
//! ```text
//! cargo +nightly miri test --test ub_regressions
//! ```

// Cycle members are reached through their generated ranked/terminator variants.
#![allow(dead_code)]

use decycle::decycle;
use std::cell::{Cell, RefCell};

// =================================================================================================
// Class A: ranked re-entry registry key collision.
//
// The registry key is the marker's `type_name` plus a size+align fingerprint. Two closures in one
// function have the same `type_name`, so two closures with the same layout would share one slot.
// If the body starts a second descent with the other closure, the floor could call the wrong
// closure, with no `unsafe` and at the default `recurse_level`. If one closure captures a `usize`
// and the other a `&'static usize`, that segfaults, so that form is not a test.
// =================================================================================================

thread_local! {
    /// Re-entrancy guard so the nested descent runs exactly once.
    static IN_HOOK: Cell<bool> = const { Cell::new(false) };
    /// A callback run from inside the cycle body. It starts a second descent during the first.
    static HOOK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Called from inside the cyclic method body.
pub fn hook() {
    if IN_HOOK.with(|c| c.get()) {
        return;
    }
    IN_HOOK.with(|c| c.set(true));
    // Take the hook out so a re-entrant call cannot borrow the `RefCell` twice.
    let h = HOOK.with(|s| s.borrow_mut().take());
    if let Some(h) = &h {
        h();
    }
    HOOK.with(|s| *s.borrow_mut() = h);
    IN_HOOK.with(|c| c.set(false));
}

#[decycle]
mod collide {
    #[decycle]
    pub trait Fold {
        fn fold(&self, f: impl Fn(usize) -> usize, n: usize) -> usize;
    }
    pub struct A;
    impl Fold for A
    where
        A: Fold,
    {
        fn fold(&self, f: impl Fn(usize) -> usize, n: usize) -> usize {
            if n == 0 {
                f(0)
            } else {
                // Starts a second descent with another closure of the same layout.
                crate::hook();
                A.fold(f, n - 1) + 1
            }
        }
    }
}

/// Runs a descent that could call the wrong closure and accepts only correct outcomes: decycle
/// refuses the input (today, because the key holds an anonymous type) or panics fail-closed, or
/// it returns `expected`. Any other value means the wrong closure ran. So the tests keep their
/// meaning if the closure rejection is ever relaxed.
///
/// Each closure computes a value only it can produce, so a wrong value names the closure that ran.
#[track_caller]
fn assert_no_wrong_closure_dispatch<F>(what: &str, run: F, expected: usize, wrong: &str)
where
    F: FnOnce() -> usize + std::panic::UnwindSafe,
{
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let outcome = std::panic::catch_unwind(run);
    std::panic::set_hook(prev);

    match outcome {
        Err(e) => {
            let msg = e
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            assert!(
                msg.contains("anonymous type") || msg.contains("re-entry fn not registered"),
                "{what}: expected either the unencodable-key rejection or the documented \
                 fail-closed panic, got: {msg}"
            );
        }
        Ok(v) => assert_eq!(
            v, expected,
            "{what}: the floor dispatched to the WRONG closure — got {v}, which is {wrong}. \
             The re-entry key failed to separate two closures that share a `type_name` and a \
             layout."
        ),
    }
}

#[test]
fn colliding_closure_key_never_dispatches_the_wrong_fn() {
    use collide::Fold;
    // `c_add` and `c_mul` share a `type_name` and a layout, so they map to one registry slot.
    // The hook starts a descent with `c_mul` in the middle of the `c_add` descent. Depth 30
    // crosses the default floor of 10.
    //
    // c_add: f(0) = 7, then 30 frames add 1  => 37
    // c_mul: f(0) = 100_000, then 30 frames  => 100_030
    let add: usize = 7;
    let c_add = move |v: usize| v + add;
    let mul: usize = 3;
    let c_mul = move |v: usize| v * mul + 100_000;
    HOOK.with(|s| {
        *s.borrow_mut() = Some(Box::new(move || {
            let _ = collide::A.fold(c_mul, 12);
        }))
    });
    assert_no_wrong_closure_dispatch(
        "nested descent with a layout-colliding closure",
        move || collide::A.fold(c_add, 30),
        37,
        "`c_mul`'s body (v * 3 + 100_000) running on `c_add`'s environment",
    );
    HOOK.with(|s| *s.borrow_mut() = None);
}

#[decycle(recurse_level = 1)]
mod stale {
    #[decycle]
    pub trait Fold {
        fn fold(&self, f: impl Fn(usize) -> usize, n: usize) -> usize;
    }
    pub struct A;
    pub struct B;
    impl Fold for A
    where
        B: Fold,
    {
        fn fold(&self, f: impl Fn(usize) -> usize, n: usize) -> usize {
            if n == 0 {
                f(0)
            } else {
                B.fold(f, n - 1) + 1
            }
        }
    }
    impl Fold for B
    where
        A: Fold,
    {
        fn fold(&self, f: impl Fn(usize) -> usize, n: usize) -> usize {
            if n == 0 {
                f(0)
            } else {
                A.fold(f, n - 1) + 1
            }
        }
    }
}

/// Class A, leftover entry: an entry left by a descent that hit the fail-closed panic must not be
/// used by a later, unrelated call. The fail-closed check only tests that a key is present, not
/// that it is correct.
///
/// Still open for named types. Entries outlive their frame on purpose: "prime once" in
/// `tests/bareparam_reentry.rs` and "a good input heals the bad one" in
/// `tests/limitation.rs::rank_eater_panics_clean_and_isolated` need that. So the flaw is the key.
/// `type_name` plus size+align is not unique for named types either (two `struct S` in different
/// blocks of one fn, or two versions of one crate). Such a key passes `key_is_nameable`, and a
/// leftover entry under it can still call the wrong fn at the default `recurse_level`. `TypeId`
/// needs `'static`, and LLVM can merge fn addresses, so neither is a usable key. The fix needs a
/// choice: keep prime-once and healing, or remove entries on frame exit and take the fail-closed
/// panic instead.
#[test]
fn leftover_closure_entry_never_dispatches_the_wrong_fn() {
    use stale::Fold;
    // `c_mul`'s descent registers the shared slot, then hits the fail-closed panic and leaves its
    // entry behind. A later call with `c_add` must not use it.
    //
    // c_add: f(0) = 7, then 5 frames add 1 => 12
    // c_mul: f(0) = 100_000, then 5 frames => 100_005
    let mul: usize = 3;
    let c_mul = move |v: usize| v * mul + 100_000;
    let add: usize = 7;
    let c_add = move |v: usize| v + add;

    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let _ = std::panic::catch_unwind(move || stale::B.fold(c_mul, 5));
    std::panic::set_hook(prev);

    assert_no_wrong_closure_dispatch(
        "later call after a panicked descent left its registration behind",
        move || stale::A.fold(c_add, 5),
        12,
        "`c_mul`'s body (v * 3 + 100_000), resurrected from the stale entry",
    );
}

// =================================================================================================
// Class B: a floor crossing must keep the re-entry fn pointer's provenance.
//
// The registry must store the re-entry fn as a pointer, not a `usize`. A fn pointer cast through
// an integer and transmuted back has no provenance, and calling it is UB, even under
// `-Zmiri-permissive-provenance`. Depth 12 with the default floor of 10 crosses the floor once.
// =================================================================================================

#[decycle]
mod floor {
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

/// Under miri, a regression reports "pointer not dereferenceable: .. it has no provenance".
#[test]
fn floor_crossing_preserves_fn_pointer_provenance() {
    use floor::Ca;
    assert_eq!(floor::A.ca(12), 12);
}

// =================================================================================================
// Class C: a structural `&dyn Fn(&Self)` argument must not be transmuted.
//
// `dyn Fn(&A) -> i64` and `dyn Fn(&ATerm) -> i64` are different traits, so a transmuted trait
// object keeps the wrong vtable. Both have the same size, so `__DecycleSizeGuard` cannot catch
// it. The argument is wrapped in a new closure that casts at call time:
//
// ```text
// let adapter = |t: &Term| f(cast::<Term, Natural>(t));
// callee(&adapter)
// ```
//
// The plain `fn(&Self)` pointer cast is ABI-compatible. It is tested too, to keep it that way.
// =================================================================================================

#[decycle(structural)]
mod dyn_arg {
    #[decycle]
    pub trait Vis {
        fn apply(&self, f: fn(&Self) -> i64) -> i64;
        fn apply_dyn(&self, f: &dyn Fn(&Self) -> i64) -> i64;
    }
    pub struct A(pub i64);
    pub struct B(pub i64);
    impl Vis for A
    where
        B: Vis,
    {
        fn apply(&self, f: fn(&Self) -> i64) -> i64 {
            f(self)
        }
        fn apply_dyn(&self, f: &dyn Fn(&Self) -> i64) -> i64 {
            f(self)
        }
    }
    impl Vis for B
    where
        A: Vis,
    {
        fn apply(&self, f: fn(&Self) -> i64) -> i64 {
            f(self)
        }
        fn apply_dyn(&self, f: &dyn Fn(&Self) -> i64) -> i64 {
            f(self)
        }
    }
}

/// Under miri, a regression reports "wrong trait in wide pointer vtable".
#[test]
fn dyn_fn_self_arg_keeps_a_valid_vtable() {
    use dyn_arg::Vis;
    assert_eq!(dyn_arg::A(3).apply(|x| x.0 * 2), 6);
    // The `dyn` form needs the closure wrapper.
    assert_eq!(dyn_arg::B(5).apply_dyn(&|x| x.0 + 1), 6);
}
