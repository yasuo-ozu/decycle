//! A wrapper the module implements may ask its element for a trait outside the cycle. The
//! structural engine then reads that trait before it takes the element out of the cycle: a trait
//! that may lead back to a `#[decycle]` trait keeps the edge. Before, any trait but a bare
//! `#[decycle]` one cut it, so the engine saw no cycle and emitted the module as written, which
//! overflows (E0275 on `Stmt: Tr`).
//!
//! Each chain is `Stmt -> Wrap<Stmt> -> Stmt -> ..`, 300 levels deep (20 under Miri).

#![allow(dead_code)]

const DEPTH: usize = if cfg!(miri) { 20 } else { 300 };

pub struct Wrap<T>(pub T);

macro_rules! chain {
    ($m:ident) => {
        impl $m::Stmt {
            fn chain(depth: usize) -> Self {
                let mut s = $m::Stmt(None);
                for _ in 0..depth {
                    s = $m::Stmt(Some(Box::new(Wrap(s))));
                }
                s
            }
        }
    };
}

// The wrapper asks a trait alias of the module, whose blanket impl asks the cycle's trait.
#[decycle::decycle(structural)]
pub mod alias {
    use super::Wrap;
    #[decycle]
    pub trait Tr {
        fn n(&self) -> usize;
    }
    pub trait TrAlias: Tr {}
    impl<T: Tr> TrAlias for T {}
    impl<T: TrAlias> Tr for Wrap<T> {
        fn n(&self) -> usize {
            self.0.n()
        }
    }
    pub struct Stmt(pub Option<Box<Wrap<Stmt>>>);
    impl Tr for Stmt
    where
        Wrap<Stmt>: Tr,
    {
        fn n(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |w| w.n())
        }
    }
}
chain!(alias);

#[test]
fn a_demand_through_a_trait_alias_with_a_blanket_impl() {
    use alias::*;
    assert_eq!(Stmt::chain(DEPTH).n(), DEPTH + 1);
}

// The wrapper spells the cycle's trait by path.
#[decycle::decycle(structural)]
pub mod path {
    use super::Wrap;
    #[decycle]
    pub trait Tr {
        fn n(&self) -> usize;
    }
    impl<T: crate::path::Tr> Tr for Wrap<T> {
        fn n(&self) -> usize {
            self.0.n()
        }
    }
    pub struct Stmt(pub Option<Box<Wrap<Stmt>>>);
    impl Tr for Stmt
    where
        Wrap<Stmt>: Tr,
    {
        fn n(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |w| w.n())
        }
    }
}
chain!(path);

#[test]
fn a_demand_that_spells_the_cycles_trait_by_path() {
    use path::*;
    assert_eq!(Stmt::chain(DEPTH).n(), DEPTH + 1);
}

// The wrapper asks a trait declared outside the module, whose blanket impl (outside too) asks the
// cycle's trait. The engine cannot see what it asks, so it keeps the edge.
pub trait Helper: outside::Tr {}
impl<T: outside::Tr> Helper for T {}

#[decycle::decycle(structural)]
pub mod outside {
    use super::{Helper, Wrap};
    #[decycle]
    pub trait Tr {
        fn n(&self) -> usize;
    }
    impl<T: Helper> Tr for Wrap<T> {
        fn n(&self) -> usize {
            self.0.n()
        }
    }
    pub struct Stmt(pub Option<Box<Wrap<Stmt>>>);
    impl Tr for Stmt
    where
        Wrap<Stmt>: Tr,
    {
        fn n(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |w| w.n())
        }
    }
}
chain!(outside);

#[test]
fn a_demand_through_a_trait_declared_outside_the_module() {
    use outside::*;
    assert_eq!(Stmt::chain(DEPTH).n(), DEPTH + 1);
}

// The wrapper asks `Clone`, and the module implements `Clone` for the member with a bound on the
// cycle's trait.
#[decycle::decycle(structural)]
pub mod clone_back {
    use super::Wrap;
    #[decycle]
    pub trait Tr {
        fn n(&self) -> usize;
    }
    impl<T: Clone> Tr for Wrap<T> {
        fn n(&self) -> usize {
            2
        }
    }
    pub struct Stmt(pub u8);
    impl Clone for Stmt
    where
        Stmt: Tr,
    {
        fn clone(&self) -> Self {
            Stmt(self.0)
        }
    }
    impl Tr for Stmt
    where
        Wrap<Stmt>: Tr,
    {
        fn n(&self) -> usize {
            1 + Wrap(self.clone()).n()
        }
    }
}

#[test]
fn a_standard_trait_the_module_implements_with_a_bound_on_the_cycle() {
    use clone_back::*;
    assert_eq!(Stmt(0).n(), 3);
}
