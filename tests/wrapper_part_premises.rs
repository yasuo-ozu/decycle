//! A bound on a named wrapper the module implements, such as `Pair<Item, Sep>: Tr<A>` beside
//! `impl<A, X: Tr<A>, Y: Tr<A>> Tr<A> for Pair<X, Y>`, gives the impl naming it what the wrapper's
//! impl needs of the parts outside the cycle (`Sep: Tr<A>`). Without it, the frame could not
//! register `Sep`'s ranked impl, and the module failed with `E0277` (`Sep: Tr<A>`).
//!
//! In every case the parts outside the cycle implement the trait for `u8` only, so the premise
//! holds for no generic `A` unless it is stated. Each scenario runs past the floor (40 levels), at
//! the default `recurse_level` and at 1, on a thread of its own.

#![allow(dead_code)]

pub mod other {
    pub struct Sep;
    pub struct Open;
    pub struct Close;
    /// Implements nothing.
    pub struct Bare;
    pub struct Pair<T, P>(pub T, pub P);
    pub struct Group<O, T, C>(pub O, pub T, pub C);
}

/// Run `f` on a thread of its own, whose re-entry registry is empty.
fn fresh(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(f).join().unwrap();
}

macro_rules! under {
    ($name:ident [$($args:tt)*] { $($items:tt)* }) => {
        #[decycle::decycle($($args)*)]
        pub mod $name {
            #[allow(unused_imports)]
            use crate::other::{Bare, Close, Group, Open, Pair, Sep};
            #[decycle]
            pub trait Tr<A> { fn run(&self, a: &A, depth: u32) -> u32; }
            pub struct List;
            pub struct Item;
            impl<A> Tr<A> for Item where List: Tr<A> {
                fn run(&self, a: &A, depth: u32) -> u32 {
                    if depth == 0 { 0 } else { List.run(a, depth - 1) + 1 }
                }
            }
            $($items)*
        }
        impl $name::Tr<u8> for other::Sep { fn run(&self, _: &u8, _: u32) -> u32 { 100 } }
        impl $name::Tr<u8> for other::Open { fn run(&self, _: &u8, _: u32) -> u32 { 10 } }
        impl $name::Tr<u8> for other::Close { fn run(&self, _: &u8, _: u32) -> u32 { 20 } }
    };
}

// `Pair<Item, Sep>`: `List` gets `Sep: Tr<A>`.
macro_rules! pair {
    ($name:ident [$($args:tt)*]) => {
        under! { $name [$($args)*] {
            impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P> {
                fn run(&self, a: &A, depth: u32) -> u32 { self.0.run(a, depth) + self.1.run(a, 0) }
            }
            impl<A> Tr<A> for List where Pair<Item, Sep>: Tr<A> {
                fn run(&self, a: &A, depth: u32) -> u32 { Pair(Item, Sep).run(a, depth) }
            }
        } }
    };
}
pair!(pair_ranked[]);
pair!(pair_ranked_l1[recurse_level = 1]);

#[test]
fn a_named_wrapper_gives_its_part_outside_the_cycle_a_premise() {
    use pair_ranked::Tr as _;
    use pair_ranked_l1::Tr as _;
    fresh(|| assert_eq!(pair_ranked::List.run(&0u8, 40), 100 * 41 + 40));
    fresh(|| assert_eq!(pair_ranked_l1::List.run(&0u8, 40), 100 * 41 + 40));
    fresh(|| assert_eq!(pair_ranked::Item.run(&0u8, 41), 100 * 41 + 41));
}

// `Group<Open, Item, Close>`, the member in the middle.
macro_rules! group {
    ($name:ident [$($args:tt)*]) => {
        under! { $name [$($args)*] {
            impl<A, O: Tr<A>, T: Tr<A>, C: Tr<A>> Tr<A> for Group<O, T, C> {
                fn run(&self, a: &A, depth: u32) -> u32 {
                    self.0.run(a, 0) + self.1.run(a, depth) + self.2.run(a, 0)
                }
            }
            impl<A> Tr<A> for List where Group<Open, Item, Close>: Tr<A> {
                fn run(&self, a: &A, depth: u32) -> u32 { Group(Open, Item, Close).run(a, depth) }
            }
        } }
    };
}
group!(group_ranked[]);
group!(group_ranked_l1[recurse_level = 1]);

#[test]
fn a_wrapper_with_the_member_in_the_middle_gives_both_other_parts_premises() {
    use group_ranked::Tr as _;
    use group_ranked_l1::Tr as _;
    fresh(|| assert_eq!(group_ranked::List.run(&0u8, 40), 30 * 41 + 40));
    fresh(|| assert_eq!(group_ranked_l1::List.run(&0u8, 40), 30 * 41 + 40));
}

// `Pair<Group<Open, Item, Close>, Sep>`: the part naming the member is followed into, through
// `Group`'s impl, so `List` gets `Open`, `Close` and `Sep`.
macro_rules! nested {
    ($name:ident [$($args:tt)*]) => {
        under! { $name [$($args)*] {
            impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P> {
                fn run(&self, a: &A, depth: u32) -> u32 { self.0.run(a, depth) + self.1.run(a, 0) }
            }
            impl<A, O: Tr<A>, T: Tr<A>, C: Tr<A>> Tr<A> for Group<O, T, C> {
                fn run(&self, a: &A, depth: u32) -> u32 {
                    self.0.run(a, 0) + self.1.run(a, depth) + self.2.run(a, 0)
                }
            }
            impl<A> Tr<A> for List where Pair<Group<Open, Item, Close>, Sep>: Tr<A> {
                fn run(&self, a: &A, depth: u32) -> u32 {
                    Pair(Group(Open, Item, Close), Sep).run(a, depth)
                }
            }
        } }
    };
}
nested!(nested_ranked[]);
nested!(nested_ranked_l1[recurse_level = 1]);

#[test]
fn a_wrapper_inside_a_wrapper_gives_the_parts_of_both_premises() {
    use nested_ranked::Tr as _;
    use nested_ranked_l1::Tr as _;
    fresh(|| assert_eq!(nested_ranked::List.run(&0u8, 40), 130 * 41 + 40));
    fresh(|| assert_eq!(nested_ranked_l1::List.run(&0u8, 40), 130 * 41 + 40));
}

// A tuple inside the pair, and the pair inside a tuple. The tuple's impl needs nothing of its
// second element, so `u8` gets no premise. The bound's type is passed as tokens: a `$ty:ty`
// fragment reaches the macro as an invisible group, which the engine does not read as a member.
macro_rules! with_tuple {
    ($name:ident [$($args:tt)*] {$($ty:tt)*}, $value:expr, $expect:expr) => {
        under! { $name [$($args)*] {
            impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P> {
                fn run(&self, a: &A, depth: u32) -> u32 { self.0.run(a, depth) + self.1.run(a, 0) }
            }
            impl<A, X: Tr<A>, Y> Tr<A> for (X, Y) {
                fn run(&self, a: &A, depth: u32) -> u32 { self.0.run(a, depth) }
            }
            impl<A> Tr<A> for List where $($ty)*: Tr<A> {
                fn run(&self, a: &A, depth: u32) -> u32 { $value.run(a, depth) }
            }
        } }
        #[test]
        fn $name() {
            use $name::Tr as _;
            fresh(|| assert_eq!($name::List.run(&0u8, 40), $expect));
        }
    };
}
with_tuple!(
    tuple_in_pair_ranked[] { Pair<(Item, Sep), Sep> },
    Pair((Item, Sep), Sep),
    100 * 41 + 40
);
with_tuple!(
    tuple_in_pair_ranked_l1[recurse_level = 1] { Pair<(Item, Sep), Sep> },
    Pair((Item, Sep), Sep),
    100 * 41 + 40
);
with_tuple!(
    pair_in_tuple_ranked[] { (Pair<Item, Sep>, u8) },
    (Pair(Item, Sep), 0u8),
    100 * 41 + 40
);
with_tuple!(
    pair_in_tuple_ranked_l1[recurse_level = 1] { (Pair<Item, Sep>, u8) },
    (Pair(Item, Sep), 0u8),
    100 * 41 + 40
);

// The pair's impl needs nothing of its second part, so `Bare`, which implements nothing, gets no
// premise.
macro_rules! unbounded_part {
    ($name:ident [$($args:tt)*]) => {
        under! { $name [$($args)*] {
            impl<A, T: Tr<A>, P> Tr<A> for Pair<T, P> {
                fn run(&self, a: &A, depth: u32) -> u32 { self.0.run(a, depth) }
            }
            impl<A> Tr<A> for List where Pair<Item, Bare>: Tr<A> {
                fn run(&self, a: &A, depth: u32) -> u32 { Pair(Item, Bare).run(a, depth) }
            }
        } }
    };
}
unbounded_part!(unbounded_ranked[]);
unbounded_part!(unbounded_ranked_l1[recurse_level = 1]);

#[test]
fn a_part_the_wrappers_impl_does_not_bound_gets_no_premise() {
    use unbounded_ranked::Tr as _;
    use unbounded_ranked_l1::Tr as _;
    fresh(|| assert_eq!(unbounded_ranked::List.run(&'x', 40), 40));
    fresh(|| assert_eq!(unbounded_ranked_l1::List.run(&'x', 40), 40));
}

// A generic member, and a trait whose method builds `Self`: the issue's shape.
macro_rules! generic {
    ($name:ident [$($args:tt)*]) => {
        #[decycle::decycle($($args)*)]
        pub mod $name {
            use crate::other::{Pair, Sep};
            use core::marker::PhantomData;
            #[decycle]
            pub trait Tr<A>: Sized { fn run(a: &A, depth: u32) -> Option<Self>; }
            pub struct List<S>(pub PhantomData<S>);
            pub struct Item<S>(pub PhantomData<S>);
            impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P> {
                fn run(a: &A, depth: u32) -> Option<Self> {
                    Some(Pair(T::run(a, depth)?, P::run(a, 0)?))
                }
            }
            impl<A, S> Tr<A> for List<S> where Pair<Item<S>, Sep>: Tr<A> {
                fn run(a: &A, depth: u32) -> Option<Self> {
                    <Pair<Item<S>, Sep> as Tr<A>>::run(a, depth)?;
                    Some(List(PhantomData))
                }
            }
            impl<A, S> Tr<A> for Item<S> where List<S>: Tr<A> {
                fn run(a: &A, depth: u32) -> Option<Self> {
                    if depth > 0 {
                        <List<S> as Tr<A>>::run(a, depth - 1)?;
                    }
                    Some(Item(PhantomData))
                }
            }
        }
        impl $name::Tr<u8> for other::Sep {
            fn run(_: &u8, _: u32) -> Option<Self> { Some(other::Sep) }
        }
    };
}
generic!(generic_ranked[]);
generic!(generic_ranked_l1[recurse_level = 1]);

#[test]
fn a_generic_member_inside_a_named_wrapper_gives_the_other_part_a_premise() {
    use generic_ranked::Tr as _;
    use generic_ranked_l1::Tr as _;
    fresh(|| assert!(generic_ranked::List::<()>::run(&0u8, 40).is_some()));
    fresh(|| assert!(generic_ranked_l1::List::<()>::run(&0u8, 40).is_some()));
    fresh(|| assert!(generic_ranked::Item::<()>::run(&0u8, 41).is_some()));
}

// The same, where `Item`'s impl also needs `Open: Tr<A>`. `List` reaches `Item` through the pair's
// bound on its first part, so it gets that premise too, besides `Sep: Tr<A>`.
macro_rules! generic_with_premise {
    ($name:ident [$($args:tt)*]) => {
        #[decycle::decycle($($args)*)]
        pub mod $name {
            use crate::other::{Open, Pair, Sep};
            use core::marker::PhantomData;
            #[decycle]
            pub trait Tr<A>: Sized { fn run(a: &A, depth: u32) -> Option<Self>; }
            pub struct List<S>(pub PhantomData<S>);
            pub struct Item<S>(pub PhantomData<S>);
            impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P> {
                fn run(a: &A, depth: u32) -> Option<Self> {
                    Some(Pair(T::run(a, depth)?, P::run(a, 0)?))
                }
            }
            impl<A, S> Tr<A> for List<S> where Pair<Item<S>, Sep>: Tr<A> {
                fn run(a: &A, depth: u32) -> Option<Self> {
                    <Pair<Item<S>, Sep> as Tr<A>>::run(a, depth)?;
                    Some(List(PhantomData))
                }
            }
            impl<A, S> Tr<A> for Item<S> where List<S>: Tr<A>, Open: Tr<A> {
                fn run(a: &A, depth: u32) -> Option<Self> {
                    if depth == 0 {
                        <Open as Tr<A>>::run(a, 0)?;
                    } else {
                        <List<S> as Tr<A>>::run(a, depth - 1)?;
                    }
                    Some(Item(PhantomData))
                }
            }
        }
        impl $name::Tr<u8> for other::Sep {
            fn run(_: &u8, _: u32) -> Option<Self> { Some(other::Sep) }
        }
        impl $name::Tr<u8> for other::Open {
            fn run(_: &u8, _: u32) -> Option<Self> { Some(other::Open) }
        }
    };
}
generic_with_premise!(generic_with_premise_ranked[]);
generic_with_premise!(generic_with_premise_ranked_l1[recurse_level = 1]);

#[test]
fn a_named_wrapper_passes_on_its_members_premises_too() {
    use generic_with_premise_ranked::Tr as _;
    use generic_with_premise_ranked_l1::Tr as _;
    fresh(|| assert!(generic_with_premise_ranked::List::<()>::run(&0u8, 40).is_some()));
    fresh(|| assert!(generic_with_premise_ranked_l1::List::<()>::run(&0u8, 40).is_some()));
    fresh(|| assert!(generic_with_premise_ranked::Item::<()>::run(&0u8, 41).is_some()));
}
