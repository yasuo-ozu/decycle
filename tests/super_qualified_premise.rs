//! `Foreign: super::x::Tr`, an opt-out premise on the original trait, keeps working when the
//! adopted impls are re-emitted two modules deeper.
//!
//! Only a bare or `self::` trait path is a cycle edge that stays unlifted. A longer path is an
//! ordinary premise and is lifted, else `super::x` no longer resolves (E0433). The lifted alias
//! stays out of method-resolution scope, behind `__DecycleRelMod_*`: a flat
//! `use super::x::Tr as _Alias;` would make `self.0.f()` ambiguous (E0034).
use decycle::decycle;

pub mod x {
    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub trait Tr {
        fn f(&self) -> usize;
    }
}

impl x::Tr for String {
    fn f(&self) -> usize {
        9
    }
}

#[decycle]
mod m {
    #[decycle]
    pub use crate::x::Tr;

    pub struct A(pub Box<B>);
    pub struct B(pub Option<Box<A>>);

    impl Tr for A
    where
        B: Tr,
        String: super::x::Tr,
    {
        fn f(&self) -> usize {
            self.0.f() + <String as super::x::Tr>::f(&String::new())
        }
    }

    impl Tr for B
    where
        A: Tr,
    {
        fn f(&self) -> usize {
            self.0.as_ref().map(|a| a.f()).unwrap_or(1)
        }
    }
}

#[test]
fn super_qualified_premise_and_call() {
    use x::Tr as _;
    assert_eq!(m::A(Box::new(m::B(None))).f(), 10);
    assert_eq!(m::B(Some(Box::new(m::A(Box::new(m::B(None)))))).f(), 10);
}
