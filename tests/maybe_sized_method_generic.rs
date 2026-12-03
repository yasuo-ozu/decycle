//! A cycle method whose own generic param is `?Sized`.
//!
//! The `__Fp_` alias already declares each method type param `?Sized`. Copying the user's
//! `?Sized` into its `where` clause too gives a duplicate relaxed bound (E0203). This is a common
//! parser shape: the stream is passed as `&mut S`, and `?Sized` lets `S` be `dyn Stream`. The
//! tests cover the param with and without `?Sized`, past the rank floor.

use decycle::decycle;

/// How deep the tests drive the cycle past the rank floor.
///
/// The point is the shape, not the depth: a re-entry fn pointer with wide-pointer arguments
/// (`[u8]`, `dyn Stream<Atom = u8>`) crossing the floor. Miri is about 100x slower, so it uses a
/// smaller depth that still crosses the floor many times. No other target sends a wide pointer
/// across the floor, so this one is in the miri job.
#[cfg(not(miri))]
const DEPTH: usize = 2000;
#[cfg(miri)]
const DEPTH: usize = 60;

pub trait Stream {
    type Atom;
    fn next(&mut self) -> Option<Self::Atom>;
}
impl<T: ?Sized + Stream> Stream for &'_ mut T {
    type Atom = T::Atom;
    fn next(&mut self) -> Option<Self::Atom> {
        T::next(self)
    }
}
pub struct Src(pub std::vec::IntoIter<u8>);
impl Stream for Src {
    type Atom = u8;
    fn next(&mut self) -> Option<u8> {
        self.0.next()
    }
}

/// The method generic has `?Sized`.
#[decycle]
mod relaxed {
    use super::Stream;

    #[decycle]
    pub trait Parse<Atom>: Sized {
        type Error;
        fn parse_stream<S: Stream<Atom = Atom> + ?Sized>(s: &mut S) -> Result<Self, Self::Error>;
    }

    pub struct A(pub Box<B>);
    pub struct B(pub Option<Box<A>>);

    impl<Atom> Parse<Atom> for A
    where
        B: Parse<Atom>,
    {
        type Error = ();
        fn parse_stream<S: Stream<Atom = Atom> + ?Sized>(s: &mut S) -> Result<Self, Self::Error> {
            Ok(A(Box::new(
                <B as Parse<Atom>>::parse_stream(&mut *s).map_err(|_| ())?,
            )))
        }
    }

    impl<Atom> Parse<Atom> for B
    where
        A: Parse<Atom>,
    {
        type Error = ();
        fn parse_stream<S: Stream<Atom = Atom> + ?Sized>(s: &mut S) -> Result<Self, Self::Error> {
            match s.next() {
                Some(_) => Ok(B(Some(Box::new(
                    <A as Parse<Atom>>::parse_stream(&mut *s).map_err(|_| ())?,
                )))),
                None => Ok(B(None)),
            }
        }
    }
}

/// The same cycle with a plain `Sized` method generic.
#[decycle]
mod sized {
    use super::Stream;

    #[decycle]
    pub trait Parse<Atom>: Sized {
        type Error;
        fn parse_stream<S: Stream<Atom = Atom>>(s: &mut S) -> Result<Self, Self::Error>;
    }

    pub struct A(pub Box<B>);
    pub struct B(pub Option<Box<A>>);

    impl<Atom> Parse<Atom> for A
    where
        B: Parse<Atom>,
    {
        type Error = ();
        fn parse_stream<S: Stream<Atom = Atom>>(s: &mut S) -> Result<Self, Self::Error> {
            Ok(A(Box::new(
                <B as Parse<Atom>>::parse_stream(&mut *s).map_err(|_| ())?,
            )))
        }
    }

    impl<Atom> Parse<Atom> for B
    where
        A: Parse<Atom>,
    {
        type Error = ();
        fn parse_stream<S: Stream<Atom = Atom>>(s: &mut S) -> Result<Self, Self::Error> {
            match s.next() {
                Some(_) => Ok(B(Some(Box::new(
                    <A as Parse<Atom>>::parse_stream(&mut *s).map_err(|_| ())?,
                )))),
                None => Ok(B(None)),
            }
        }
    }
}

fn depth_relaxed(a: &relaxed::A) -> usize {
    let (mut d, mut cur) = (0usize, &*a.0);
    while let Some(inner) = &cur.0 {
        d += 1;
        cur = &*inner.0;
    }
    d
}

fn depth_sized(a: &sized::A) -> usize {
    let (mut d, mut cur) = (0usize, &*a.0);
    while let Some(inner) = &cur.0 {
        d += 1;
        cur = &*inner.0;
    }
    d
}

#[test]
fn maybe_sized_method_generic_is_unbounded() {
    use relaxed::Parse;
    let mut src = Src(vec![1u8; DEPTH].into_iter());
    let a = <relaxed::A as Parse<u8>>::parse_stream(&mut src).unwrap();
    assert_eq!(depth_relaxed(&a), DEPTH);
}

/// `?Sized` matters here: the same cycle driven through a trait object.
#[test]
fn maybe_sized_method_generic_accepts_a_trait_object() {
    use relaxed::Parse;
    let mut src = Src(vec![1u8; 64].into_iter());
    let dynamic: &mut dyn Stream<Atom = u8> = &mut src;
    let a = <relaxed::A as Parse<u8>>::parse_stream(dynamic).unwrap();
    assert_eq!(depth_relaxed(&a), 64);
}

#[test]
fn sized_method_generic_still_works() {
    use sized::Parse;
    let mut src = Src(vec![1u8; DEPTH].into_iter());
    let a = <sized::A as Parse<u8>>::parse_stream(&mut src).unwrap();
    assert_eq!(depth_sized(&a), DEPTH);
}

// ── neighbouring shapes ───────────────────────────────────────────────────────────────────────
//
// `only_bound` and `two_generics` fail without the fix. `where_clause` does not, because method
// where-predicates take another path. It is kept as a guard.

/// `?Sized` as the param's only bound. After filtering, nothing is left, so the alias must emit no
/// `where` predicate for the param, not an empty one. `S` is `[u8]` here.
#[decycle]
mod only_bound {
    #[decycle]
    pub trait Walk: Sized {
        type Error;
        fn walk<S: ?Sized + AsRef<[u8]>>(s: &S, n: usize) -> Result<Self, Self::Error>;
    }

    pub struct A(pub Box<B>);
    pub struct B(pub Option<Box<A>>);

    impl Walk for A
    where
        B: Walk,
    {
        type Error = ();
        fn walk<S: ?Sized + AsRef<[u8]>>(s: &S, n: usize) -> Result<Self, Self::Error> {
            Ok(A(Box::new(<B as Walk>::walk(s, n).map_err(|_| ())?)))
        }
    }

    impl Walk for B
    where
        A: Walk,
    {
        type Error = ();
        fn walk<S: ?Sized + AsRef<[u8]>>(s: &S, n: usize) -> Result<Self, Self::Error> {
            if n == 0 {
                Ok(B(None))
            } else {
                Ok(B(Some(Box::new(
                    <A as Walk>::walk(s, n - 1).map_err(|_| ())?,
                ))))
            }
        }
    }
}

/// Two method generics, only one relaxed. The filter must not touch the other.
#[decycle]
mod two_generics {
    use super::Stream;

    #[decycle]
    pub trait Parse<Atom>: Sized {
        type Error;
        fn parse_stream<S: Stream<Atom = Atom> + ?Sized, T: Clone>(
            s: &mut S,
            t: T,
        ) -> Result<Self, Self::Error>;
    }

    pub struct A(pub Box<B>);
    pub struct B(pub Option<Box<A>>);

    impl<Atom> Parse<Atom> for A
    where
        B: Parse<Atom>,
    {
        type Error = ();
        fn parse_stream<S: Stream<Atom = Atom> + ?Sized, T: Clone>(
            s: &mut S,
            t: T,
        ) -> Result<Self, Self::Error> {
            Ok(A(Box::new(
                <B as Parse<Atom>>::parse_stream(&mut *s, t).map_err(|_| ())?,
            )))
        }
    }

    impl<Atom> Parse<Atom> for B
    where
        A: Parse<Atom>,
    {
        type Error = ();
        fn parse_stream<S: Stream<Atom = Atom> + ?Sized, T: Clone>(
            s: &mut S,
            t: T,
        ) -> Result<Self, Self::Error> {
            match s.next() {
                Some(_) => Ok(B(Some(Box::new(
                    <A as Parse<Atom>>::parse_stream(&mut *s, t).map_err(|_| ())?,
                )))),
                None => Ok(B(None)),
            }
        }
    }
}

/// `?Sized` in a `where` clause instead of inline. Method where-predicates are carried separately,
/// so this never had the bug. It is kept so both spellings keep working.
#[decycle]
mod where_clause {
    use super::Stream;

    #[decycle]
    pub trait Parse<Atom>: Sized {
        type Error;
        fn parse_stream<S>(s: &mut S) -> Result<Self, Self::Error>
        where
            S: Stream<Atom = Atom> + ?Sized;
    }

    pub struct A(pub Box<B>);
    pub struct B(pub Option<Box<A>>);

    impl<Atom> Parse<Atom> for A
    where
        B: Parse<Atom>,
    {
        type Error = ();
        fn parse_stream<S>(s: &mut S) -> Result<Self, Self::Error>
        where
            S: Stream<Atom = Atom> + ?Sized,
        {
            Ok(A(Box::new(
                <B as Parse<Atom>>::parse_stream(&mut *s).map_err(|_| ())?,
            )))
        }
    }

    impl<Atom> Parse<Atom> for B
    where
        A: Parse<Atom>,
    {
        type Error = ();
        fn parse_stream<S>(s: &mut S) -> Result<Self, Self::Error>
        where
            S: Stream<Atom = Atom> + ?Sized,
        {
            match s.next() {
                Some(_) => Ok(B(Some(Box::new(
                    <A as Parse<Atom>>::parse_stream(&mut *s).map_err(|_| ())?,
                )))),
                None => Ok(B(None)),
            }
        }
    }
}

#[test]
fn relaxation_as_the_only_bound_is_unbounded() {
    use only_bound::Walk;
    let src: &[u8] = b"unsized"; // `S = [u8]`: the relaxation is doing real work
    let a = <only_bound::A as Walk>::walk(src, DEPTH).unwrap();
    let (mut d, mut cur) = (0usize, &*a.0);
    while let Some(inner) = &cur.0 {
        d += 1;
        cur = &*inner.0;
    }
    assert_eq!(d, DEPTH);
}

#[test]
fn a_second_unrelaxed_method_generic_is_undisturbed() {
    use two_generics::Parse;
    let mut src = Src(vec![1u8; DEPTH].into_iter());
    let a = <two_generics::A as Parse<u8>>::parse_stream(&mut src, "carried").unwrap();
    let (mut d, mut cur) = (0usize, &*a.0);
    while let Some(inner) = &cur.0 {
        d += 1;
        cur = &*inner.0;
    }
    assert_eq!(d, DEPTH);
}

#[test]
fn the_where_clause_spelling_also_works() {
    use where_clause::Parse;
    let mut src = Src(vec![1u8; DEPTH].into_iter());
    let a = <where_clause::A as Parse<u8>>::parse_stream(&mut src).unwrap();
    let (mut d, mut cur) = (0usize, &*a.0);
    while let Some(inner) = &cur.0 {
        d += 1;
        cur = &*inner.0;
    }
    assert_eq!(d, DEPTH);
}
