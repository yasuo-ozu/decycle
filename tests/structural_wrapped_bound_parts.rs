//! A cyclic bound on a wrapper the module implements, with parts outside the cycle:
//! `Pair<Item, Sep>: Tr<A>` with `impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P>` in the module.
//! The structural engine replaces the bound with what that impl demands: `Item: Tr<A>`, a bound
//! on a member, and `Sep: Tr<A>`, a premise. The premise is shared with the impls that reach this
//! one. Before, the whole bound was dropped, and a body that needs `Pair<Item, Sep>: Tr<A>` for a
//! generic `A` failed (E0308 with method syntax, E0277 otherwise).
//!
//! The parts outside the cycle (`Sep`, `Open`, `Close`) implement the trait for `u8` only, so the
//! premise holds for no generic `A` unless it is stated. A part gets a premise only when its impl
//! of the trait is in the module, spelled as the bound spells the part, and demands nothing of a
//! member. So each module below implements its parts itself, but `by_hand`, which states the
//! premise. Each scenario recurses 300 levels. Where the ranked engine handles it too, it runs
//! under both.

#![allow(dead_code)]

pub mod other {
    pub struct Sep;
    pub struct Open;
    pub struct Close;
    pub struct Pair<T, P>(pub T, pub P);
    pub struct Group<O, T, C>(pub O, pub T, pub C);
}

// `Sep`, `Open` and `Close` implement a module's trait for `u8` only, outside the module.
macro_rules! leaves {
    ($m:ident) => {
        impl $m::Tr<u8> for other::Sep {
            fn run(&self, _: &u8, _: u32) -> u32 {
                100
            }
        }
        impl $m::Tr<u8> for other::Open {
            fn run(&self, _: &u8, _: u32) -> u32 {
                10
            }
        }
        impl $m::Tr<u8> for other::Close {
            fn run(&self, _: &u8, _: u32) -> u32 {
                20
            }
        }
    };
}

// The wrapper is imported; its impl is in the module. The body uses method syntax.
#[decycle::decycle(structural)]
pub mod pair {
    use crate::other::Pair;
    #[decycle]
    pub trait Tr<A> {
        fn run(&self, a: &A, depth: u32) -> u32;
    }
    pub struct List;
    pub struct Item;
    impl Tr<u8> for crate::other::Sep {
        fn run(&self, _: &u8, _: u32) -> u32 {
            100
        }
    }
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
fn a_wrappers_part_outside_the_cycle_becomes_a_premise() {
    use pair::*;
    assert_eq!(List.run(&0u8, 300), 100 * 301 + 300);
    assert_eq!(Item.run(&0u8, 300), 100 * 300 + 300);
}

// A tuple. The ranked engine handles this one too, with `Sep`'s impl outside the module.
macro_rules! tuple {
    ($name:ident, [$($engine:ident)?], { $($inside:tt)* }, { $($outside:tt)* }) => {
        #[decycle::decycle($($engine)?)]
        pub mod $name {
            #[decycle]
            pub trait Tr<A> {
                fn run(&self, a: &A, depth: u32) -> u32;
            }
            pub struct List;
            pub struct Item;
            $($inside)*
            impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for (T, P) {
                fn run(&self, a: &A, depth: u32) -> u32 {
                    self.0.run(a, depth) + self.1.run(a, 0)
                }
            }
            impl<A> Tr<A> for List
            where
                (Item, crate::other::Sep): Tr<A>,
            {
                fn run(&self, a: &A, depth: u32) -> u32 {
                    (Item, crate::other::Sep).run(a, depth)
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
        $($outside)*
    };
}
tuple!(tuple_ranked, [], {}, {
    leaves!(tuple_ranked);
});
tuple!(
    tuple_structural,
    [structural],
    {
        impl Tr<u8> for crate::other::Sep {
            fn run(&self, _: &u8, _: u32) -> u32 {
                100
            }
        }
    },
    {}
);

#[test]
fn a_tuples_part_outside_the_cycle_becomes_a_premise() {
    {
        use tuple_ranked::*;
        assert_eq!(List.run(&0u8, 300), 100 * 301 + 300);
    }
    {
        use tuple_structural::*;
        assert_eq!(List.run(&0u8, 300), 100 * 301 + 300);
    }
}

// Generic members, called by path, with a premise of `Item`'s own (`Leaf`) shared to `List`.
pub struct Leaf;
pub struct Sep;
pub struct Pair<T, P>(pub T, pub P);

#[decycle::decycle]
pub trait Make<A>: ::core::marker::Sized {
    fn make(a: &A, depth: u32) -> ::core::option::Option<Self>;
}
impl Make<u8> for Leaf {
    fn make(_: &u8, _: u32) -> Option<Self> {
        Some(Leaf)
    }
}

#[decycle::decycle(structural)]
pub mod generic {
    #[decycle]
    use super::Make;
    use super::{Leaf, Pair, Sep};
    use core::marker::PhantomData;
    pub struct List<S>(pub PhantomData<S>);
    pub struct Item<S>(pub PhantomData<S>);
    impl Make<u8> for Sep {
        fn make(_: &u8, _: u32) -> Option<Self> {
            Some(Sep)
        }
    }
    impl<A, T: Make<A>, P: Make<A>> Make<A> for Pair<T, P> {
        fn make(a: &A, depth: u32) -> Option<Self> {
            Some(Pair(T::make(a, depth)?, P::make(a, 0)?))
        }
    }
    impl<A, S> Make<A> for List<S>
    where
        Pair<Item<S>, Sep>: Make<A>,
    {
        fn make(a: &A, depth: u32) -> Option<Self> {
            <Pair<Item<S>, Sep> as Make<A>>::make(a, depth)?;
            Some(List(PhantomData))
        }
    }
    impl<A, S> Make<A> for Item<S>
    where
        List<S>: Make<A>,
        Leaf: crate::Make<A>,
    {
        fn make(a: &A, depth: u32) -> Option<Self> {
            if depth == 0 {
                <Leaf as crate::Make<A>>::make(a, 0)?;
                return Some(Item(PhantomData));
            }
            <List<S> as crate::Make<A>>::make(a, depth - 1)?;
            Some(Item(PhantomData))
        }
    }
}

#[test]
fn a_generic_members_wrapper_called_by_path() {
    assert!(<generic::List<()> as Make<u8>>::make(&0, 300).is_some());
    assert!(<generic::Item<()> as Make<u8>>::make(&0, 301).is_some());
}

// Several parts outside the cycle, around the member, and under a `for<'r>` binder through the
// module's impl for references.
#[decycle::decycle(structural)]
pub mod group {
    use crate::other::{Close, Group, Open};
    #[decycle]
    pub trait Tr<A> {
        fn run(&self, a: &A, depth: u32) -> u32;
    }
    pub struct List;
    pub struct Item;
    pub struct RefList;
    impl Tr<u8> for Open {
        fn run(&self, _: &u8, _: u32) -> u32 {
            10
        }
    }
    impl Tr<u8> for Close {
        fn run(&self, _: &u8, _: u32) -> u32 {
            20
        }
    }
    impl<A, X: Tr<A>> Tr<A> for &X {
        fn run(&self, a: &A, depth: u32) -> u32 {
            (**self).run(a, depth)
        }
    }
    impl<A, O: Tr<A>, T: Tr<A>, C: Tr<A>> Tr<A> for Group<O, T, C> {
        fn run(&self, a: &A, depth: u32) -> u32 {
            self.0.run(a, 0) + self.1.run(a, depth) + self.2.run(a, 0)
        }
    }
    impl<A> Tr<A> for List
    where
        Group<Open, Item, Close>: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            Group(Open, Item, Close).run(a, depth)
        }
    }
    impl<A> Tr<A> for RefList
    where
        for<'r> Group<&'r Open, &'r Item, &'r Close>: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            Group(&Open, &Item, &Close).run(a, depth)
        }
    }
    impl<A> Tr<A> for Item
    where
        List: Tr<A>,
        RefList: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            match depth {
                0 => 0,
                d if d % 2 == 0 => List.run(a, d - 1) + 1,
                d => RefList.run(a, d - 1) + 1,
            }
        }
    }
}
#[test]
fn parts_around_the_member_and_under_a_binder() {
    use group::*;
    assert_eq!(List.run(&0u8, 300), 30 * 301 + 300);
    assert_eq!(RefList.run(&0u8, 300), 30 * 301 + 300);
}

// A part that projects through a parameter of the impl.
pub trait Delims {
    type Open: Default;
    type Close: Default;
}
#[derive(Default)]
pub struct Bra;
#[derive(Default)]
pub struct Ket;
pub struct Brackets;
impl Delims for Brackets {
    type Open = Bra;
    type Close = Ket;
}

#[decycle::decycle(structural)]
pub mod projection {
    use crate::other::Group;
    use core::marker::PhantomData;
    #[decycle]
    pub trait Tr<A> {
        fn run(&self, a: &A, depth: u32) -> u32;
    }
    pub struct List<H>(pub PhantomData<H>);
    pub struct Item<H>(pub PhantomData<H>);
    impl<A, O: Tr<A>, T: Tr<A>, C: Tr<A>> Tr<A> for Group<O, T, C> {
        fn run(&self, a: &A, depth: u32) -> u32 {
            self.0.run(a, 0) + self.1.run(a, depth) + self.2.run(a, 0)
        }
    }
    impl<A, H: crate::Delims> Tr<A> for List<H>
    where
        Group<<H as crate::Delims>::Open, Item<H>, <H as crate::Delims>::Close>: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            Group(
                <H as crate::Delims>::Open::default(),
                Item(PhantomData::<H>),
                <H as crate::Delims>::Close::default(),
            )
            .run(a, depth)
        }
    }
    impl<A, H: crate::Delims> Tr<A> for Item<H>
    where
        List<H>: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            if depth == 0 {
                0
            } else {
                List::<H>(PhantomData).run(a, depth - 1) + 1
            }
        }
    }
}
impl projection::Tr<u8> for Bra {
    fn run(&self, _: &u8, _: u32) -> u32 {
        10
    }
}
impl projection::Tr<u8> for Ket {
    fn run(&self, _: &u8, _: u32) -> u32 {
        20
    }
}

#[test]
fn a_part_that_projects_through_a_parameter() {
    use core::marker::PhantomData;
    use projection::*;
    assert_eq!(List::<Brackets>(PhantomData).run(&0u8, 300), 30 * 301 + 300);
}

// Wrappers inside wrappers: each is read through the module's impl of it.
#[decycle::decycle(structural)]
pub mod nested {
    use crate::other::{Pair, Sep};
    #[decycle]
    pub trait Tr<A> {
        fn run(&self, a: &A, depth: u32) -> u32;
    }
    pub struct Wrap<T>(pub T);
    pub struct List;
    pub struct TupleList;
    pub struct Item;
    impl Tr<u8> for Sep {
        fn run(&self, _: &u8, _: u32) -> u32 {
            100
        }
    }
    impl<A, T: Tr<A>> Tr<A> for Wrap<T> {
        fn run(&self, a: &A, depth: u32) -> u32 {
            self.0.run(a, depth)
        }
    }
    impl<A, X: Tr<A>, Y: Tr<A>> Tr<A> for (X, Y) {
        fn run(&self, a: &A, depth: u32) -> u32 {
            self.0.run(a, depth) + self.1.run(a, 0)
        }
    }
    impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P> {
        fn run(&self, a: &A, depth: u32) -> u32 {
            self.0.run(a, depth) + self.1.run(a, 0)
        }
    }
    impl<A> Tr<A> for List
    where
        Pair<Wrap<Item>, Sep>: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            Pair(Wrap(Item), Sep).run(a, depth)
        }
    }
    impl<A> Tr<A> for TupleList
    where
        Pair<(Item, Sep), Sep>: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            Pair((Item, Sep), Sep).run(a, depth)
        }
    }
    impl<A> Tr<A> for Item
    where
        List: Tr<A>,
        TupleList: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            match depth {
                0 => 0,
                d if d % 2 == 0 => List.run(a, d - 1) + 1,
                d => TupleList.run(a, d - 1) + 1,
            }
        }
    }
}
#[test]
fn wrappers_inside_wrappers() {
    use nested::*;
    // `List` adds 100 on the way down, `TupleList` 200; they take turns.
    assert_eq!(List.run(&0u8, 0), 100);
    assert_eq!(TupleList.run(&0u8, 0), 200);
    assert_eq!(List.run(&0u8, 300), 100 + 150 * 200 + 150 * 100 + 300);
}

// A part on a parameter with inline bounds joins them, and a demand the impl states already is not
// stated twice (`S: Tr<A>`).
#[decycle::decycle(structural)]
pub mod inline {
    use crate::other::Pair;
    use core::marker::PhantomData;
    #[decycle]
    pub trait Tr<A> {
        fn run(&self, a: &A, depth: u32) -> u32;
    }
    pub struct List<S>(pub PhantomData<S>);
    pub struct Item<S>(pub PhantomData<S>);
    impl<A, T: Tr<A>, P: Tr<A> + Clone + Default> Tr<A> for Pair<T, P> {
        fn run(&self, a: &A, depth: u32) -> u32 {
            self.0.run(a, depth) + self.1.clone().run(a, 0)
        }
    }
    impl<A, S: Tr<A>> Tr<A> for List<S>
    where
        Pair<Item<S>, S>: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            Pair(Item::<S>(PhantomData), S::default()).run(a, depth)
        }
    }
    impl<A, S> Tr<A> for Item<S>
    where
        List<S>: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            if depth == 0 {
                0
            } else {
                List::<S>(PhantomData).run(a, depth - 1) + 1
            }
        }
    }
}
#[derive(Clone, Default)]
pub struct Dot;
impl inline::Tr<u8> for Dot {
    fn run(&self, _: &u8, _: u32) -> u32 {
        100
    }
}

#[test]
fn a_part_on_a_parameter_with_inline_bounds() {
    use core::marker::PhantomData;
    use inline::*;
    assert_eq!(List::<Dot>(PhantomData).run(&0u8, 300), 100 * 301 + 300);
}

// The wrapper's impl asks `A: Tr<V>`, more general than `A`'s only impl: that demand is kept too.
#[decycle::decycle(structural)]
pub mod general {
    use crate::other::{Pair, Sep};
    #[decycle]
    pub trait Tr<V> {
        fn count(&self) -> usize;
    }
    pub struct X(pub Option<Box<A>>);
    pub struct A(pub Option<Box<X>>);
    impl<T> Tr<Vec<T>> for Sep {
        fn count(&self) -> usize {
            10
        }
    }
    impl<V, T: Tr<V>, P: Tr<V>> Tr<V> for Pair<T, P> {
        fn count(&self) -> usize {
            self.0.count() + self.1.count()
        }
    }
    impl<V> Tr<V> for X
    where
        Pair<A, Sep>: Tr<V>,
    {
        fn count(&self) -> usize {
            1 + self
                .0
                .as_ref()
                .map_or(0, |a| <A as Tr<V>>::count(a) + <Sep as Tr<V>>::count(&Sep))
        }
    }
    impl<T> Tr<Vec<T>> for A
    where
        X: Tr<Vec<T>>,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |x| <X as Tr<Vec<T>>>::count(x))
        }
    }
}
#[test]
fn a_demand_more_general_than_the_members_impl() {
    use general::*;
    let mut x = X(None);
    for _ in 0..150 {
        x = X(Some(Box::new(A(Some(Box::new(x))))));
    }
    assert_eq!(<X as Tr<Vec<u8>>>::count(&x), 301 + 150 * 10);
}

// A part that names a member, by a type alias, a `use .. as` rename or a path, is left out: kept,
// it would be shared to `Item` and overflow there. The body still proves it through `Item`'s impl.
#[decycle::decycle(structural)]
pub mod hidden {
    pub use self::Item as Renamed;
    use crate::other::Pair;
    #[decycle]
    pub trait Tr<A> {
        fn run(&self, a: &A, depth: u32) -> u32;
    }
    pub type Alias = Item;
    pub struct List;
    pub struct Item;
    impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P> {
        fn run(&self, a: &A, depth: u32) -> u32 {
            self.0.run(a, depth) + self.1.run(a, 0)
        }
    }
    impl<A> Tr<A> for List
    where
        Pair<Item, Alias>: Tr<A>,
        Pair<Item, Renamed>: Tr<A>,
        Pair<Item, crate::hidden::Item>: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            Pair(Item, Item).run(a, depth)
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
fn a_part_that_names_a_member_is_left_out() {
    use hidden::*;
    assert_eq!(List.run(&0u8, 300), 300);
}

// The part's impl is outside the module, so it gets no premise: written by hand, it is kept, and
// not stated twice.
#[decycle::decycle(structural)]
pub mod by_hand {
    use crate::other::{Pair, Sep};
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
        Pair<Item, Sep>: Tr<A>,
        Sep: Tr<A>,
    {
        fn run(&self, a: &A, depth: u32) -> u32 {
            Pair(Item, Sep).run(a, depth)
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
leaves!(by_hand);

#[test]
fn a_part_premise_written_by_hand() {
    use by_hand::*;
    assert_eq!(List.run(&0u8, 300), 100 * 301 + 300);
}
