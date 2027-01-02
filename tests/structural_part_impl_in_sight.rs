//! A cyclic bound on a wrapper the module implements is replaced with what the wrapper's impl
//! demands. A part outside the cycle gets its demand as a premise only when its impl is in sight:
//! in the module, and demanding nothing of a member. Here the part's impl needs a member (`Item`).
//! Before, the premise `Sep: Tr` was shared with `Item`, whose natural impl then needed itself
//! through `Sep`'s impl (E0275). Now `Sep` gets no premise, and the body proves `Sep: Tr` through
//! its impl, as when the strip dropped the whole bound.
//!
//! `List.run(d)` is `100 + 101 * d`. Each scenario recurses 300 levels (20 under Miri).

#![allow(dead_code)]

const DEPTH: u32 = if cfg!(miri) { 20 } else { 300 };

pub mod other {
    pub struct Sep;
    pub struct Pair<T, P>(pub T, pub P);
}

// `Sep`'s impl is outside the module and needs `Item`.
impl m::Tr for other::Sep
where
    m::Item: m::Tr,
{
    fn run(&self, depth: u32) -> u32 {
        100 + if depth > 0 { m::Item.run(depth - 1) } else { 0 }
    }
}

#[decycle::decycle(structural)]
pub mod m {
    use crate::other::Pair;
    #[decycle]
    pub trait Tr {
        fn run(&self, depth: u32) -> u32;
    }
    pub struct List;
    pub struct Item;
    impl<T: Tr, P: Tr> Tr for Pair<T, P> {
        fn run(&self, depth: u32) -> u32 {
            self.0.run(depth) + self.1.run(0)
        }
    }
    impl Tr for List
    where
        Pair<Item, crate::other::Sep>: Tr,
    {
        fn run(&self, depth: u32) -> u32 {
            Pair(Item, crate::other::Sep).run(depth)
        }
    }
    impl Tr for Item
    where
        List: Tr,
    {
        fn run(&self, depth: u32) -> u32 {
            if depth == 0 {
                0
            } else {
                List.run(depth - 1) + 1
            }
        }
    }
}

#[test]
fn a_parts_impl_outside_the_module_that_needs_a_member() {
    use m::*;
    assert_eq!(List.run(5), 605);
    assert_eq!(List.run(DEPTH), 100 + 101 * DEPTH);
}

// The same for every `A`.
impl<A> generic::Tr<A> for other::Sep
where
    generic::Item: generic::Tr<A>,
{
    fn run(&self, a: &A, depth: u32) -> u32 {
        100 + if depth > 0 {
            generic::Item.run(a, depth - 1)
        } else {
            0
        }
    }
}

#[decycle::decycle(structural)]
pub mod generic {
    use crate::other::Pair;
    #[decycle]
    pub trait Tr<A> {
        fn run(&self, a: &A, depth: u32) -> u32;
    }
    pub struct List;
    pub struct Item;
    impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P> {
        fn run(&self, a: &A, depth: u32) -> u32 {
            self.0.run(a, depth) + self.1.run(a, 0)
        }
    }
    impl<A> Tr<A> for List
    where
        Pair<Item, crate::other::Sep>: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            Pair(Item, crate::other::Sep).run(a, depth)
        }
    }
    impl<A> Tr<A> for Item
    where
        List: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            if depth == 0 {
                0
            } else {
                List.run(a, depth - 1) + 1
            }
        }
    }
}

#[test]
fn a_generic_parts_impl_outside_the_module_that_needs_a_member() {
    use generic::*;
    assert_eq!(List.run(&0u8, DEPTH), 100 + 101 * DEPTH);
    assert_eq!(List.run(&"a", DEPTH), 100 + 101 * DEPTH);
}

// `Sep`'s impl is in the module, but names the member by path, which is no edge of the cycle.
#[decycle::decycle(structural)]
pub mod by_path {
    use crate::other::Pair;
    #[decycle]
    pub trait Tr {
        fn run(&self, depth: u32) -> u32;
    }
    pub struct List;
    pub struct Item;
    impl Tr for crate::other::Sep
    where
        crate::by_path::Item: Tr,
    {
        fn run(&self, depth: u32) -> u32 {
            100 + if depth > 0 { Item.run(depth - 1) } else { 0 }
        }
    }
    impl<T: Tr, P: Tr> Tr for Pair<T, P> {
        fn run(&self, depth: u32) -> u32 {
            self.0.run(depth) + self.1.run(0)
        }
    }
    impl Tr for List
    where
        Pair<Item, crate::other::Sep>: Tr,
    {
        fn run(&self, depth: u32) -> u32 {
            Pair(Item, crate::other::Sep).run(depth)
        }
    }
    impl Tr for Item
    where
        List: Tr,
    {
        fn run(&self, depth: u32) -> u32 {
            if depth == 0 {
                0
            } else {
                List.run(depth - 1) + 1
            }
        }
    }
}

#[test]
fn a_parts_impl_in_the_module_that_names_a_member_by_path() {
    use by_path::*;
    assert_eq!(List.run(DEPTH), 100 + 101 * DEPTH);
}
