//! Ranking a projection obligation through the `also_rank` hook.
//!
//! `alsorank_bridge::also_rank_projection_demo!()` builds `FinalizeArgs` in code, without the
//! `#[decycle]` attribute. Its two-member cycle has a cross-edge obligation that is a projection
//! (`<G as EmptyGroup>::Fill<B>`, with `Fill<B> = Group<B>`). `also_rank` has one `normalize`
//! pair that rewrites it to `Group<B>`, and one `foreign_impls` entry
//! (`impl Cb for Group<B> where B: Cb`) added to the ranked set. Without `also_rank`, no impl
//! matches the projection, so the edge is not registered and a call past the floor panics. With
//! it, the whole `A -> Group<B> -> B -> A` cycle is registered, and this test runs to depth 4000,
//! far past `recurse_level: 1`.

// `finalize`'s output assumes it sits one module deep, as in a real `#[decycle] mod cycle`:
// `shadowing_module`'s `use super::super::*;` reaches whatever contains `cycle`.
mod cycle {
    alsorank_bridge::also_rank_projection_demo!();
}
use cycle::{Ca, Cb, Group, A, B};

#[test]
fn projection_cross_edge_compiles_and_runs_unbounded() {
    // Each step adds 1 to the base case 0, so a fully connected cycle returns `n`.
    assert_eq!(A.ca(4000), 4000);
    assert_eq!(B.cb(4001), 4001);
    // Call the added foreign impl directly too.
    assert_eq!(Group(B).cb(3000), 3000);
}
