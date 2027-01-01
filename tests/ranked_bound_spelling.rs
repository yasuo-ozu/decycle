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
//!
//! Each run starts on a fresh thread. A re-entry fn that an earlier run on the thread registered
//! stays registered, and would stand in for the one missing.

#![allow(dead_code)]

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
