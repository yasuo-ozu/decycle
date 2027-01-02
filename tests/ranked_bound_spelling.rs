//! The ranked engine reads the type of a bound by the name the module gives a cycle participant
//! only: bare, or with `self::`. Any other path is the opt-out and names the item itself. One test
//! (`helper::ranked_target`) tells edges from premises in every pass, so a bound is an edge in all
//! of them or in none. Some passes used to read a path by its last segment, and others did not.
//!
//! Each case runs well past the floor, at the default `recurse_level` and at 1:
//!
//! - Members the module imports (`use crate::p1::{A, B}`), bounded by their bare names. A foreign
//!   premise of `B` (`crate::other::Leaf: Ts`) reaches `A`, whose frames then register `B`'s
//!   re-entry fn. Bounded by its path (`crate::p1::B: Ts`), `B` is the opt-out, and the cycle
//!   through it fails to compile (the `imported_member_by_path` cases in `tests/ui.rs`). That used
//!   to compile and panic past the floor ("re-entry fn not registered").
//! - An imported member whose impl does not lead back, bounded by its path: a premise on the
//!   original trait. It used to be ranked, which the frames could not register.
//! - `Vec<u8>: Loop` beside the module's `impl<T: Loop> Loop for Vec<T>`: an edge, through which
//!   the chain reaches `u8`. By its path, `::std::vec::Vec<u8>` is a premise
//!   (`foreign_head_by_path` in `tests/ui.rs`).
//! - In a body, `<Leaf as Tr<A>>::run` for a type outside the cycle goes to the original trait, as
//!   the premise `Leaf: Tr<A>` does. It used to go to the ranked twin, which `Leaf` has no impl
//!   of (E0277).
//! - `<crate::m::B as Ts>::f` names the member `B` by its path, so it goes to the original trait.
//!
//! Each run starts on a fresh thread. A re-entry fn that an earlier run on the thread registered
//! stays registered, and would stand in for the one missing.

#![allow(dead_code)]

use decycle::decycle;

/// Run `f` on a thread of its own, whose re-entry registry is empty.
fn fresh(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(f).join().unwrap();
}

pub mod other {
    pub struct Leaf;
}

/// Declared outside the modules below, which import them.
pub mod p1 {
    pub struct A;
    pub struct B;
    pub struct C;
}

// ---- members the module imports, bounded by their bare names --------------------------------

macro_rules! imported_members_bare {
    ($m:ident [$($args:tt)*]) => {
        #[decycle::decycle($($args)*)]
        pub mod $m {
            use crate::p1::{A, B};

            #[decycle]
            pub trait Ts {
                fn f(&self, n: u32) -> u32;
            }

            impl Ts for A
            where
                B: Ts,
            {
                fn f(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.f(n - 1) + 1
                    }
                }
            }

            impl Ts for B
            where
                A: Ts,
                crate::other::Leaf: Ts,
            {
                fn f(&self, n: u32) -> u32 {
                    if n == 0 {
                        <crate::other::Leaf as crate::$m::Ts>::f(&crate::other::Leaf, 0)
                    } else {
                        A.f(n - 1) + 1
                    }
                }
            }
        }

        impl $m::Ts for other::Leaf {
            fn f(&self, _n: u32) -> u32 {
                100
            }
        }
    };
}

imported_members_bare!(imported_bare []);
imported_members_bare!(imported_bare_l1[recurse_level = 1]);

#[test]
fn imported_members_bare() {
    fresh(|| {
        use imported_bare::Ts;
        assert_eq!(p1::A.f(201), 301);
        assert_eq!(p1::B.f(200), 300);
    });
    fresh(|| {
        use imported_bare_l1::Ts;
        assert_eq!(p1::A.f(201), 301);
        assert_eq!(p1::B.f(200), 300);
    });
}

// ---- an imported member outside the cycle, bounded by its path ------------------------------

macro_rules! imported_leaf_by_path {
    ($m:ident [$($args:tt)*]) => {
        #[decycle::decycle($($args)*)]
        pub mod $m {
            use crate::p1::{A, B, C};

            #[decycle]
            pub trait Ts {
                fn f(&self, n: u32) -> u32;
            }

            // A premise on the original trait, so the body calls it by the trait's path. A method
            // call would have no rank (E0283).
            impl Ts for A
            where
                B: Ts,
                crate::p1::C: Ts,
            {
                fn f(&self, n: u32) -> u32 {
                    if n == 0 {
                        <crate::p1::C as crate::$m::Ts>::f(&C, 0)
                    } else {
                        B.f(n - 1) + 1
                    }
                }
            }

            impl Ts for B
            where
                A: Ts,
            {
                fn f(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.f(n - 1) + 1
                    }
                }
            }

            impl Ts for C {
                fn f(&self, _n: u32) -> u32 {
                    100
                }
            }
        }
    };
}

imported_leaf_by_path!(leaf_by_path []);
imported_leaf_by_path!(leaf_by_path_l1[recurse_level = 1]);

#[test]
fn imported_leaf_by_path() {
    fresh(|| {
        use leaf_by_path::Ts;
        assert_eq!(p1::A.f(200), 300);
        assert_eq!(p1::B.f(201), 301);
    });
    fresh(|| {
        use leaf_by_path_l1::Ts;
        assert_eq!(p1::A.f(200), 300);
        assert_eq!(p1::B.f(201), 301);
    });
}

// ---- a foreign head the module implements, bounded by its bare name -------------------------

macro_rules! foreign_head_bare {
    ($m:ident [$($args:tt)*]) => {
        #[decycle::decycle($($args)*)]
        pub mod $m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl<T: Loop> Loop for Vec<T> {
                fn step(&self, n: u32) -> u32 {
                    self.iter().map(|x| x.step(n)).sum()
                }
            }

            impl Loop for A
            where
                B: Loop,
                Vec<u8>: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        vec![1u8, 2].step(0)
                    } else {
                        B.step(n - 1) + 1
                    }
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        impl $m::Loop for u8 {
            fn step(&self, _n: u32) -> u32 {
                *self as u32
            }
        }
    };
}

foreign_head_bare!(vec_bare []);
foreign_head_bare!(vec_bare_l1[recurse_level = 1]);

#[test]
fn foreign_head_bare() {
    fresh(|| {
        use vec_bare::Loop;
        assert_eq!(vec_bare::A.step(200), 203);
        assert_eq!(vec_bare::B.step(201), 204);
    });
    fresh(|| {
        use vec_bare_l1::Loop;
        assert_eq!(vec_bare_l1::A.step(200), 203);
        assert_eq!(vec_bare_l1::B.step(201), 204);
    });
}

// ---- a qualified call on a type outside the cycle, with the bare trait name ------------------

#[decycle]
pub trait Tr<A>: ::core::marker::Sized {
    type Error: ::core::convert::Into<::std::string::String>;
    fn run(a: &A, depth: u32) -> ::core::result::Result<Self, Self::Error>;
}

pub struct LeafErr;

impl From<LeafErr> for String {
    fn from(_: LeafErr) -> String {
        String::from("leaf")
    }
}

/// Outside the cycle: its impls are outside the modules.
pub struct Leaf;

impl Tr<u8> for Leaf {
    type Error = LeafErr;
    fn run(_: &u8, _: u32) -> Result<Self, LeafErr> {
        Ok(Leaf)
    }
}

impl Tr<char> for Leaf {
    type Error = LeafErr;
    fn run(_: &char, _: u32) -> Result<Self, LeafErr> {
        Ok(Leaf)
    }
}

macro_rules! bare_call_on_leaf {
    ($m:ident [$($args:tt)*]) => {
        #[decycle::decycle($($args)*)]
        pub mod $m {
            #[decycle]
            use crate::Tr;
            use crate::Leaf;
            use ::core::marker::PhantomData;

            pub struct Expr<S>(pub PhantomData<S>);
            pub struct Stmt<S>(pub PhantomData<S>);

            impl<A, S> Tr<A> for Expr<S>
            where
                Leaf: Tr<A>,
                Stmt<S>: Tr<A>,
            {
                type Error = ::std::string::String;
                fn run(a: &A, depth: u32) -> Result<Self, Self::Error> {
                    if depth == 0 {
                        // The premise `Leaf: Tr<A>`, its method and its associated type, by the
                        // bare trait name.
                        <Leaf as Tr<A>>::run(a, 0)
                            .map_err(<<Leaf as Tr<A>>::Error as Into<String>>::into)?;
                        return Ok(Expr(PhantomData));
                    }
                    <Stmt<S> as Tr<A>>::run(a, depth - 1)
                        .map_err(<<Stmt<S> as Tr<A>>::Error as Into<String>>::into)?;
                    Ok(Expr(PhantomData))
                }
            }

            impl<A, S> Tr<A> for Stmt<S>
            where
                Leaf: Tr<A>,
                Expr<S>: Tr<A>,
            {
                type Error = ::std::string::String;
                fn run(a: &A, depth: u32) -> Result<Self, Self::Error> {
                    if depth == 0 {
                        <Leaf as self::Tr<A>>::run(a, 0)
                            .map_err(<<Leaf as self::Tr<A>>::Error as Into<String>>::into)?;
                        return Ok(Stmt(PhantomData));
                    }
                    <Expr<S> as Tr<A>>::run(a, depth - 1)
                        .map_err(<<Expr<S> as Tr<A>>::Error as Into<String>>::into)?;
                    Ok(Stmt(PhantomData))
                }
            }
        }
    };
}

bare_call_on_leaf!(bare_leaf []);
bare_call_on_leaf!(bare_leaf_l1[recurse_level = 1]);

#[test]
fn bare_call_on_a_type_outside_the_cycle() {
    fresh(|| {
        assert!(<bare_leaf::Expr<()> as Tr<u8>>::run(&b'x', 30).is_ok());
        assert!(<bare_leaf::Stmt<()> as Tr<char>>::run(&'x', 31).is_ok());
    });
    fresh(|| {
        assert!(<bare_leaf_l1::Expr<()> as Tr<u8>>::run(&b'x', 30).is_ok());
        assert!(<bare_leaf_l1::Stmt<()> as Tr<char>>::run(&'x', 31).is_ok());
    });
}

// ---- a qualified call on a member named by its path ------------------------------------------

macro_rules! member_by_path_call {
    ($m:ident [$($args:tt)*]) => {
        #[decycle::decycle($($args)*)]
        pub mod $m {
            #[decycle]
            pub trait Ts {
                fn f(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Ts for A
            where
                B: Ts,
            {
                fn f(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        <crate::$m::B as Ts>::f(&B, n - 1) + 1
                    }
                }
            }

            impl Ts for B
            where
                A: Ts,
            {
                fn f(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        <A as Ts>::f(&A, n - 1) + 1
                    }
                }
            }
        }
    };
}

member_by_path_call!(member_path []);
member_by_path_call!(member_path_l1[recurse_level = 1]);

#[test]
fn qualified_call_on_a_member_by_its_path() {
    fresh(|| {
        use member_path::Ts;
        assert_eq!(member_path::A.f(201), 201);
    });
    fresh(|| {
        use member_path_l1::Ts;
        assert_eq!(member_path_l1::A.f(201), 201);
    });
}

// ---- a qualified call on a member spelled `self::` -------------------------------------------

/// A premise outside the cycle, with a projection.
pub trait Kind {
    type Out;
}

impl Kind for u8 {
    type Out = u8;
}

// `self::Term` is the member `Term`, so `<self::Term as Size<U>>::size` is a call along the edge
// `Term: Size<U>`, on the ranked twin. It used to be read as a premise, because the path was
// lifted (`__DecycleRelMod_m::__DecycleRelPath_0_m`) before the call was told from one on a
// premise. It then went to the public trait, where `Term`'s impl needs `T::Out: Clone`, which
// `Expr` does not state (`E0277`). Not at `recurse_level = 1`: there `Expr`'s frame is the only one
// above `Term`'s floor, and it cannot state that premise (a projection is not carried), so decycle
// reports the bound.
macro_rules! self_qualified_member {
    ($m:ident [$($args:tt)*]) => {
        #[decycle::decycle($($args)*)]
        pub mod $m {
            use crate::Kind;

            #[decycle]
            pub trait Size<T> {
                fn size(&self, t: &T, n: u32) -> u32;
            }

            pub struct Expr;
            pub struct Term;

            impl<U: Kind> Size<U> for Expr
            where
                Term: Size<U>,
            {
                fn size(&self, t: &U, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        <self::Term as Size<U>>::size(&Term, t, n - 1) + 1
                    }
                }
            }

            impl<T: Kind> Size<T> for Term
            where
                Expr: Size<T>,
                T::Out: Clone,
            {
                fn size(&self, t: &T, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        Expr.size(t, n - 1) + 1
                    }
                }
            }
        }
    };
}

self_qualified_member!(self_member []);
self_qualified_member!(self_member_l2[recurse_level = 2]);

#[test]
fn qualified_call_on_a_member_spelled_self() {
    fresh(|| {
        use self_member::{Expr, Size, Term};
        assert_eq!(Term.size(&0u8, 50), 50);
        assert_eq!(Expr.size(&0u8, 51), 51);
    });
    fresh(|| {
        use self_member_l2::{Expr, Size, Term};
        assert_eq!(Term.size(&0u8, 50), 50);
        assert_eq!(Expr.size(&0u8, 51), 51);
    });
}

// The same call at a fixed depth: it is ranked, so it stops at the floor as a bare `B` does. Read
// as a premise, it went to the public trait, and the recursion went on past `recurse_level`.
#[decycle::decycle(recurse_level = 2, support_infinite_cycle = false)]
pub mod self_member_fixed_depth {
    #[decycle]
    pub trait Ts {
        fn f(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Ts for A
    where
        B: Ts,
    {
        fn f(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                <self::B as self::Ts>::f(&B, n - 1) + 1
            }
        }
    }

    impl Ts for B
    where
        A: Ts,
    {
        fn f(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                <self::A as Ts>::f(&A, n - 1) + 1
            }
        }
    }
}

#[test]
fn qualified_call_on_a_member_spelled_self_keeps_the_depth_limit() {
    use self_member_fixed_depth::{Ts, A};
    assert_eq!(A.f(1), 1);
    let past = std::thread::spawn(|| A.f(10)).join();
    let message = past.expect_err("a call past `recurse_level` must stop at the floor");
    let message = message
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| message.downcast_ref::<&str>().copied())
        .unwrap_or_default();
    assert!(message.contains("cycle limit reached"), "{message}");
}
