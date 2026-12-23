//! Structural: the local `__DecycleBody` trait declaration restates the reduced impl's
//! where-predicates.
//!
//! The body trait's generic params have no bounds, since a param bound may be the cyclic one. But
//! `__run`'s signature is copied from the user's method. If it projects through a param
//! (`-> <A as HasOut>::Out`, or `Wrap<<A as HasOut>::Out>`), the declaration needs `A: HasOut`
//! (else E0277). The reduced predicates have no cycle and hold at the call site, inside the
//! terminator impl that carries them.
//!
//! The first two modules bound the param in the impl's `where` clause. The others bound it inline
//! (`impl<A: HasOut>`, `impl<A, H: Delims>`), which the declaration must restate as well, a
//! `?Sized` included.
#![allow(dead_code)]

use decycle::decycle;

pub trait HasOut {
    type Out;
}
pub struct Tag;
impl HasOut for Tag {
    type Out = i64;
}

pub struct Wrap<T>(pub T);

#[decycle(structural)]
mod ret {
    use super::{HasOut, Wrap};

    #[decycle]
    pub trait Eval<A: HasOut> {
        /// The return type projects through `A`, whose bound lives in the impl's `where` clause.
        fn eval(&self) -> <A as HasOut>::Out;
        /// And again inside a type argument.
        fn wrapped(&self) -> Wrap<<A as HasOut>::Out>;
    }

    pub struct Lit(pub i64);
    pub struct Sum(pub Box<Lit>, pub Box<Sum2>);
    pub struct Sum2(pub i64);

    impl<A> Eval<A> for Lit
    where
        A: HasOut<Out = i64>,
    {
        fn eval(&self) -> <A as HasOut>::Out {
            self.0
        }
        fn wrapped(&self) -> Wrap<<A as HasOut>::Out> {
            Wrap(self.0)
        }
    }

    impl<A> Eval<A> for Sum
    where
        A: HasOut<Out = i64>,
        Lit: Eval<A>,
        Sum2: Eval<A>,
    {
        fn eval(&self) -> <A as HasOut>::Out {
            <Lit as Eval<A>>::eval(&self.0) + <Sum2 as Eval<A>>::eval(&self.1)
        }
        fn wrapped(&self) -> Wrap<<A as HasOut>::Out> {
            Wrap(<Self as Eval<A>>::eval(self))
        }
    }

    impl<A> Eval<A> for Sum2
    where
        A: HasOut<Out = i64>,
        Sum: Eval<A>,
    {
        fn eval(&self) -> <A as HasOut>::Out {
            self.0
        }
        fn wrapped(&self) -> Wrap<<A as HasOut>::Out> {
            Wrap(self.0)
        }
    }
}

#[test]
fn a_return_type_may_project_through_a_param_bound() {
    use ret::Eval;
    let e = ret::Sum(Box::new(ret::Lit(3)), Box::new(ret::Sum2(4)));
    assert_eq!(<_ as Eval<Tag>>::eval(&e), 7);
    assert_eq!(<_ as Eval<Tag>>::wrapped(&e).0, 7);
}

#[test]
fn the_cycle_still_works_through_a_leaf() {
    use ret::Eval;
    assert_eq!(<_ as Eval<Tag>>::eval(&ret::Lit(9)), 9);
}

// An argument position projects too. A where-predicate not about a param (`Wrap<A>: Clone`) must
// also reach the declaration, and must not be taken for a cycle edge.
#[decycle(structural)]
mod arg {
    use super::{HasOut, Wrap};

    #[decycle]
    pub trait Fold<A: HasOut> {
        fn fold(&self, seed: <A as HasOut>::Out, tag: Wrap<i64>) -> i64;
    }

    pub struct Node(pub i64, pub Box<Leaf>);
    pub struct Leaf(pub i64);

    impl<A> Fold<A> for Node
    where
        A: HasOut<Out = i64>,
        Wrap<i64>: Clone,
        Leaf: Fold<A>,
    {
        fn fold(&self, seed: <A as HasOut>::Out, tag: Wrap<i64>) -> i64 {
            self.0 + seed + <Leaf as Fold<A>>::fold(&self.1, seed, tag.clone()) + tag.0
        }
    }

    impl<A> Fold<A> for Leaf
    where
        A: HasOut<Out = i64>,
        Node: Fold<A>,
    {
        fn fold(&self, seed: <A as HasOut>::Out, _tag: Wrap<i64>) -> i64 {
            self.0 + seed
        }
    }
}

impl Clone for Wrap<i64> {
    fn clone(&self) -> Self {
        Wrap(self.0)
    }
}

#[test]
fn an_argument_may_project_through_a_param_bound() {
    use arg::Fold;
    let n = arg::Node(1, Box::new(arg::Leaf(2)));
    // 1 + 10 + (2 + 10) + 100
    assert_eq!(<_ as Fold<Tag>>::fold(&n, 10, Wrap(100)), 123);
}

// As `ret`, with the param bounded inline: `impl<A: HasOut<Out = i64>>`.
#[decycle(structural)]
mod inline_ret {
    use super::HasOut;

    #[decycle]
    pub trait Eval<A: HasOut> {
        fn eval(&self) -> <A as HasOut>::Out;
    }

    pub struct Lit(pub i64);
    pub struct Sum(pub Box<Lit>, pub Box<Sum2>);
    pub struct Sum2(pub i64);

    impl<A: HasOut<Out = i64>> Eval<A> for Lit {
        fn eval(&self) -> <A as HasOut>::Out {
            self.0
        }
    }

    impl<A: HasOut<Out = i64>> Eval<A> for Sum
    where
        Lit: Eval<A>,
        Sum2: Eval<A>,
    {
        fn eval(&self) -> <A as HasOut>::Out {
            <Lit as Eval<A>>::eval(&self.0) + <Sum2 as Eval<A>>::eval(&self.1)
        }
    }

    impl<A: HasOut<Out = i64>> Eval<A> for Sum2
    where
        Sum: Eval<A>,
    {
        fn eval(&self) -> <A as HasOut>::Out {
            self.0
        }
    }
}

#[test]
fn a_return_type_may_project_through_an_inline_param_bound() {
    use inline_ret::Eval;
    let e = inline_ret::Sum(Box::new(inline_ret::Lit(3)), Box::new(inline_ret::Sum2(4)));
    assert_eq!(<_ as Eval<Tag>>::eval(&e), 7);
}

// A premise that projects through a param bounded inline (`impl<A, H: Delims>`, then
// `<H as Delims>::Open: Count<A>`). The param is not the trait's own, so only the impl states its
// bound.
pub trait Delims {
    type Open: Default;
}
pub struct Brackets;
impl Delims for Brackets {
    type Open = premise::Paren;
}

#[decycle(structural)]
mod premise {
    use super::Delims;
    use core::marker::PhantomData;

    #[decycle]
    pub trait Count<A> {
        fn count(&self, depth: usize) -> i64;
    }

    #[derive(Default)]
    pub struct Paren;
    pub struct List<H>(pub PhantomData<H>);
    pub struct Item<H>(pub PhantomData<H>);

    impl<A> Count<A> for Paren {
        fn count(&self, _depth: usize) -> i64 {
            100
        }
    }

    impl<A, H: Delims> Count<A> for List<H>
    where
        Item<H>: Count<A>,
        <H as Delims>::Open: Count<A>,
    {
        fn count(&self, depth: usize) -> i64 {
            if depth == 0 {
                return 0;
            }
            let open = <H as Delims>::Open::default();
            <<H as Delims>::Open as Count<A>>::count(&open, depth)
                + <Item<H> as Count<A>>::count(&Item(PhantomData), depth - 1)
        }
    }

    impl<A, H: Delims> Count<A> for Item<H>
    where
        List<H>: Count<A>,
    {
        fn count(&self, depth: usize) -> i64 {
            1 + <List<H> as Count<A>>::count(&List(PhantomData), depth)
        }
    }
}

#[test]
fn a_premise_may_project_through_an_inline_param_bound() {
    use premise::Count;
    let l = premise::List::<Brackets>(core::marker::PhantomData);
    // Three rounds of 100 + 1.
    assert_eq!(<_ as Count<()>>::count(&l, 3), 303);
}

// The premise in its short form (`H::Open`), on a param that is also `?Sized` inline. The
// `?Sized` must reach the declaration too, as one in the `where` clause always did.
impl Delims for str {
    type Open = unsized_short::Paren;
}

#[decycle(structural)]
mod unsized_short {
    use super::Delims;
    use core::marker::PhantomData;

    #[decycle]
    pub trait Count<A> {
        fn count(&self, depth: usize) -> i64;
    }

    #[derive(Default)]
    pub struct Paren;
    pub struct List<H: ?Sized>(pub PhantomData<H>);
    pub struct Item<H: ?Sized>(pub PhantomData<H>);

    impl<A> Count<A> for Paren {
        fn count(&self, _depth: usize) -> i64 {
            100
        }
    }

    impl<A, H: ?Sized + Delims> Count<A> for List<H>
    where
        Item<H>: Count<A>,
        H::Open: Count<A>,
    {
        fn count(&self, depth: usize) -> i64 {
            if depth == 0 {
                return 0;
            }
            <H::Open as Count<A>>::count(&H::Open::default(), depth)
                + <Item<H> as Count<A>>::count(&Item(PhantomData), depth - 1)
        }
    }

    impl<A, H: ?Sized + Delims> Count<A> for Item<H>
    where
        List<H>: Count<A>,
    {
        fn count(&self, depth: usize) -> i64 {
            1 + <List<H> as Count<A>>::count(&List(PhantomData), depth)
        }
    }
}

#[test]
fn an_unsized_param_and_the_short_form_are_restated() {
    use unsized_short::Count;
    let l = unsized_short::List::<str>(core::marker::PhantomData);
    assert_eq!(<_ as Count<()>>::count(&l, 3), 303);
}

// A param bounded inline with a lifetime as well (`H: Delims + 'a`).
pub struct Braces;
impl Delims for Braces {
    type Open = outlives::Paren;
}

#[decycle(structural)]
mod outlives {
    use super::Delims;
    use core::marker::PhantomData;

    #[decycle]
    pub trait Count<A> {
        fn count(&self, depth: usize) -> i64;
    }

    #[derive(Default)]
    pub struct Paren;
    pub struct List<'a, H>(pub PhantomData<&'a H>);
    pub struct Item<'a, H>(pub PhantomData<&'a H>);

    impl<A> Count<A> for Paren {
        fn count(&self, _depth: usize) -> i64 {
            100
        }
    }

    impl<'a, A, H: Delims + 'a> Count<A> for List<'a, H>
    where
        Item<'a, H>: Count<A>,
        <H as Delims>::Open: Count<A> + 'a,
    {
        fn count(&self, depth: usize) -> i64 {
            if depth == 0 {
                return 0;
            }
            let open = <H as Delims>::Open::default();
            <<H as Delims>::Open as Count<A>>::count(&open, depth)
                + <Item<'a, H> as Count<A>>::count(&Item(PhantomData), depth - 1)
        }
    }

    impl<'a, A, H: Delims + 'a> Count<A> for Item<'a, H>
    where
        List<'a, H>: Count<A>,
    {
        fn count(&self, depth: usize) -> i64 {
            1 + <List<'a, H> as Count<A>>::count(&List(PhantomData), depth)
        }
    }
}

#[test]
fn a_param_with_a_lifetime_bound_is_restated() {
    use outlives::Count;
    let l = outlives::List::<Braces>(core::marker::PhantomData);
    assert_eq!(<_ as Count<()>>::count(&l, 3), 303);
}
