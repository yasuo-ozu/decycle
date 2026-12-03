//! A wrapped bound's part that names an own type by its path, in a wrapper the module implements:
//! the module's `impl<X: Loop, Y: Loop> Loop for (X, Y)` demands `Loop` of both elements, so the
//! peel keeps `crate::m::C: Loop` beside the edge `B: Loop`, and that premise is the opt-out. `C`'s
//! impl leads back to `A`, so it overflows; the error is at the part.
#[decycle::decycle(module = crate::m)]
pub mod m {
    #[decycle]
    pub trait Loop { fn step(&self, n: u32) -> u32; }
    pub struct A; pub struct B; pub struct C;
    impl<X: Loop, Y: Loop> Loop for (X, Y) {
        fn step(&self, n: u32) -> u32 { self.0.step(n) + self.1.step(n) }
    }
    impl Loop for A where (B, crate::m::C): Loop {
        fn step(&self, n: u32) -> u32 { if n == 0 { 0 } else { (B, C).step(n - 1) + 1 } }
    }
    impl Loop for B where A: Loop { fn step(&self, n: u32) -> u32 { A.step(n) } }
    impl Loop for C where A: Loop { fn step(&self, n: u32) -> u32 { A.step(n) } }
}

fn main() {
    use m::Loop;
    assert_eq!(m::A.step(3), 7);
}
