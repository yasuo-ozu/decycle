//! Regression tests for `decycle-impl/src/ranked/finalize.rs`. The assertions check the computed
//! value, not only that expansion succeeds.

// The non-entry traits of each cycle are only ever reached through their ranked variants.
#![allow(dead_code)]

use decycle::decycle;

// ---------------------------------------------------------------------------------------------
// A cross edge to a generic cyclic method is registered, so the callee's floor finds it. The two
// cycles below differ only in the method's `<T: Copy>` and must return the same value.
// `recurse_level = 1` matters: at level >= 2 the callee's own frame registers before any floor.
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 1)]
mod plain_l1 {
    #[decycle]
    pub trait Ca {
        fn ca(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }
    pub struct A;
    pub struct B;
    impl Ca for A
    where
        B: Cb,
    {
        fn ca(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                B.cb(n - 1) + 1
            }
        }
    }
    impl Cb for B
    where
        A: Ca,
    {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A.ca(n - 1) + 1
            }
        }
    }
}

#[decycle(recurse_level = 1)]
mod generic_l1 {
    #[decycle]
    pub trait Ca {
        fn ca<T: Copy>(&self, t: T, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb<T: Copy>(&self, t: T, n: usize) -> usize;
    }
    pub struct A;
    pub struct B;
    impl Ca for A
    where
        B: Cb,
    {
        fn ca<T: Copy>(&self, t: T, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                B.cb(t, n - 1) + 1
            }
        }
    }
    impl Cb for B
    where
        A: Ca,
    {
        fn cb<T: Copy>(&self, t: T, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A.ca(t, n - 1) + 1
            }
        }
    }
}

#[test]
fn generic_cross_edge_matches_its_non_generic_twin() {
    use generic_l1::Ca as _;
    use plain_l1::Ca as _;
    assert_eq!(plain_l1::A.ca(20), 20);
    assert_eq!(generic_l1::A.ca(0u8, 20), 20);
    // Distinct instantiations stay on distinct keys past the floor.
    assert_eq!(generic_l1::A.ca(0u64, 21), 21);
}

// ---------------------------------------------------------------------------------------------
// A cyclic bound spelled `where Self: OtherTrait` keeps its cross-edge registration, like the
// concrete spelling. `Self` must be read as the impl's self type when matching candidate impls.
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 1)]
mod named_self_bound {
    #[decycle]
    pub trait Ca {
        fn ca(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }
    pub struct A;
    impl Ca for A
    where
        A: Cb,
    {
        fn ca(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A.cb(n - 1) + 1
            }
        }
    }
    impl Cb for A
    where
        A: Ca,
    {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A.ca(n - 1) + 1
            }
        }
    }
}

#[decycle(recurse_level = 1)]
mod keyword_self_bound {
    #[decycle]
    pub trait Ca {
        fn ca(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }
    pub struct A;
    impl Ca for A
    where
        Self: Cb,
    {
        fn ca(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A.cb(n - 1) + 1
            }
        }
    }
    impl Cb for A
    where
        Self: Ca,
    {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A.ca(n - 1) + 1
            }
        }
    }
}

#[test]
fn self_spelled_cyclic_bound_matches_its_named_twin() {
    use keyword_self_bound::Ca as _;
    use named_self_bound::Ca as _;
    assert_eq!(named_self_bound::A.ca(20), 20);
    assert_eq!(keyword_self_bound::A.ca(20), 20);
}

// ---------------------------------------------------------------------------------------------
// An impl on a maybe-unsized self type (`impl<T: ?Sized> Ca for Wrap<T>`). The fingerprint must
// skip the layout fold when the target may be unsized (else E0277).
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 1)]
mod maybe_sized_self {
    #[decycle]
    pub trait Ca {
        fn ca(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }
    pub struct Wrap<T: ?Sized> {
        pub tail: T,
    }
    pub struct B;
    impl<T: ?Sized> Ca for Wrap<T>
    where
        B: Cb,
    {
        fn ca(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                B.cb(n - 1) + 1
            }
        }
    }
    impl Cb for B
    where
        Wrap<u32>: Ca,
    {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                Wrap { tail: 0u32 }.ca(n - 1) + 1
            }
        }
    }
}

#[test]
fn maybe_sized_self_type_expands_and_runs() {
    use maybe_sized_self::Ca as _;
    assert_eq!(maybe_sized_self::Wrap { tail: 0u32 }.ca(20), 20);
    // The unsized instantiation the `?Sized` bound exists for.
    let unsized_wrap: &maybe_sized_self::Wrap<[u8]> = &maybe_sized_self::Wrap { tail: [0u8; 4] };
    assert_eq!(unsized_wrap.ca(7), 7);
}
