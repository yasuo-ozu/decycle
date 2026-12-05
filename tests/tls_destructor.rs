//! Pins that the re-entry registry tolerates thread-local destructors.
//!
//! The registry is a `thread_local!`. A decycled call from another thread-local's `Drop` can run
//! after the registry is gone for that thread. `LocalKey::with` panics then, and a panic out of a
//! TLS destructor aborts the process. So every registry access (`register`, `lookup`,
//! `Registration::drop`) uses `try_with` and falls back to the normal fail-closed panic.
//!
//! Destructors run in reverse order of initialization. The thread below touches `BOMB` first and
//! makes its decycled call second, so the registry is destroyed first. This order is not
//! guaranteed, so the test accepts either outcome. It checks that the destructor finished and
//! the process survived.

use decycle::decycle;
use std::sync::atomic::{AtomicUsize, Ordering};

/// 0 = destructor never ran, 1 = call returned, 2 = call panicked and was contained.
static OUTCOME: AtomicUsize = AtomicUsize::new(0);

/// The panic message, when the destructor's call panicked.
static MESSAGE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

#[decycle]
mod m {
    #[decycle]
    pub trait Ev {
        fn ev(&self, n: usize) -> usize;
    }

    pub struct A;
    pub struct B;

    impl Ev for A
    where
        B: Ev,
    {
        fn ev(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                B.ev(n - 1) + 1
            }
        }
    }

    impl Ev for B
    where
        A: Ev,
    {
        fn ev(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A.ev(n - 1) + 1
            }
        }
    }
}

struct Bomb;

impl Drop for Bomb {
    fn drop(&mut self) {
        // Depth 30 is past the default `recurse_level = 10`, so this does a real registry lookup.
        let r = std::panic::catch_unwind(|| {
            use m::Ev;
            m::A.ev(30)
        });
        match r {
            Ok(_) => OUTCOME.store(1, Ordering::SeqCst),
            Err(e) => {
                let msg = e
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                *MESSAGE.lock().unwrap() = msg;
                OUTCOME.store(2, Ordering::SeqCst);
            }
        }
    }
}

thread_local! {
    static BOMB: Bomb = const { Bomb };
}

#[test]
fn decycled_call_from_a_tls_destructor_does_not_abort() {
    let h = std::thread::spawn(|| {
        use m::Ev;
        // Initialise BOMB first so its destructor runs *after* the registry's.
        BOMB.with(|_| {});
        // Now initialise the registry, by making an ordinary call that crosses the floor.
        assert_eq!(m::A.ev(30), 30);
    });
    h.join().expect("worker thread panicked");

    // Reaching this line is most of the point: an escaped destructor panic aborts the process.
    let outcome = OUTCOME.load(Ordering::SeqCst);
    let msg = MESSAGE.lock().unwrap().clone();
    assert_ne!(outcome, 0, "the thread-local destructor never ran");

    // The registry is already gone, so the call fails closed. It must fail with decycle's
    // message: `with` instead of `try_with` would give std's `AccessError`.
    if outcome == 2 {
        assert!(
            msg.contains("decycle: re-entry fn not registered"),
            "expected decycle's fail-closed panic from a torn-down registry, got: {msg}"
        );
    }
}
