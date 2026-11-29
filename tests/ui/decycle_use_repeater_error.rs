//! A trait announced with a `repeater` carries what the repeater cannot (here the relative trait
//! path `Base`) as errors in its table, and announce does not report them at the definition.
//! `#[decycle] use` reports them at the `use`, in the user's crate.
decycle::announce::define_repeater!(crate::__repeater);

pub mod d {
    pub trait Base {}

    #[decycle::announce::announce(announce = ::decycle::announce, repeater = crate::__repeater)]
    pub trait Tr<T: Base> {
        fn tr(&self, t: T, depth: usize) -> usize;
    }
}

#[decycle::decycle]
mod m {
    #[decycle]
    use crate::d::Tr;

    pub struct A;
    impl Tr<u8> for A {
        fn tr(&self, _t: u8, depth: usize) -> usize {
            depth
        }
    }
}

fn main() {}
