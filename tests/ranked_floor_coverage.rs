//! Runs past the floor of the ranked engine whose re-entry fn the frame that reaches the floor
//! cannot register. Each used to compile and then panic there ("re-entry fn not registered before
//! the floor was reached"). Now another frame registers the fn first: one further up the cycle, the
//! final impl on entry, or the frame naming a wrapper under `for<..>`. Where none can, the build
//! fails instead (the `floor_coverage` cases in `tests/ui.rs`).
//!
//! Each run is on a thread of its own: the registry is per thread, and a slot that a run creates
//! stays after it, so a later run on the same thread could pass where the first one panics.

// A three-member cycle through a bound more general than the target's header: `B` implements
// `Tr<V>` only at `V = (T, u8)`, so neither `X` nor `A` can register the fn of the member it
// calls. Only `B`'s frames can name `A: Tr<(T, u8)>`, and they register it too. From
// `recurse_level = 3` on, a descent passes a frame of `B` before any floor (at 1 and 2 the build
// fails, the `ranked_floor_general_bound` case). `X` calls `A` by `Tr::<V>::count`, with no self
// type: it is still `A`'s bound, not a call on `Self`.
macro_rules! general_bound {
    ($name:ident [$($args:tt)*]) => {
        mod $name {
            #[decycle::decycle($($args)*)]
            pub mod m {
                #[decycle]
                pub trait Tr<V> {
                    fn count(&self) -> usize;
                }
                pub struct X(pub Option<Box<A>>);
                pub struct A(pub Option<Box<B>>);
                pub struct B(pub Option<Box<X>>);

                impl<V> Tr<V> for X
                where
                    A: Tr<V>,
                {
                    fn count(&self) -> usize {
                        1 + self.0.as_ref().map_or(0, |a| Tr::<V>::count(&**a))
                    }
                }
                impl<V> Tr<V> for A
                where
                    B: Tr<V>,
                {
                    fn count(&self) -> usize {
                        1 + self.0.as_ref().map_or(0, |b| <B as Tr<V>>::count(b))
                    }
                }
                impl<T> Tr<(T, u8)> for B
                where
                    X: Tr<(T, u8)>,
                {
                    fn count(&self) -> usize {
                        1 + self.0.as_ref().map_or(0, |x| <X as Tr<(T, u8)>>::count(x))
                    }
                }
            }

            #[test]
            fn runs_past_the_floor() {
                use m::*;
                let n = std::thread::spawn(|| {
                    let mut x = X(None);
                    for _ in 0..100 {
                        x = X(Some(Box::new(A(Some(Box::new(B(Some(Box::new(x)))))))));
                    }
                    <X as Tr<(u16, u8)>>::count(&x)
                })
                .join()
                .unwrap();
                assert_eq!(n, 301);
                let n = std::thread::spawn(|| {
                    let mut a = A(None);
                    for _ in 0..100 {
                        a = A(Some(Box::new(B(Some(Box::new(X(Some(Box::new(a)))))))));
                    }
                    <A as Tr<(u16, u8)>>::count(&a)
                })
                .join()
                .unwrap();
                assert_eq!(n, 301);
            }
        }
    };
}

general_bound!(general_bound []);
general_bound!(general_bound_level_3[recurse_level = 3]);

// A cycle through a wrapper the module implements, bounded under `for<..>`, with the parts'
// premises written by hand. `List` names the wrapper, and registers the chain below it:
// `&'r Item`, `Item`, `&'r Open` and `&'r Close`, whose frames (of `impl for &'x X`) register
// nothing. Without a binder this was already so.
macro_rules! binder_wrapper {
    ($name:ident [$($args:tt)*]) => {
        mod $name {
            use decycle::decycle;

            #[decycle]
            pub trait Tr<A> {
                fn f(&self, a: &A, d: u32) -> u32;
            }

            pub struct Open;
            impl Tr<u8> for Open {
                fn f(&self, _: &u8, _: u32) -> u32 {
                    10
                }
            }
            pub struct Close;
            impl Tr<u8> for Close {
                fn f(&self, _: &u8, _: u32) -> u32 {
                    20
                }
            }

            pub struct Group<T, O, C>(pub T, pub O, pub C);

            #[decycle($($args)*)]
            pub mod m {
                #[decycle]
                use super::Tr;
                use super::{Close, Group, Open};

                impl<'x, A, X: Tr<A>> Tr<A> for &'x X {
                    fn f(&self, a: &A, d: u32) -> u32 {
                        (**self).f(a, d)
                    }
                }

                impl<A, T: Tr<A>, O: Tr<A>, C: Tr<A>> Tr<A> for Group<T, O, C> {
                    fn f(&self, a: &A, d: u32) -> u32 {
                        self.0.f(a, d) + self.1.f(a, d) + self.2.f(a, d)
                    }
                }

                pub struct List;
                pub struct Item;

                impl<A> Tr<A> for List
                where
                    for<'r> Group<&'r Item, &'r Open, &'r Close>: Tr<A>,
                    Open: Tr<A>,
                    Close: Tr<A>,
                {
                    fn f(&self, a: &A, d: u32) -> u32 {
                        Group(&Item, &Open, &Close).f(a, d)
                    }
                }

                impl<A> Tr<A> for Item
                where
                    List: Tr<A>,
                {
                    fn f(&self, a: &A, d: u32) -> u32 {
                        if d == 0 {
                            1
                        } else {
                            List.f(a, d - 1) + 1
                        }
                    }
                }
            }

            #[test]
            fn runs_past_the_floor() {
                let n = std::thread::spawn(|| m::List.f(&0u8, 200)).join().unwrap();
                assert_eq!(n, 31 * 201);
                let n = std::thread::spawn(|| m::Item.f(&0u8, 200)).join().unwrap();
                assert_eq!(n, 31 * 200 + 1);
                assert_eq!(m::List.f(&0u8, 0), 31);
            }
        }
    };
}

binder_wrapper!(binder_wrapper []);
binder_wrapper!(binder_wrapper_level_1[recurse_level = 1]);

// `B` calls itself, and its frames cannot register its own fn: its chain needs `&'a str: Clone`,
// which names `A`'s lifetime and is not copied over. Its final impl registers it on entry, so the
// descent of calls on `Self` finds it at the floor.
macro_rules! self_call {
    ($name:ident [$($args:tt)*]) => {
        mod $name {
            #[decycle::decycle($($args)*)]
            pub mod m {
                #[decycle]
                pub trait Tr {
                    fn f(&self, n: usize) -> usize;
                }
                pub struct A(pub Box<B>);
                pub struct B(pub usize);
                impl<'a> Tr for A
                where
                    B: Tr,
                    &'a str: Clone,
                {
                    fn f(&self, n: usize) -> usize {
                        self.0.f(n) + 1
                    }
                }
                impl Tr for B
                where
                    A: Tr,
                {
                    fn f(&self, n: usize) -> usize {
                        if n == 0 {
                            self.0
                        } else {
                            B(self.0).f(n - 1) + 1
                        }
                    }
                }
            }

            #[test]
            fn runs_past_the_floor() {
                use m::*;
                let n = std::thread::spawn(|| B(7).f(300)).join().unwrap();
                assert_eq!(n, 307);
                let n = std::thread::spawn(|| A(Box::new(B(7))).f(300)).join().unwrap();
                assert_eq!(n, 308);
            }
        }
    };
}

self_call!(self_call []);
self_call!(self_call_level_2[recurse_level = 2]);

/// A trait with an associated type, for a premise on a projection (`T::Out: Clone`).
pub trait Kind {
    type Out;
}
pub struct Leaf;
impl Kind for Leaf {
    type Out = u8;
}
impl Kind for u32 {
    type Out = u8;
}

// `Expr` cannot register `Term<Leaf>`: the premise `T::Out: Clone` is not copied to it. `Term<T>`
// registers `Term<T>`, which is `Term<Leaf>` only when `T = Leaf`. So at `recurse_level = 2` a run
// that enters at `Term<u32>` met `Term<Leaf>`'s floor with no frame registering it. Now the frames
// of `Term<T>` also register `Term<Leaf>`, which their chain reaches. (At `recurse_level = 1` a
// run that enters at `Expr` meets the floor at once, and the build fails, as it did before.)
macro_rules! other_instantiation {
    ($name:ident [$($args:tt)*]) => {
        mod $name {
            #[decycle::decycle($($args)*)]
            pub mod m {
                use crate::{Kind, Leaf};
                #[decycle]
                pub trait Eval {
                    fn eval(&self, n: u32) -> u32;
                }
                #[decycle]
                pub trait Size<T> {
                    fn size(&self, t: &T, n: u32) -> u32;
                }
                pub struct Expr;
                pub struct Term;
                impl Eval for Expr
                where
                    Term: Size<Leaf>,
                {
                    fn eval(&self, n: u32) -> u32 {
                        if n == 0 {
                            0
                        } else {
                            Term.size(&Leaf, n - 1) + 1
                        }
                    }
                }
                impl<T> Size<T> for Term
                where
                    T: Kind,
                    Expr: Eval,
                    T::Out: Clone,
                {
                    fn size(&self, _t: &T, n: u32) -> u32 {
                        if n == 0 {
                            0
                        } else {
                            Expr.eval(n - 1) + 1
                        }
                    }
                }
            }

            #[test]
            fn runs_past_the_floor() {
                use m::*;
                let n = std::thread::spawn(|| Term.size(&7u32, 300)).join().unwrap();
                assert_eq!(n, 300);
                let n = std::thread::spawn(|| Expr.eval(300)).join().unwrap();
                assert_eq!(n, 300);
            }
        }
    };
}

other_instantiation!(other_instantiation_level_2[recurse_level = 2]);

// The `general_bound` cycle with `A`'s body calling `B` twice by method syntax, on closure
// parameters. Such a receiver is no value of `A`, so decycle does not read the calls as calls on
// `Self`. It used to, and reported them ("a call on `Self` here finds no re-entry fn"), though the
// program runs.
macro_rules! calls_by_method {
    ($name:ident [$($args:tt)*]) => {
        mod $name {
            #[decycle::decycle($($args)*)]
            pub mod m {
                #[decycle]
                pub trait Tr<V> {
                    fn count(&self) -> usize;
                }
                pub struct X(pub Option<Box<A>>);
                pub struct A(pub Option<Box<B>>, pub Option<Box<B>>);
                pub struct B(pub Option<Box<X>>);
                impl<V> Tr<V> for X
                where
                    A: Tr<V>,
                {
                    fn count(&self) -> usize {
                        1 + self.0.as_ref().map_or(0, |a| Tr::<V>::count(&**a))
                    }
                }
                impl<V> Tr<V> for A
                where
                    B: Tr<V>,
                {
                    fn count(&self) -> usize {
                        let s = &*self;
                        1 + s.0.as_ref().map_or(0, |b| b.count())
                            + self.1.as_ref().map_or(0, |b| b.count())
                    }
                }
                impl<T> Tr<(T, u8)> for B
                where
                    X: Tr<(T, u8)>,
                {
                    fn count(&self) -> usize {
                        1 + self.0.as_ref().map_or(0, |x| <X as Tr<(T, u8)>>::count(x))
                    }
                }
            }

            #[test]
            fn runs_past_the_floor() {
                use m::*;
                for k in 0..3 {
                    let n = std::thread::spawn(move || {
                        let mut x = X(None);
                        for _ in 0..100 {
                            x = X(Some(Box::new(A(
                                Some(Box::new(B(Some(Box::new(x))))),
                                None,
                            ))));
                        }
                        match k {
                            0 => <X as Tr<(u16, u8)>>::count(&x),
                            1 => <A as Tr<(u16, u8)>>::count(x.0.as_ref().unwrap()),
                            _ => <B as Tr<(u16, u8)>>::count(
                                x.0.as_ref().unwrap().0.as_ref().unwrap(),
                            ),
                        }
                    })
                    .join()
                    .unwrap();
                    assert_eq!(n, 301 - k);
                }
            }
        }
    };
}

calls_by_method!(calls_by_method_default[]);
calls_by_method!(calls_by_method_level_3[recurse_level = 3]);
