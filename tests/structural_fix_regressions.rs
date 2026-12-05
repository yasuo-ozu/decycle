//! Structural-engine fixes that change behavior. The matching rejections are in `tests/ui.rs`.
//!
//! Tests that are not engine-specific run under both engines (`dual_mod!`/`on_both!`), so the two
//! engines must agree.
#![allow(dead_code)]

mod common;

// ===== 1. An impl may spell the concrete self type where the trait declares `Self` =====
//
// Inside `impl Vis for A`, `&A` and `&Self` are the same type. The structural engine copies the
// signature onto the terminator, where `Self` is `__ATerm`. So the impl signature is first
// rewritten to match the trait's declaration (else E0053 and E0308).
dual_mod! {
    concrete_self_param {
        #[decycle]
        pub trait Vis {
            fn merge(&self, other: &Self) -> i64;
            /// The rewrite must look inside generic arguments.
            fn pick(&self, other: Option<&Self>) -> i64;
            /// And in the return type.
            fn dup(&self) -> Box<Self>;
        }
        pub struct A(pub i64, pub Box<B>);
        pub struct B(pub i64);

        impl Vis for A
        where
            B: Vis,
        {
            // Spelled with the concrete type.
            fn merge(&self, other: &A) -> i64 {
                self.0 + other.0
            }
            fn pick(&self, other: Option<&A>) -> i64 {
                other.map_or(0, |o| o.0)
            }
            fn dup(&self) -> Box<A> {
                Box::new(A(self.0, Box::new(B(self.1 .0))))
            }
        }
        impl Vis for B
        where
            A: Vis,
        {
            // The `Self` spelling must still work next to it.
            fn merge(&self, other: &Self) -> i64 {
                self.0 + other.0
            }
            fn pick(&self, other: Option<&Self>) -> i64 {
                other.map_or(0, |o| o.0)
            }
            fn dup(&self) -> Box<Self> {
                Box::new(B(self.0))
            }
        }
    }
}

#[test]
fn impl_may_spell_the_concrete_self_type_where_the_trait_says_self() {
    on_both!(concrete_self_param, {
        let a = A(1, Box::new(B(2)));
        assert_eq!(a.merge(&A(10, Box::new(B(0)))), 11);
        assert_eq!(a.pick(Some(&A(5, Box::new(B(0))))), 5);
        assert_eq!(a.pick(None), 0);
        assert_eq!(a.dup().0, 1);
        assert_eq!(B(3).merge(&B(4)), 7);
        assert_eq!(B(3).dup().0, 3);
    });
}

// The same on a generic member (`&G<T>` for a declared `&Self`), next to an associated const.
dual_mod! {
    concrete_self_param_generic {
        #[decycle]
        pub trait Vis {
            const K: i64;
            fn merge(&self, other: &Self) -> i64;
        }
        pub struct G<T>(pub T, pub Box<H<T>>);
        pub struct H<T>(pub T);

        impl<T: Copy + Into<i64>> Vis for G<T>
        where
            H<T>: Vis,
        {
            const K: i64 = 100;
            fn merge(&self, other: &G<T>) -> i64 {
                Self::K + self.0.into() + other.0.into()
            }
        }
        impl<T: Copy + Into<i64>> Vis for H<T>
        where
            G<T>: Vis,
        {
            const K: i64 = 200;
            fn merge(&self, other: &Self) -> i64 {
                Self::K + self.0.into() + other.0.into()
            }
        }
    }
}

#[test]
fn concrete_self_spelling_on_a_generic_member() {
    on_both!(concrete_self_param_generic, {
        let g = G(1i32, Box::new(H(2i32)));
        assert_eq!(g.merge(&G(10i32, Box::new(H(0i32)))), 111);
        assert_eq!(H(3i32).merge(&H(4i32)), 207);
    });
}

// ===== 2. …but a concrete type the TRAIT declares is NOT a `Self` position =====
//
// `feed` really takes an `&A`, whatever the impl's self type is, so it is forwarded unchanged.
dual_mod! {
    concrete_decl_param {
        #[decycle]
        pub trait Feed {
            fn feed(&self, a: &A) -> i64;
        }
        pub struct A(pub i64, pub Box<B>);
        pub struct B(pub i64);

        impl Feed for A
        where
            B: Feed,
        {
            fn feed(&self, a: &A) -> i64 {
                self.0 + a.0
            }
        }
        impl Feed for B
        where
            A: Feed,
        {
            fn feed(&self, a: &A) -> i64 {
                self.0 + a.0
            }
        }
    }
}

#[test]
fn a_concrete_parameter_the_trait_declares_is_left_alone() {
    on_both!(concrete_decl_param, {
        let a = A(1, Box::new(B(2)));
        assert_eq!(a.feed(&A(10, Box::new(B(0)))), 11);
        assert_eq!(B(5).feed(&a), 6);
    });
}

// ===== 3. `Self::CONST` inside a cyclic method body =====
//
// The body runs in `impl __DecycleBody for A`, and `A` also implements the real trait there. So
// the const must not also be declared on `__DecycleBody`, or `Self::K` is ambiguous (E0034).
// Associated types are still declared there; `out` checks that.
dual_mod! {
    assoc_const_body {
        #[decycle]
        pub trait Vis {
            const K: i64;
            type Out;
            fn v(&self) -> i64;
            fn out(&self) -> Self::Out;
        }
        pub struct A(pub i64, pub Box<B>);
        pub struct B(pub i64);

        impl Vis for A
        where
            B: Vis,
        {
            const K: i64 = 3;
            type Out = i64;
            fn v(&self) -> i64 {
                let x: Self::Out = Self::K;
                x + self.0 + self.1.v()
            }
            fn out(&self) -> Self::Out {
                Self::K
            }
        }
        impl Vis for B
        where
            A: Vis,
        {
            const K: i64 = 4;
            type Out = i64;
            fn v(&self) -> i64 {
                Self::K + self.0
            }
            fn out(&self) -> Self::Out {
                Self::K
            }
        }
    }
}

#[test]
fn associated_const_resolves_inside_a_cyclic_body() {
    on_both!(assoc_const_body, {
        // A::v = K(3) + 1 + B::v, B::v = K(4) + 2
        assert_eq!(A(1, Box::new(B(2))).v(), 10);
        assert_eq!(B(2).v(), 6);
        assert_eq!(A(1, Box::new(B(2))).out(), 3);
        assert_eq!(B(2).out(), 4);
        // and from outside the cycle, through the real trait
        assert_eq!(<A as Vis>::K, 3);
        assert_eq!(<B as Vis>::K, 4);
    });
}

// ===== 4. The callback shapes the diagnostics recommend actually work =====
//
// A method generic whose bound mentions `Self` (`F: Fn(&Self)`) is rejected (see the
// `structural_method_generic_self_bound` case in `tests/ui.rs`). The error text recommends
// `fn(&Self)` and `&dyn Fn(&Self)` instead, so this checks that both work.
//
// Structural only: the ranked engine does not compile this module. Its `Self`-substituted trait
// loses the elided higher-ranked lifetime ("expected `for<'a> fn(&'a _)`, found
// `fn(&'__dcl1 _)`").
mod self_callbacks {
    #[decycle::decycle(structural)]
    pub mod structural {
        #[decycle::decycle]
        pub trait Vis {
            fn with_ptr(&self, f: fn(&Self) -> i64) -> i64;
            fn with_dyn(&self, f: &dyn Fn(&Self) -> i64) -> i64;
        }
        pub struct A(pub i64, pub Box<B>);
        pub struct B(pub i64);

        impl Vis for A
        where
            B: Vis,
        {
            fn with_ptr(&self, f: fn(&Self) -> i64) -> i64 {
                f(self)
            }
            fn with_dyn(&self, f: &dyn Fn(&Self) -> i64) -> i64 {
                f(self)
            }
        }
        impl Vis for B
        where
            A: Vis,
        {
            fn with_ptr(&self, f: fn(&Self) -> i64) -> i64 {
                f(self)
            }
            fn with_dyn(&self, f: &dyn Fn(&Self) -> i64) -> i64 {
                f(self)
            }
        }
    }
}

// The rejection looks at what a bound mentions. `where Self: Sized` bounds `Self` itself, so it
// must still work.
dual_mod! {
    method_where_self_sized {
        #[decycle]
        pub trait Vis {
            fn keep(&self) -> i64
            where
                Self: Sized;
        }
        pub struct A(pub i64, pub Box<B>);
        pub struct B(pub i64);

        impl Vis for A
        where
            B: Vis,
        {
            fn keep(&self) -> i64
            where
                Self: Sized,
            {
                self.0 + self.1.keep()
            }
        }
        impl Vis for B
        where
            A: Vis,
        {
            fn keep(&self) -> i64
            where
                Self: Sized,
            {
                self.0
            }
        }
    }
}

#[test]
fn a_method_level_where_self_sized_is_not_swept_up_by_the_rejection() {
    on_both!(method_where_self_sized, {
        assert_eq!(A(1, Box::new(B(2))).keep(), 3);
        assert_eq!(B(2).keep(), 2);
    });
}

#[test]
fn recommended_self_callback_shapes_work() {
    use self_callbacks::structural::*;
    assert_eq!(A(7, Box::new(B(0))).with_ptr(|a| a.0 * 2), 14);
    assert_eq!(B(7).with_ptr(|b| b.0 * 2), 14);
    let bump = 5;
    assert_eq!(A(7, Box::new(B(0))).with_dyn(&|a: &A| a.0 + bump), 12);
    assert_eq!(B(7).with_dyn(&|b: &B| b.0 + bump), 12);
}

// ===== 5. A method attribute macro is expanded EXACTLY ONCE =====
//
// The structural engine must not put a method's attributes on both the natural and the
// terminator copy. Running a macro twice breaks macros that emit a named item (E0407) or lint on
// duplicates (`#[deprecated]`). `attrcount::count_expansions` reports its expansion ordinal at
// run time, so the tests count expansions.

use std::cell::RefCell;

thread_local! {
    static HITS: RefCell<Vec<(String, usize)>> = const { RefCell::new(Vec::new()) };
}

/// Called by code `attrcount::count_expansions` generates; see that crate's docs.
pub fn __decycle_attr_expansion_hit(label: &str, ordinal: usize) {
    HITS.with(|h| h.borrow_mut().push((label.to_string(), ordinal)));
}

fn drain_hits() -> Vec<(String, usize)> {
    HITS.with(|h| h.borrow_mut().drain(..).collect())
}

/// Not `dual_mod!`: each module needs its own label.
mod attr_expansions {
    #[decycle::decycle(structural)]
    pub mod structural {
        #[decycle::decycle]
        pub trait Ev {
            fn ev(&self) -> i64;
        }
        pub struct A(pub i64, pub Box<B>);
        pub struct B(pub i64);

        impl Ev for A
        where
            B: Ev,
        {
            #[attrcount::count_expansions(structural)]
            fn ev(&self) -> i64 {
                self.0 + self.1.ev()
            }
        }
        impl Ev for B
        where
            A: Ev,
        {
            fn ev(&self) -> i64 {
                self.0
            }
        }
    }

    #[decycle::decycle]
    pub mod ranked {
        #[decycle::decycle]
        pub trait Ev {
            fn ev(&self) -> i64;
        }
        pub struct A(pub i64, pub Box<B>);
        pub struct B(pub i64);

        impl Ev for A
        where
            B: Ev,
        {
            #[attrcount::count_expansions(ranked)]
            fn ev(&self) -> i64 {
                self.0 + self.1.ev()
            }
        }
        impl Ev for B
        where
            A: Ev,
        {
            fn ev(&self) -> i64 {
                self.0
            }
        }
    }

    /// The same code without decycle, as a baseline.
    pub mod plain {
        pub trait Ev {
            fn ev(&self) -> i64;
        }
        pub struct A(pub i64, pub Box<B>);
        pub struct B(pub i64);

        impl Ev for A {
            #[attrcount::count_expansions(plain)]
            fn ev(&self) -> i64 {
                self.0 + self.1.ev()
            }
        }
        impl Ev for B {
            fn ev(&self) -> i64 {
                self.0
            }
        }
    }
}

#[test]
fn structural_expands_a_method_attribute_macro_exactly_once() {
    use attr_expansions::structural::{Ev, A, B};
    let _ = drain_hits();
    assert_eq!(A(1, Box::new(B(2))).ev(), 3);
    // One hit with ordinal 1: the attribute was expanded once.
    assert_eq!(drain_hits(), vec![("structural".to_string(), 1)]);
}

#[test]
fn ranked_and_plain_expand_a_method_attribute_macro_exactly_once_too() {
    {
        use attr_expansions::ranked::{Ev, A, B};
        let _ = drain_hits();
        assert_eq!(A(1, Box::new(B(2))).ev(), 3);
        assert_eq!(drain_hits(), vec![("ranked".to_string(), 1)]);
    }
    {
        use attr_expansions::plain::{Ev, A, B};
        let _ = drain_hits();
        assert_eq!(A(1, Box::new(B(2))).ev(), 3);
        assert_eq!(drain_hits(), vec![("plain".to_string(), 1)]);
    }
}
