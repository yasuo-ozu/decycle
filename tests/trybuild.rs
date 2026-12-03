//! Two tests, because they fail in different ways.
//!
//! `ui_pass` compiles programs that must build. It has no `.stderr` snapshot, so a new rustc
//! cannot make it drift, and a failure is a real regression. It is a normal test, so the required
//! CI job runs it. `tests/ui/pass/value_generic_no_growth.rs` is the only guard against false
//! positives of the growth heuristic.
//!
//! `ui_compile_fail` compares diagnostics with blessed `.stderr` files, which depend on the rustc
//! version. It is `#[ignore]`d, and a CI job runs it with `--ignored` on a pinned toolchain.
//!
//! Run it locally with the toolchain pinned in `.github/workflows/ci.yml`:
//!
//! ```text
//! cargo +1.96.0 test --test trybuild -- --ignored
//! ```
//!
//! To re-bless after an intended diagnostic change:
//!
//! ```text
//! TRYBUILD=overwrite cargo +1.96.0 test --test trybuild -- --ignored
//! ```
//!
//! The pinned toolchain uses only the old trait solver. The `ranked_floor_by_elimination*.rs`
//! snapshots must also hold on nightly, which uses the next-generation solver. Check them by hand:
//!
//! ```text
//! cargo +nightly test --test trybuild -- --ignored ui_compile_fail trybuild=ranked_floor_by_elimination
//! ```

#[test]
fn ui_pass() {
    let t = trybuild::TestCases::new();
    // A return-`impl Trait` shape that aborts with `support_infinite_cycle` on must still compile
    // with it off, since the abort only runs in that mode.
    t.pass("tests/ui/pass/*.rs");
}

#[test]
#[ignore = "snapshot-sensitive; run on the pinned toolchain via the `ui` CI job or `-- --ignored`"]
fn ui_compile_fail() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/*.rs");
}
