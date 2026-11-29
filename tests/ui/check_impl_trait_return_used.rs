//! A trait that fails `decycle::check` is still announced: the check reports at the definition, and
//! the `#[decycle] use` of the trait reports its own error too. (An `abort!` in the check used to
//! drop announce's query, so the trampoline was never emitted and the use had nothing to expand.)
#[decycle::announce::announce(announce = ::decycle::announce, decycle::check)]
pub trait Ca {
    fn ca(&self) -> impl ::core::iter::Iterator<Item = u8>;
}

#[decycle::decycle]
mod m {
    #[decycle]
    use crate::Ca;

    pub struct A;

    impl Ca for A {
        fn ca(&self) -> ::core::iter::Once<u8> {
            ::core::iter::once(0)
        }
    }
}

fn main() {}
