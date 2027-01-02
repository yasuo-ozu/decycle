//! An impl may write an associated type's definition where the trait's signature names it
//! (`-> Result<Self, i64>` for `-> Result<Self, Self::Out>`), also for a trait with parameters.
//!
//! The ranked engine's public impl forwards to the ranked twin under a `where` clause
//! (`Self: MkRanked<Rank, P>`), and takes its associated types from it. When that clause names a
//! parameter, rustc does not see that the twin's `Out` is `i64`, so the impl's own signature did not
//! match the trait's (`E0053`). The public impl now uses the trait's signature. Each case runs
//! past the ranked floor, on both engines.
//!
//! The bodies call their siblings by path (`<B as Mk<P>>::mk`). By method syntax, a call through a
//! bound that fixes an associated type (`B: Mk<P, Out = i64>`) does not compile in the ranked
//! engine's copy of the body (`E0275`), which is another matter.

#![allow(dead_code)]

/// Emit `$items` in a ranked and a structural module, and run `$body` against each.
macro_rules! engines {
    ($name:ident { $($items:tt)* } run $body:block) => {
        mod $name {
            #[decycle::decycle]
            pub mod ranked {
                #[allow(unused_imports)]
                use super::super::*;
                $($items)*
            }
            #[decycle::decycle(structural)]
            pub mod structural {
                #[allow(unused_imports)]
                use super::super::*;
                $($items)*
            }
        }
        #[test]
        fn $name() {
            {
                use $name::ranked::*;
                $body
            }
            {
                use $name::structural::*;
                $body
            }
        }
    };
}

/// An input with an error type, for a projection through a trait parameter.
pub trait Source {
    type Error;
    fn next(&mut self) -> Result<u8, Self::Error>;
}

pub struct Bytes(pub Vec<u8>);

pub fn add7(x: u32) -> u32 {
    x + 7
}

impl Source for Bytes {
    type Error = ();
    fn next(&mut self) -> Result<u8, ()> {
        self.0.pop().ok_or(())
    }
}

// The case reported: a trait parameter, and `Self::Out` in the return type. `C` and `D` use what
// the sibling returns, through a bound that fixes its `Out`.
engines! {
    result_of_a_trait_parameter {
        #[decycle]
        pub trait Mk<P>: Sized {
            type Out;
            fn mk(p: &P, n: u32) -> Result<Self, Self::Out>;
        }
        pub struct A;
        pub struct B;
        pub struct C;
        pub struct D;
        impl<P> Mk<P> for A where B: Mk<P> {
            type Out = i64;
            fn mk(p: &P, n: u32) -> Result<Self, i64> {
                if n == 0 { Ok(A) } else { let _ = <B as Mk<P>>::mk(p, n - 1); Ok(A) }
            }
        }
        impl<P> Mk<P> for B where A: Mk<P> {
            type Out = i64;
            fn mk(p: &P, n: u32) -> Result<Self, i64> {
                if n == 0 { Ok(B) } else { let _ = <A as Mk<P>>::mk(p, n - 1); Ok(B) }
            }
        }
        impl<P> Mk<P> for C where D: Mk<P, Out = i64> {
            type Out = i64;
            fn mk(p: &P, n: u32) -> Result<Self, i64> {
                if n == 0 { Err(0) } else { <D as Mk<P>>::mk(p, n - 1).map(|_| C).map_err(|e| e + 1) }
            }
        }
        impl<P> Mk<P> for D where C: Mk<P, Out = i64> {
            type Out = i64;
            fn mk(p: &P, n: u32) -> Result<Self, i64> {
                if n == 0 { Err(0) } else { <C as Mk<P>>::mk(p, n - 1).map(|_| D).map_err(|e| e + 1) }
            }
        }
    }
    run {
        assert!(<A as Mk<u8>>::mk(&0, 50).is_ok());
        assert!(<B as Mk<u8>>::mk(&0, 51).is_ok());
        assert_eq!(<C as Mk<u8>>::mk(&0, 50).err(), Some(50));
    }
}

// A trait without parameters, and a generic self type: the `where` clause names `S`.
engines! {
    generic_self_type {
        #[decycle]
        pub trait Vis {
            type Out;
            fn visit(&self, n: u32) -> Self::Out;
        }
        pub struct A<S>(pub S);
        pub struct B<S>(pub S);
        impl<S: Copy> Vis for A<S> where B<S>: Vis<Out = i64> {
            type Out = i64;
            fn visit(&self, n: u32) -> i64 {
                if n == 0 { 0 } else { <B<S> as Vis>::visit(&B(self.0), n - 1) + 1 }
            }
        }
        impl<S: Copy> Vis for B<S> where A<S>: Vis<Out = i64> {
            type Out = i64;
            fn visit(&self, n: u32) -> i64 {
                if n == 0 { 0 } else { <A<S> as Vis>::visit(&A(self.0), n - 1) + 1 }
            }
        }
    }
    run {
        assert_eq!(A(1u8).visit(50), 50);
    }
}

// The trait's method parameter is named like the impl's parameter (`T`), so the public impl's copy
// of the trait's signature renames it.
engines! {
    method_generics {
        #[decycle]
        pub trait Conv<P> {
            type Out;
            fn conv<T: Into<u64>>(&self, p: &P, t: T, n: u32) -> Self::Out;
        }
        pub struct A;
        pub struct B;
        impl<T> Conv<T> for A where B: Conv<T, Out = u64> {
            type Out = u64;
            fn conv<U: Into<u64>>(&self, p: &T, t: U, n: u32) -> u64 {
                if n == 0 { t.into() } else { <B as Conv<T>>::conv(&B, p, t, n - 1) + 1 }
            }
        }
        impl<T> Conv<T> for B where A: Conv<T, Out = u64> {
            type Out = u64;
            fn conv<U: Into<u64>>(&self, p: &T, t: U, n: u32) -> u64 {
                if n == 0 { t.into() } else { <A as Conv<T>>::conv(&A, p, t, n - 1) + 1 }
            }
        }
    }
    run {
        assert_eq!(A.conv(&(), 7u8, 50), 57);
    }
}

// A lifetime parameter of the trait, an elided lifetime, and a by-value `self`.
engines! {
    lifetimes_and_receivers {
        #[decycle]
        pub trait Walk<'a, P>: Sized {
            type Out;
            fn walk(&self, s: &'a str, p: &P, n: u32) -> (&'a str, Self::Out);
            fn first(&self, s: &str) -> Self::Out;
            fn into_out(self, n: u32) -> Self::Out;
        }
        pub struct A;
        pub struct B;
        impl<'s, Q> Walk<'s, Q> for A where B: Walk<'s, Q> {
            type Out = usize;
            fn walk(&self, s: &'s str, p: &Q, n: u32) -> (&'s str, usize) {
                if n == 0 {
                    (s, 0)
                } else {
                    (<B as Walk<'s, Q>>::walk(&B, s, p, n - 1).0, n as usize)
                }
            }
            fn first(&self, s: &str) -> usize {
                s.len()
            }
            fn into_out(self, n: u32) -> usize {
                if n > 0 {
                    let _ = <B as Walk<'s, Q>>::into_out(B, n - 1);
                }
                n as usize
            }
        }
        impl<'s, Q> Walk<'s, Q> for B where A: Walk<'s, Q> {
            type Out = usize;
            fn walk(&self, s: &'s str, p: &Q, n: u32) -> (&'s str, usize) {
                if n == 0 {
                    (s, 0)
                } else {
                    (<A as Walk<'s, Q>>::walk(&A, s, p, n - 1).0, n as usize)
                }
            }
            fn first(&self, s: &str) -> usize {
                s.len() + 1
            }
            fn into_out(self, n: u32) -> usize {
                if n > 0 {
                    let _ = <A as Walk<'s, Q>>::into_out(A, n - 1);
                }
                n as usize
            }
        }
    }
    run {
        let text = String::from("abc");
        assert_eq!(A.walk(&text, &(), 50), ("abc", 50));
        assert_eq!(<A as Walk<'_, ()>>::first(&A, "xy"), 2);
        assert_eq!(<A as Walk<'_, ()>>::into_out(A, 50), 50);
    }
}

// An `impl Trait` argument, a default method the impls keep, and a const parameter of the trait.
engines! {
    impl_trait_default_and_const {
        #[decycle]
        pub trait Feed<P, const N: usize> {
            type Out;
            fn feed(&self, p: &P, f: impl Fn(u32) -> u32, n: u32) -> (Self::Out, [u8; N]);
            fn width(&self) -> usize {
                N
            }
        }
        pub struct A;
        pub struct B;
        impl<Q, const M: usize> Feed<Q, M> for A where B: Feed<Q, M, Out = u32> {
            type Out = u32;
            fn feed(&self, p: &Q, f: impl Fn(u32) -> u32, n: u32) -> (u32, [u8; M]) {
                if n == 0 {
                    (f(0), [0; M])
                } else {
                    let (k, a) = <B as Feed<Q, M>>::feed(&B, p, f, n - 1);
                    (k + 1, a)
                }
            }
        }
        impl<Q, const M: usize> Feed<Q, M> for B where A: Feed<Q, M, Out = u32> {
            type Out = u32;
            fn feed(&self, p: &Q, f: impl Fn(u32) -> u32, n: u32) -> (u32, [u8; M]) {
                if n == 0 {
                    (f(0), [0; M])
                } else {
                    let (k, a) = <A as Feed<Q, M>>::feed(&A, p, f, n - 1);
                    (k + 1, a)
                }
            }
        }
    }
    run {
        // A named fn: a closure cannot key the re-entry registry (see `tests/limitation.rs`).
        assert_eq!(Feed::<(), 2>::feed(&A, &(), crate::add7, 50), (57, [0, 0]));
        assert_eq!(Feed::<(), 3>::width(&B), 3);
    }
}

// A projection through the trait's parameter (`P::Error`), which reads `Q::Error` in a generic
// impl. An impl at a concrete argument keeps its own signature (`<Bytes as Source>::Error` cannot
// be spelled `P::Error`), and needs nothing more: its `where` clause names no parameter.
engines! {
    projection_through_a_parameter {
        #[decycle]
        pub trait Parse<P: crate::Source> {
            type Out;
            fn parse(&self, p: &mut P, n: u32) -> Result<Self::Out, P::Error>;
        }
        pub struct A;
        pub struct B;
        pub struct C;
        pub struct D;
        impl<Q: crate::Source> Parse<Q> for A where B: Parse<Q, Out = i64> {
            type Out = i64;
            fn parse(&self, p: &mut Q, n: u32) -> Result<i64, Q::Error> {
                if n == 0 { p.next().map(i64::from) } else { Ok(<B as Parse<Q>>::parse(&B, p, n - 1)? + 1) }
            }
        }
        impl<Q: crate::Source> Parse<Q> for B where A: Parse<Q, Out = i64> {
            type Out = i64;
            fn parse(&self, p: &mut Q, n: u32) -> Result<i64, Q::Error> {
                if n == 0 { p.next().map(i64::from) } else { Ok(<A as Parse<Q>>::parse(&A, p, n - 1)? + 1) }
            }
        }
        impl Parse<crate::Bytes> for C where D: Parse<crate::Bytes, Out = i64> {
            type Out = i64;
            fn parse(&self, p: &mut crate::Bytes, n: u32) -> Result<i64, ()> {
                if n == 0 {
                    p.next().map(i64::from)
                } else {
                    Ok(<D as Parse<crate::Bytes>>::parse(&D, p, n - 1)? + 1)
                }
            }
        }
        impl Parse<crate::Bytes> for D where C: Parse<crate::Bytes, Out = i64> {
            type Out = i64;
            fn parse(&self, p: &mut crate::Bytes, n: u32) -> Result<i64, ()> {
                if n == 0 {
                    p.next().map(i64::from)
                } else {
                    Ok(<C as Parse<crate::Bytes>>::parse(&C, p, n - 1)? + 1)
                }
            }
        }
    }
    run {
        assert_eq!(A.parse(&mut crate::Bytes(vec![4]), 50), Ok(54));
        assert_eq!(C.parse(&mut crate::Bytes(vec![4]), 50), Ok(54));
        assert_eq!(C.parse(&mut crate::Bytes(vec![]), 50), Err(()));
    }
}

// ---- a trait signature that would mean something else in the impl ----------------------------

/// Run `f` on a thread of its own, whose re-entry registry is empty.
fn fresh<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    std::thread::spawn(f).join().unwrap()
}

/// Like `engines!`, with the ranked module also at `recurse_level = 1` and `2`, and each run on a
/// fresh thread.
macro_rules! levels {
    ($name:ident { $($items:tt)* } run $body:block) => {
        mod $name {
            #[decycle::decycle]
            pub mod ranked {
                #[allow(unused_imports)]
                use super::super::*;
                $($items)*
            }
            #[decycle::decycle(recurse_level = 1)]
            pub mod ranked_l1 {
                #[allow(unused_imports)]
                use super::super::*;
                $($items)*
            }
            #[decycle::decycle(recurse_level = 2)]
            pub mod ranked_l2 {
                #[allow(unused_imports)]
                use super::super::*;
                $($items)*
            }
            #[decycle::decycle(structural)]
            pub mod structural {
                #[allow(unused_imports)]
                use super::super::*;
                $($items)*
            }
        }
        #[test]
        fn $name() {
            fresh(|| {
                use $name::ranked::*;
                $body
            });
            fresh(|| {
                use $name::ranked_l1::*;
                $body
            });
            fresh(|| {
                use $name::ranked_l2::*;
                $body
            });
            fresh(|| {
                use $name::structural::*;
                $body
            });
        }
    };
}

// The trait's `for<'a>` is renamed apart from the impl's `'a`. Pasted as written, it shadowed it
// (`E0496`).
levels! {
    binder_named_like_an_impl_lifetime {
        #[decycle]
        pub trait Walk {
            fn walk(&self, f: &mut dyn for<'a> FnMut(&'a str), n: u32) -> u32;
        }
        pub struct A<'a>(pub &'a str);
        pub struct B<'a>(pub &'a str);
        impl<'a> Walk for A<'a> where B<'a>: Walk {
            fn walk(&self, f: &mut dyn for<'x> FnMut(&'x str), n: u32) -> u32 {
                f(self.0);
                if n == 0 { 0 } else { B(self.0).walk(f, n - 1) + 1 }
            }
        }
        impl<'a> Walk for B<'a> where A<'a>: Walk {
            fn walk(&self, f: &mut dyn for<'x> FnMut(&'x str), n: u32) -> u32 {
                if n == 0 { 0 } else { A(self.0).walk(f, n - 1) + 1 }
            }
        }
    }
    run {
        let s = String::from("ab");
        let mut total = 0;
        assert_eq!(A(&s).walk(&mut |x: &str| total += x.len(), 50), 50);
        assert_eq!(total, 52);
    }
}

// A trait argument that brings the impl's `'a` under the trait's `for<'a>`: the binder is renamed
// first, so it does not capture it.
levels! {
    binder_over_a_trait_argument {
        #[decycle]
        pub trait Eval<C> {
            fn eval(&self, c: C, k: &dyn for<'a> Fn(&'a C) -> i64, n: u32) -> i64;
        }
        pub struct A;
        pub struct B;
        impl<'a> Eval<&'a str> for A where B: Eval<&'a str> {
            fn eval(&self, c: &'a str, k: &dyn for<'x> Fn(&'x &'a str) -> i64, n: u32) -> i64 {
                if n == 0 { k(&c) } else { B.eval(c, k, n - 1) + 1 }
            }
        }
        impl<'a> Eval<&'a str> for B where A: Eval<&'a str> {
            fn eval(&self, c: &'a str, k: &dyn for<'x> Fn(&'x &'a str) -> i64, n: u32) -> i64 {
                if n == 0 { k(&c) } else { A.eval(c, k, n - 1) + 1 }
            }
        }
    }
    run {
        let s = String::from("abc");
        assert_eq!(A.eval(&s, &|c: &&str| c.len() as i64, 50), 53);
    }
}

// No `&self`, and an elided output lifetime: it is the one input lifetime. With `P = &'a str` there
// are two (`E0106`), so the impl's own signature is used.
levels! {
    elided_output_without_self {
        #[decycle]
        pub trait Pick<P> {
            fn pick(p: P, q: &u8, n: u32) -> &u8;
        }
        pub struct A;
        pub struct B;
        impl<'a> Pick<&'a str> for A where B: Pick<&'a str> {
            fn pick<'q>(p: &'a str, q: &'q u8, n: u32) -> &'q u8 {
                if n == 0 { q } else { <B as Pick<&'a str>>::pick(p, q, n - 1) }
            }
        }
        impl<'a> Pick<&'a str> for B where A: Pick<&'a str> {
            fn pick<'q>(p: &'a str, q: &'q u8, n: u32) -> &'q u8 {
                if n == 0 { q } else { <A as Pick<&'a str>>::pick(p, q, n - 1) }
            }
        }
    }
    run {
        let s = String::from("x");
        assert_eq!(*<A as Pick<&str>>::pick(&s, &7, 50), 7);
    }
}

// The trait's `Q` is the module's struct, the impl's `Q` a parameter, so the impl's own signature
// is used. Pasted as written, `Q` meant the parameter (`E0053`).
levels! {
    item_named_like_an_impl_parameter {
        pub struct Q(pub i64);
        #[decycle]
        pub trait Eval {
            fn eval(&self, q: &Q, n: u32) -> i64;
        }
        pub struct A<Q>(pub Q);
        pub struct B<Q>(pub Q);
        impl<Q: Copy> Eval for A<Q> where B<Q>: Eval {
            fn eval(&self, q: &self::Q, n: u32) -> i64 {
                if n == 0 { q.0 } else { B(self.0).eval(q, n - 1) + 1 }
            }
        }
        impl<Q: Copy> Eval for B<Q> where A<Q>: Eval {
            fn eval(&self, q: &self::Q, n: u32) -> i64 {
                if n == 0 { q.0 } else { A(self.0).eval(q, n - 1) + 1 }
            }
        }
    }
    run {
        assert_eq!(A(1u8).eval(&Q(5), 50), 55);
    }
}
