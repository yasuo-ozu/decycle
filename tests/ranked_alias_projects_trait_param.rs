//! Ranked: the generated `__Fp` fn-pointer alias carries the trait's type-param bounds, not only
//! the method's.
//!
//! The alias declares all params without bounds, then restates bounds in its `where` clause. A
//! bound that projects through a trait param also needs that param's bounds (else E0277, "the
//! trait bound `A: HasOut` is not satisfied").
//!
//! The shape needs all three of these:
//!
//! 1. `type Error` in the return type. `-> Result<i64, Self::Error>` puts `A` in the alias's
//!    signature. With a plain `i64`, `A` is dropped from the alias and no bound is missing.
//! 2. An associated function (no `self`), so the alias is keyed on `DclSelf`, like syan's
//!    `Parse::parse_stream`.
//! 3. A method-generic bound that projects through the trait param: `L: Sink<Out<A>>`, where
//!    `Out<A> = <A as HasOut>::Out`. It needs `A: HasOut` to be well-formed.
//!
//! `S: Src<Atom = A>` mirrors syan's `S: ParseStream<Atom = Atom>`.
//!
//! Adding `where A: HasOut` to the method does not work around it. This is the ranked twin of
//! `structural_body_trait_where.rs`.
#![allow(dead_code)]
use decycle::decycle;

pub trait HasOut {
    type Out;
}
pub struct Tag;
impl HasOut for Tag {
    type Out = i64;
}
pub type Out<A> = <A as HasOut>::Out;

pub trait Src {
    type Atom;
}
pub struct S0;
impl Src for S0 {
    type Atom = Tag;
}

pub trait Sink<T> {
    fn put(&mut self, v: T);
}
impl<T> Sink<T> for () {
    fn put(&mut self, _: T) {}
}
impl<T> Sink<T> for Vec<T> {
    fn put(&mut self, v: T) {
        self.push(v)
    }
}

#[decycle]
mod m {
    use super::{HasOut, Out, Sink, Src};

    #[decycle]
    pub trait Eval<A: HasOut> {
        type Error;
        fn eval<S: Src<Atom = A>, L: Sink<Out<A>>>(
            src: &mut S,
            sink: &mut L,
        ) -> Result<i64, Self::Error>;
    }

    pub struct Lit;
    pub struct Sum;

    impl<A: HasOut<Out = i64>> Eval<A> for Lit {
        type Error = ();
        fn eval<S: Src<Atom = A>, L: Sink<Out<A>>>(
            _src: &mut S,
            sink: &mut L,
        ) -> Result<i64, Self::Error> {
            sink.put(1);
            Ok(1)
        }
    }

    impl<A: HasOut<Out = i64>> Eval<A> for Sum
    where
        Lit: Eval<A>,
    {
        type Error = ();
        fn eval<S: Src<Atom = A>, L: Sink<Out<A>>>(
            src: &mut S,
            sink: &mut L,
        ) -> Result<i64, Self::Error> {
            sink.put(4);
            Ok(<Lit as Eval<A>>::eval(src, sink).unwrap_or(0) + 4)
        }
    }
}

#[test]
fn a_method_generic_bound_may_project_through_a_trait_param() {
    use m::Eval;
    let mut src = S0;
    assert_eq!(<m::Sum as Eval<Tag>>::eval(&mut src, &mut ()), Ok(5));
    // The collecting sink shows the param is passed through the cycle: 4 from `Sum`, then 1
    // from `Lit` across the cycle edge.
    let mut got: Vec<i64> = Vec::new();
    assert_eq!(<m::Sum as Eval<Tag>>::eval(&mut src, &mut got), Ok(5));
    assert_eq!(got, vec![4, 1]);
}
