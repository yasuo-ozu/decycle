//! A type alias declared outside the module (`crate::aliases::L` for `crate::other::Leaf`) is not
//! visible to decycle. One bound names the alias and another the real path, so each part gets its
//! own forwarding impl of the ranked trait, and the two conflict (E0119). Write the type one way.
pub mod other {
    pub struct Leaf;
    impl crate::m::Loop for Leaf {
        fn step(&self, _n: u32) -> u32 {
            100
        }
    }
}

pub mod aliases {
    pub type L = crate::other::Leaf;
}

#[decycle::decycle]
pub mod m {
    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl<X: Loop, Y: Loop> Loop for (X, Y) {
        fn step(&self, n: u32) -> u32 {
            self.0.step(n) + self.1.step(n)
        }
    }

    impl Loop for A
    where
        (B, crate::aliases::L): Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 { 0 } else { (B, crate::other::Leaf).step(n - 1) + 1 }
        }
    }

    impl Loop for B
    where
        (A, crate::other::Leaf): Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 { 0 } else { (A, crate::other::Leaf).step(n - 1) + 1 }
        }
    }
}

fn main() {
    use m::Loop;
    let _ = m::A.step(3);
}
