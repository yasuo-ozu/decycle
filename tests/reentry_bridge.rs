//! The `__reentry` bridge surface. A hand-built `(marker, fingerprint)` key registered with
//! `register` is found by the same `lookup` a generated floor does. Registration is idempotent and
//! per instantiation. The FNV fold constants are locked.

// Registry values are fn addresses stored as `*const ()`, as the macro emits them
// (`Re::<..> as *const ()`). A `usize` would strip provenance and make the floor's call UB, so
// the pointer cast is part of what is tested.
//
// `register` records what it displaced in the innermost open `scope()`. Closing the scope
// restores those entries. The generated prologue opens one scope per frame.

use decycle::__reentry::{fp_fold, fp_fold_word, lookup, register, scope, FP_SEED};

/// A marker ZST of the same shape `emit_reentry_items` makes. The key is the `type_name` string
/// plus the layout fingerprint, so a hand-written marker works like a generated one.
struct HandMk<S: ?Sized>(core::marker::PhantomData<*const S>);

struct MemberA(#[allow(dead_code)] u64);
struct MemberB(#[allow(dead_code)] u8);

fn reentry_a(n: u32) -> u32 {
    n + 1
}
fn reentry_b(n: u32) -> u32 {
    n + 2
}

/// The fingerprint with no trait or method generics: the seed folded once with the target's
/// layout, as `fingerprint_expr(_, target, false, <no trait generics>, &[], Some(<empty>))`.
fn fp_of<T>() -> u64 {
    fp_fold(
        FP_SEED,
        core::mem::size_of::<T>(),
        core::mem::align_of::<T>(),
    )
}

/// Calls a looked-up entry the way a generated floor does: transmute to the fn type and call.
///
/// The tests check behavior, not pointer identity. Rust does not promise a fn a stable address
/// (miri gives different addresses for repeated casts), so the tests check that the right fn runs.
fn call(p: *const (), n: u32) -> u32 {
    unsafe { core::mem::transmute::<*const (), fn(u32) -> u32>(p)(n) }
}

#[test]
fn hand_key_round_trips_through_floor_lookup() {
    register::<HandMk<MemberA>>(fp_of::<MemberA>(), reentry_a as *const ());
    register::<HandMk<MemberB>>(fp_of::<MemberB>(), reentry_b as *const ());
    // The floor's exact call shape: lookup::<Mk<Target>>(fp), transmuted and called.
    let fa = unsafe {
        core::mem::transmute::<*const (), fn(u32) -> u32>(lookup::<HandMk<MemberA>>(
            fp_of::<MemberA>(),
        ))
    };
    let fb = unsafe {
        core::mem::transmute::<*const (), fn(u32) -> u32>(lookup::<HandMk<MemberB>>(
            fp_of::<MemberB>(),
        ))
    };
    assert_eq!(fa(41), 42);
    assert_eq!(fb(40), 42);
}

#[test]
fn registration_is_idempotent_and_per_instantiation() {
    // `register_all_members` may run on every facade entry. Same key and fn, so it is harmless.
    register::<HandMk<MemberA>>(fp_of::<MemberA>(), reentry_a as *const ());
    register::<HandMk<MemberA>>(fp_of::<MemberA>(), reentry_a as *const ());
    assert_eq!(call(lookup::<HandMk<MemberA>>(fp_of::<MemberA>()), 41), 42);
    // Instantiations with the same layout (equal fp) do not collide: the marker's `type_name`
    // differs.
    struct SameLayoutAsA(#[allow(dead_code)] u64);
    register::<HandMk<SameLayoutAsA>>(fp_of::<SameLayoutAsA>(), reentry_b as *const ());
    assert_eq!(fp_of::<MemberA>(), fp_of::<SameLayoutAsA>());
    assert_eq!(call(lookup::<HandMk<MemberA>>(fp_of::<MemberA>()), 41), 42);
    assert_eq!(
        call(
            lookup::<HandMk<SameLayoutAsA>>(fp_of::<SameLayoutAsA>()),
            40
        ),
        42
    );
}

/// An inner registration of the same key shadows the outer one only while its guard lives. So a
/// nested or panicked descent does not leave the wrong fn for the floor.
#[test]
fn registration_is_frame_scoped_and_restores_on_drop() {
    struct Solo(#[allow(dead_code)] u64);
    let fp = fp_of::<Solo>();

    let _outer = scope();
    register::<HandMk<Solo>>(fp, reentry_a as *const ());
    assert_eq!(call(lookup::<HandMk<Solo>>(fp), 41), 42);
    {
        let _inner = scope();
        register::<HandMk<Solo>>(fp, reentry_b as *const ());
        assert_eq!(call(lookup::<HandMk<Solo>>(fp), 40), 42);
    }
    // Inner scope closed => the outer frame's entry is back, not the inner one.
    assert_eq!(call(lookup::<HandMk<Solo>>(fp), 41), 42);
}

/// Only shadowing is scoped. A registration that created its slot outlives the frame on purpose:
/// bare-param cycles are "unbounded once primed" (`tests/bareparam_reentry.rs`), and after a
/// fail-closed panic a later good call succeeds (`tests/limitation.rs`).
#[test]
fn a_created_registration_outlives_its_frame() {
    struct Primed(#[allow(dead_code)] u32);
    let fp = fp_of::<Primed>();
    {
        let _g = scope();
        register::<HandMk<Primed>>(fp, reentry_a as *const ());
        assert_eq!(call(lookup::<HandMk<Primed>>(fp), 41), 42);
    }
    // Scope closed, but nothing was displaced, so the priming entry stays.
    assert_eq!(
        call(lookup::<HandMk<Primed>>(fp), 41),
        42,
        "a priming registration must survive its frame",
    );
}

#[test]
fn fnv_fold_constants_locked() {
    const FP_PRIME: u64 = 0x100000001b3;
    assert_eq!(FP_SEED, 0xcbf29ce484222325);
    let acc = (FP_SEED ^ 8).wrapping_mul(FP_PRIME);
    assert_eq!(fp_fold(FP_SEED, 8, 8), (acc ^ 8).wrapping_mul(FP_PRIME));
    assert_eq!(
        fp_fold_word(FP_SEED, 7),
        (FP_SEED ^ 7).wrapping_mul(FP_PRIME)
    );
    assert_ne!(fp_fold(FP_SEED, 8, 8), fp_fold(FP_SEED, 16, 8));
}
