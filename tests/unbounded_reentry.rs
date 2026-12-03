//! Unbounded re-entry: cycles of any width at any `recurse_level >= 1`, generic methods keyed per
//! instantiation past the floor, phantom method generics, and elided ref-returning methods.

// The cycle's non-entry traits are only called through their ranked variants after expansion.
#![allow(dead_code)]

use decycle::decycle;

// ---------------------------------------------------------------------------------------------
// Crossing the floor at default settings.
// ---------------------------------------------------------------------------------------------

#[decycle]
mod mutual_default {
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

#[test]
fn deep_recursion_default_level() {
    use mutual_default::Ca;
    // Each frame holds a `__reentry::scope()` guard across its recursive call, so 20_000 frames
    // need about 2.25 MiB of stack. That is more than the 2 MiB libtest default, and the depth
    // is the point of the test, so use a bigger thread.
    std::thread::Builder::new()
        .stack_size(4 * 1024 * 1024)
        .spawn(|| assert_eq!(mutual_default::A.ca(20000), 20000))
        .unwrap()
        .join()
        .unwrap();
}

#[decycle(recurse_level = 3)]
mod mutual_l3 {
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

#[test]
fn deep_mutual_level3() {
    use mutual_l3::Ca;
    assert_eq!(mutual_l3::A.ca(1000), 1000);
}

// ---------------------------------------------------------------------------------------------
// Any cycle width works at any `recurse_level >= 1`.
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 1)]
mod self_l1 {
    #[decycle]
    pub trait Count {
        fn count(&self, n: usize) -> usize;
    }
    pub struct A;
    impl Count for A
    where
        A: Count,
    {
        fn count(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A.count(n - 1) + 1
            }
        }
    }
}

#[test]
fn recurse_level_1_self_cycle_unbounded() {
    use self_l1::Count;
    assert_eq!(self_l1::A.count(100), 100);
}

#[decycle(recurse_level = 1)]
mod mutual_l1 {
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

#[test]
fn recurse_level_1_mutual_cycle_unbounded() {
    use mutual_l1::Ca;
    assert_eq!(mutual_l1::A.ca(100), 100);
}

#[decycle(recurse_level = 3)]
mod wide3_l3 {
    #[decycle]
    pub trait Ca {
        fn ca(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cc {
        fn cc(&self, n: usize) -> usize;
    }
    pub struct A;
    pub struct B;
    pub struct C;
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
        C: Cc,
    {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                C.cc(n - 1) + 1
            }
        }
    }
    impl Cc for C
    where
        A: Ca,
    {
        fn cc(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A.ca(n - 1) + 1
            }
        }
    }
}

#[test]
fn wide_cycle_at_level_below_width() {
    use wide3_l3::Ca;
    assert_eq!(wide3_l3::A.ca(300), 300);
}

// A width-3 cycle at the lowest level, driven well past the floor.
#[decycle(recurse_level = 1)]
mod wide3_l1 {
    #[decycle]
    pub trait Ca {
        fn ca(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cc {
        fn cc(&self, n: usize) -> usize;
    }
    pub struct A;
    pub struct B;
    pub struct C;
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
        C: Cc,
    {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                C.cc(n - 1) + 1
            }
        }
    }
    impl Cc for C
    where
        A: Ca,
    {
        fn cc(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A.ca(n - 1) + 1
            }
        }
    }
}

#[test]
fn wide_cycle_at_level_1_unbounded() {
    use wide3_l1::Ca;
    assert_eq!(wide3_l1::A.ca(300), 300);
}

// ---------------------------------------------------------------------------------------------
// Past the floor, each instantiation of a generic method has its own registry entry. Here the
// generics are inferred from arguments. Phantom generics are tested below.
// ---------------------------------------------------------------------------------------------

pub trait Name: Copy {
    const NAME: &'static str;
}
#[derive(Clone, Copy)]
pub struct X;
impl Name for X {
    const NAME: &'static str = "X";
}
#[derive(Clone, Copy)]
pub struct Y;
impl Name for Y {
    const NAME: &'static str = "Y";
}

#[decycle(recurse_level = 3)]
mod generic_m {
    #[decycle]
    pub trait DeepName {
        fn deep_name<M: crate::Name>(&self, marker: M, n: usize) -> &'static str;
    }
    pub struct P;
    pub struct Q;
    impl DeepName for P
    where
        Q: DeepName,
    {
        fn deep_name<M: crate::Name>(&self, marker: M, n: usize) -> &'static str {
            if n == 0 {
                M::NAME
            } else {
                Q.deep_name(marker, n - 1)
            }
        }
    }
    impl DeepName for Q
    where
        P: DeepName,
    {
        fn deep_name<M: crate::Name>(&self, marker: M, n: usize) -> &'static str {
            if n == 0 {
                M::NAME
            } else {
                P.deep_name(marker, n - 1)
            }
        }
    }
}

#[test]
fn generic_method_multi_instantiation_past_floor() {
    use generic_m::DeepName;
    assert_eq!(generic_m::P.deep_name(X, 50), "X");
    assert_eq!(generic_m::P.deep_name(Y, 50), "Y");
}

#[decycle(recurse_level = 3)]
mod fold_m {
    #[decycle]
    pub trait Fold {
        fn fold(&self, f: impl Fn(usize) -> usize, n: usize) -> usize;
    }
    pub struct A;
    pub struct B;
    impl Fold for A
    where
        B: Fold,
    {
        fn fold(&self, f: impl Fn(usize) -> usize, n: usize) -> usize {
            if n == 0 {
                f(0)
            } else {
                B.fold(f, n - 1) + 1
            }
        }
    }
    impl Fold for B
    where
        A: Fold,
    {
        fn fold(&self, f: impl Fn(usize) -> usize, n: usize) -> usize {
            if n == 0 {
                f(0)
            } else {
                A.fold(f, n - 1) + 1
            }
        }
    }
}

#[test]
fn impl_trait_arg_multi_closure_past_floor() {
    use fold_m::Fold;
    assert_eq!(
        fold_m::A.fold((|v| v + 7) as fn(usize) -> usize, 25),
        25 + 7
    );
    assert_eq!(
        fold_m::A.fold((|v| v + 1000) as fn(usize) -> usize, 25),
        25 + 1000
    );
}

// ---------------------------------------------------------------------------------------------
// Concurrent deep recursion is sound: the registry copies each entry out under its lock.
// ---------------------------------------------------------------------------------------------

#[test]
fn concurrent_deep_recursion_sound() {
    use generic_m::DeepName;
    use mutual_l3::Ca;
    let handles: Vec<_> = (0..4)
        .map(|i| {
            std::thread::spawn(move || {
                for _ in 0..50 {
                    assert_eq!(mutual_l3::A.ca(500), 500);
                    let n = if i % 2 == 0 {
                        generic_m::P.deep_name(X, 40)
                    } else {
                        generic_m::P.deep_name(Y, 40)
                    };
                    assert_eq!(n, if i % 2 == 0 { "X" } else { "Y" });
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
}

// ---------------------------------------------------------------------------------------------
// Recursion shallower than `recurse_level` never reaches the floor.
// ---------------------------------------------------------------------------------------------

#[test]
fn shallow_within_level_regression() {
    use mutual_default::Ca as _;
    use mutual_l3::Ca as _;
    assert_eq!(mutual_l3::A.ca(2), 2);
    assert_eq!(mutual_default::A.ca(5), 5);
}

// ---------------------------------------------------------------------------------------------
// A method generic used only in a bound (phantom). The generated code must re-call it with a
// turbofish, or it fails with E0283. The floor is per instantiation, so `recurse_level` must be
// at least the cycle width (here 3 >= 2).
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 3)]
mod phantom_m {
    #[decycle]
    pub trait PhantomName {
        fn phantom_name<M: crate::Name>(&self, n: usize) -> &'static str;
    }
    pub struct P;
    pub struct Q;
    impl PhantomName for P
    where
        Q: PhantomName,
    {
        fn phantom_name<M: crate::Name>(&self, n: usize) -> &'static str {
            if n == 0 {
                M::NAME
            } else {
                Q.phantom_name::<M>(n - 1)
            }
        }
    }
    impl PhantomName for Q
    where
        P: PhantomName,
    {
        fn phantom_name<M: crate::Name>(&self, n: usize) -> &'static str {
            if n == 0 {
                M::NAME
            } else {
                P.phantom_name::<M>(n - 1)
            }
        }
    }
}

#[test]
fn phantom_method_generic_past_floor() {
    use phantom_m::PhantomName;
    assert_eq!(phantom_m::P.phantom_name::<X>(50), "X");
    assert_eq!(phantom_m::P.phantom_name::<Y>(50), "Y");
}

// ---------------------------------------------------------------------------------------------
// An elided ref-returning method whose output lifetime comes from `&self`. fn-pointer types
// have no `self` elision rule, so the re-entry fn names the receiver lifetime (else E0106).
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 3)]
mod elided_m {
    #[decycle]
    pub trait PickA {
        fn pick2(&self, s: &str, n: usize) -> &str;
    }
    #[decycle]
    pub trait PickB {
        fn pick2(&self, s: &str, n: usize) -> &str;
    }
    pub struct A;
    pub struct B;
    pub static SA: A = A;
    pub static SB: B = B;
    impl PickA for A
    where
        B: PickB,
    {
        fn pick2(&self, s: &str, n: usize) -> &str {
            if n == 0 {
                "floor-a"
            } else {
                SB.pick2(s, n - 1)
            }
        }
    }
    impl PickB for B
    where
        A: PickA,
    {
        fn pick2(&self, s: &str, n: usize) -> &str {
            if n == 0 {
                "floor-b"
            } else {
                SA.pick2(s, n - 1)
            }
        }
    }
}

#[test]
fn elided_ref_return_past_floor() {
    use elided_m::PickA;
    // depth 50 (even): ends on PickA's floor-a; depth 51 (odd): PickB's floor-b.
    assert_eq!(elided_m::SA.pick2("unused", 50), "floor-a");
    assert_eq!(elided_m::SA.pick2("unused", 51), "floor-b");
}

// ---------------------------------------------------------------------------------------------
// Closures in one fn share a `type_name`, so they cannot form distinct registry keys. A key with
// an anonymous type is rejected up front.
// ---------------------------------------------------------------------------------------------

#[test]
fn closure_instantiation_is_rejected_up_front() {
    use fold_m::Fold;
    // The size+align fingerprint does not help: closures with the same capture layout collide.
    let small: u8 = 7;
    let c_small = move |v: usize| v + small as usize;
    let got = std::panic::catch_unwind(move || fold_m::A.fold(c_small, 40));
    let msg = got.err().map(|e| {
        e.downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    });
    let msg = msg.expect("a closure-instantiated method must be rejected, not silently keyed");
    assert!(
        msg.contains("anonymous type"),
        "expected the unencodable-key rejection, got: {msg}"
    );
}

// ---------------------------------------------------------------------------------------------
// The re-entry fn copies the method's `unsafe` and ABI. Otherwise an `unsafe fn` method fails
// with E0133, and an `extern "C"` method is called through the wrong ABI (UB).
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 1)]
mod unsafe_abi_m {
    #[decycle]
    pub trait Ua {
        /// # Safety
        /// No requirements; unsafe only to exercise the emission path.
        unsafe fn ua(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Ub {
        extern "C" fn ub(&self, n: usize) -> usize;
    }
    pub struct A;
    pub struct B;
    impl Ua for A
    where
        B: Ub,
    {
        unsafe fn ua(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                B.ub(n - 1) + 1
            }
        }
    }
    impl Ub for B
    where
        A: Ua,
    {
        extern "C" fn ub(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                let rest = unsafe { A.ua(n - 1) };
                rest + 1
            }
        }
    }
}

#[test]
fn unsafe_and_extern_c_methods_past_floor() {
    use unsafe_abi_m::Ua;
    assert_eq!(unsafe { unsafe_abi_m::A.ua(100) }, 100);
}

// ---------------------------------------------------------------------------------------------
// Each impl has a different side bound (`A<T>` needs `T: Clone`, `B<T>` needs `T: Default`),
// and each registering frame needs both. Premises carried across traits give each impl the
// other's bound, so this compiles and runs past the floor.
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 3)]
mod hetero_side_bounds {
    #[decycle]
    pub trait Ca {
        fn ca(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }
    pub struct A<T>(pub T);
    pub struct B<T>(pub T);

    impl<T: Clone> Ca for A<T>
    where
        B<T>: Cb,
    {
        fn ca(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                B(self.0.clone()).cb(n - 1) + 1
            }
        }
    }
    impl<T: Default> Cb for B<T>
    where
        A<T>: Ca,
    {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A(T::default()).ca(n - 1) + 1
            }
        }
    }
}

#[test]
fn hetero_side_bounds_shallow_works() {
    use hetero_side_bounds::{Ca, Cb};
    assert_eq!(hetero_side_bounds::A(1i32).ca(2), 2);
    assert_eq!(hetero_side_bounds::B(2i32).cb(2), 2);
}

#[test]
fn hetero_side_bounds_deep_works() {
    use hetero_side_bounds::{Ca, Cb};
    assert_eq!(hetero_side_bounds::A(1i32).ca(50), 50);
    assert_eq!(hetero_side_bounds::B(2i32).cb(50), 50);
}

// ---------------------------------------------------------------------------------------------
// An unsized target type (`impl Ca for str`). The fingerprint must not use `size_of::<Self>()`,
// and the marker, alias and re-entry `S` params must allow `?Sized`.
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 2)]
mod unsized_target_m {
    #[decycle]
    pub trait Ca {
        fn ca(&self, n: usize) -> usize;
    }
    #[decycle]
    pub trait Cb {
        fn cb(&self, n: usize) -> usize;
    }
    pub struct B;
    impl Ca for str
    where
        B: Cb,
    {
        fn ca(&self, n: usize) -> usize {
            if n == 0 {
                self.len()
            } else {
                B.cb(n - 1) + 1
            }
        }
    }
    impl Cb for B
    where
        str: Ca,
    {
        fn cb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                "x".ca(n - 1) + 1
            }
        }
    }
}

#[test]
fn unsized_target_past_floor() {
    use unsized_target_m::Ca;
    // `cb` recurses on "x" (len 1), not on `self`, so the base case sees "x".
    assert_eq!("hello".ca(200), 200 + 1);
}

// ---------------------------------------------------------------------------------------------
// A `?Sized` method generic. The `__Mk`/`__Fp` params must keep `?Sized`, or naming `V` in the
// marker fails with E0277.
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 2)]
mod unsized_param_m {
    #[decycle]
    pub trait Pa {
        fn peek<V: ?Sized>(&self, v: &V, n: usize) -> usize;
    }
    #[decycle]
    pub trait Pb {
        fn pb(&self, n: usize) -> usize;
    }
    pub struct A;
    pub struct B;
    impl Pa for A
    where
        B: Pb,
    {
        fn peek<V: ?Sized>(&self, v: &V, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                B.pb(n - 1) + core::mem::size_of_val(v).min(1)
            }
        }
    }
    impl Pb for B
    where
        A: Pa,
    {
        fn pb(&self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                A.peek("s", n - 1) + 1
            }
        }
    }
}

#[test]
fn unsized_method_param_past_floor() {
    use unsized_param_m::Pa;
    assert_eq!(unsized_param_m::A.peek("s", 200), 200);
    // A Sized instantiation of the same `?Sized`-bounded param also works.
    assert_eq!(unsized_param_m::A.peek(&7u32, 200), 200);
}

// ---------------------------------------------------------------------------------------------
// A trait with an associated type. The cycle recurses only through `usize` methods, because a
// cross edge returning a sibling's associated type does not normalize under a generic rank
// (E0369/E0277). `make` is called only from outside the module, at a concrete `Self`.
// ---------------------------------------------------------------------------------------------

#[decycle(recurse_level = 2)]
mod assoc_carrying_m {
    #[decycle]
    pub trait Ca {
        type Out;
        fn make(&self) -> Self::Out;
        fn step(&self, n: usize) -> usize;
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
        type Out = usize;
        fn make(&self) -> Self::Out {
            1
        }
        fn step(&self, n: usize) -> usize {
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
                A.step(n - 1) + 1
            }
        }
    }
}

#[test]
fn assoc_carrying_trait_plain_recursion_past_floor_and_outside_assoc_call() {
    use assoc_carrying_m::Ca;
    // Associated types cost more stack per frame, so the depth is lower than 20000.
    assert_eq!(assoc_carrying_m::A.step(2000), 2000);
    // Called from outside the module.
    let out: usize = assoc_carrying_m::A.make();
    assert_eq!(out, 1);
}
