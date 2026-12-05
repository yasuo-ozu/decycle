//! Pins the generated re-entry scope guard, which nothing else in the suite tests.
//!
//! The ranked method prologue opens a `__reentry::scope()` and binds it to a named nonce ident
//! (`let #scope_guard = ..` in `decycle-impl/src/ranked/finalize.rs`). Holding it for the rest of
//! the body makes a registration last as long as its descent: when the guard drops, each entry
//! the scope displaced is restored. `let _ = ..` would drop it at once and also silence its
//! `#[must_use]`. To check that this test still bites, make that change: the test must fail.
//!
//! It uses named block-local types, not closures, because `assert_key_encodable` rejects any key
//! with `{{closure}}` before registration. Two `struct S` in different blocks of one fn both
//! render `<crate>::<fn>::S` and have the same layout, so they share one registry slot.

#![allow(dead_code)]

use decycle::decycle;
use std::cell::{Cell, RefCell};

pub trait Op: Copy {
    fn call(&self, v: usize) -> usize;
}

thread_local! {
    static IN_HOOK: Cell<bool> = const { Cell::new(false) };
    static HOOK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Runs the installed hook once, guarded against re-entry. It is called in the middle of a cyclic
/// method body, so its nested descent starts after this frame's prologue has registered.
pub fn hook() {
    if IN_HOOK.with(|c| c.get()) {
        return;
    }
    IN_HOOK.with(|c| c.set(true));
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
        fn fold<F: crate::Op>(&self, f: F, n: usize) -> usize;
    }

    pub struct A;

    impl Fold for A
    where
        A: Fold,
    {
        fn fold<F: crate::Op>(&self, f: F, n: usize) -> usize {
            if n == 0 {
                f.call(0)
            } else {
                // A nested descent partway through the body. Without the scope guard it puts the
                // inner `S` in the shared slot and never restores the outer one.
                crate::hook();
                A.fold(f, n - 1) + 1
            }
        }
    }
}

#[test]
fn nested_descent_does_not_steal_the_outer_frames_registration() {
    use collide::Fold;

    // Inner `S`: drives the nested descent from inside the outer body.
    {
        #[derive(Clone, Copy)]
        struct S(usize);
        impl Op for S {
            fn call(&self, v: usize) -> usize {
                v * 3 + 100_000
            }
        }
        let inner = S(3);
        HOOK.with(|s| {
            *s.borrow_mut() = Some(Box::new(move || {
                let _ = collide::A.fold(inner, 12);
            }))
        });
    }

    // Outer `S`: same name, same layout, hence the same registry key as the inner one.
    let got = {
        #[derive(Clone, Copy)]
        struct S(usize);
        impl Op for S {
            fn call(&self, v: usize) -> usize {
                v + 7
            }
        }
        // Both render the same. If that ever changes, the test no longer makes a collision and
        // must be rewritten, not deleted.
        assert!(
            std::any::type_name::<S>().ends_with("::S"),
            "expected a block-local named type, got {}",
            std::any::type_name::<S>()
        );
        collide::A.fold(S(7), 30)
    };
    HOOK.with(|s| *s.borrow_mut() = None);

    // 30 recursion levels each add 1, and the floor runs the OUTER `S` (0 + 7).
    assert_eq!(
        got, 37,
        "the floor dispatched the nested descent's instantiation instead of this frame's"
    );
}
