//! A wrapped bound's part that names an own type by its path, in a wrapper the module does not
//! implement: the ranked engine re-targets `(B, crate::m::C): Loop` at the member `B` alone and
//! keeps no bound on the rest (what the tuple's impl demands of it is that impl's business), so
//! there is no opt-out bound to report. The body's own call on `C` is then pinned by no bound of
//! the impl: it is ambiguous between the floor and its decoy twin (`E0283`), not a run-time panic
//! past the floor. Writing `C` bare makes it part of the cycle;
//! `module_absolute_bound_own_wrapper.rs` is the same bound in a wrapper the module implements.
#[decycle::decycle(module = crate::m)]
pub mod m {
    #[decycle]
    pub trait Loop { fn step(&self, n: u32) -> u32; }
    pub struct A; pub struct B; pub struct C;
    impl Loop for A where (B, crate::m::C): Loop {
        fn step(&self, n: u32) -> u32 { if n == 0 { 0 } else { B.step(n - 1) + C.step(n - 1) + 1 } }
    }
    impl Loop for B where A: Loop { fn step(&self, n: u32) -> u32 { A.step(n) } }
    impl Loop for C where A: Loop { fn step(&self, n: u32) -> u32 { A.step(n) } }
}

fn main() {
    use m::Loop;
    assert_eq!(m::A.step(3), 7);
}
