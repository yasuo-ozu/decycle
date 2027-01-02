//! A `macro_rules!` definition inside a `#[decycle]` module is transparent to both engines: it is
//! re-emitted in place, and its textual scope still reaches the (re-emitted) cyclic impl bodies —
//! including a macro whose body names a cycle type and calls a cyclic method.
//!
//! An item-position macro call is re-emitted in place too, as written. What it expands to takes no
//! part in the cycle. The ranked engine used to reject it ("macro is not supported in #[decycle]
//! module"), followed by an E0275 per cyclic bound. It still rejects a call whose tokens name a
//! `#[decycle]` trait (the `ranked_module_macro_names_trait` UI cases). Such a call can be made
//! outside the module instead (`ranked_way_out`).

use decycle::decycle;

#[decycle]
pub trait Tr {
    fn f(&self, n: u32) -> u32;
}

#[decycle]
mod ranked {
    macro_rules! dec {
        ($n:expr) => {
            $n - 1
        };
    }

    /// Names a cycle head and a cyclic method from inside the macro body.
    macro_rules! hop_b {
        ($n:expr) => {
            B.step(dec!($n)) + 1
        };
    }

    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Loop for A
    where
        B: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                hop_b!(n)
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
                A.step(dec!(n)) + 1
            }
        }
    }

    pub fn run(n: u32) -> u32 {
        dec!(n + 1) + A.step(0)
    }

    macro_rules! leaf {
        ($name:ident, $v:expr) => {
            pub struct $name;
            impl Loop for $name {
                fn step(&self, _n: u32) -> u32 {
                    $v
                }
            }
        };
    }
    // A call that defines a `macro_rules!` for the cyclic bodies below.
    macro_rules! define_hop {
        () => {
            macro_rules! hop {
                ($x:expr, $n:expr) => {
                    $x.step(dec!($n)) + 2
                };
            }
        };
    }

    // Item-position calls: a struct with a plain impl of the trait, and a macro definition.
    leaf!(One, 100);
    define_hop!();

    pub struct C;
    pub struct D;

    impl Loop for C
    where
        D: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                crate::ranked::Loop::step(&One, 0)
            } else {
                hop!(D, n)
            }
        }
    }

    impl Loop for D
    where
        C: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                hop!(C, n)
            }
        }
    }
}

// The case from the report: the trait comes in through `#[decycle] use`.
#[decycle]
mod ranked_use {
    #[decycle]
    use super::Tr;

    macro_rules! leaf {
        ($name:ident) => {
            pub struct $name;
        };
    }
    leaf!(One);

    pub struct A;
    pub struct B;

    impl Tr for A
    where
        B: Tr,
    {
        fn f(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                B.f(n - 1) + 1
            }
        }
    }

    impl Tr for B
    where
        A: Tr,
    {
        fn f(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                A.f(n - 1) + 1
            }
        }
    }
}

// The way out that error gives: the call is made outside the module, and the cycle's body calls
// the impl's method by the trait's full path.
macro_rules! impl_for {
    ($tr:path, $t:path, $v:expr) => {
        impl $tr for $t {
            fn step(&self, _n: u32) -> u32 {
                $v
            }
        }
    };
}
impl_for!(ranked_way_out::Loop, ranked_way_out::Leaf, 100);

#[decycle]
mod ranked_way_out {
    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct Leaf;
    pub struct A;
    pub struct B;

    impl Loop for A
    where
        B: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                <Leaf as crate::ranked_way_out::Loop>::step(&Leaf, 0)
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
            A.step(n) + 1
        }
    }
}

#[decycle(structural)]
mod structural {
    macro_rules! dec {
        ($n:expr) => {
            $n - 1
        };
    }
    macro_rules! leaf {
        ($name:ident) => {
            pub struct $name;
        };
    }
    leaf!(One);

    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A(pub Option<Box<B>>);
    pub struct B(pub Option<Box<A>>);

    impl Loop for A
    where
        B: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            match &self.0 {
                Some(b) if n > 0 => b.step(dec!(n)) + 1,
                _ => 0,
            }
        }
    }

    impl Loop for B
    where
        A: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            match &self.0 {
                Some(a) if n > 0 => a.step(dec!(n)) + 1,
                _ => 0,
            }
        }
    }
}

#[test]
fn ranked_macro_rules_is_transparent() {
    use ranked::Loop;
    assert_eq!(ranked::A.step(10), 10);
    assert_eq!(ranked::B.step(7), 7);
    assert_eq!(ranked::run(5), 5);
}

#[test]
fn ranked_item_macro_call_is_passed_through() {
    use ranked::Loop;
    assert_eq!(ranked::One.step(3), 100);
    assert_eq!(ranked::C.step(0), 100);
    assert_eq!(ranked::D.step(1), 102);
    // Far past the floor.
    assert_eq!(ranked::D.step(40), 80);
    assert_eq!(ranked_use::A.f(30), 30);
    let _ = ranked_use::One;
}

#[test]
fn ranked_item_macro_call_outside_the_module() {
    use ranked_way_out::Loop;
    assert_eq!(ranked_way_out::Leaf.step(0), 100);
    assert_eq!(ranked_way_out::A.step(0), 100);
    // Far past the floor.
    assert_eq!(ranked_way_out::B.step(20), 141);
}

#[test]
fn structural_macro_rules_is_transparent() {
    use structural::{Loop, A, B};
    let chain = A(Some(Box::new(B(Some(Box::new(A(None)))))));
    assert_eq!(chain.step(5), 2);
    let _ = structural::One;
}
