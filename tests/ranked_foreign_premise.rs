//! A cyclic-trait bound on a foreign, non-member type (`Vec<crate::other::Stmt>: Tr`) stays an
//! ordinary premise on the original trait. It is not rank-lowered to `TrRanked<Rank>`, which a
//! foreign head can never prove. So the program compiles and runs when the user supplies the
//! impl. Without that impl, the error is a plain E0277 on the original trait (the
//! `peel_foreign_last_segment` case in `tests/ui.rs`).
use decycle::decycle;

pub mod other {
    pub struct Stmt;
    pub struct Pair<T>(pub T);
}

// Default mode: the premise appears on the leaf and inductive impls, the final delegating impl,
// and the register-once fn in `shadowing_module`, where the bare `Tr` would name the dummy trait.
#[decycle]
mod m {
    #[decycle]
    pub trait Tr {
        fn f(&self) -> usize;
    }

    pub struct Stmt(pub Option<Box<Stmt>>);

    impl Tr for Stmt
    where
        Vec<crate::other::Stmt>: Tr,
    {
        fn f(&self) -> usize {
            match &self.0 {
                Some(inner) => inner.f() + 1,
                None => 1,
            }
        }
    }
}

// The premise, supplied as an ordinary impl of the original trait. `Vec` is not a cycle member,
// so the ranked engine must not ask it for `TrRanked`.
impl m::Tr for Vec<other::Stmt> {
    fn f(&self) -> usize {
        40 + self.len()
    }
}

// Bounded mode: the same shape, without the re-entry registry.
#[decycle(recurse_level = 3, support_infinite_cycle = false)]
mod b {
    #[decycle]
    pub trait Tb {
        fn g(&self) -> usize;
    }

    pub struct Node(pub Option<Box<Node>>);

    impl Tb for Node
    where
        Vec<crate::other::Stmt>: Tb,
    {
        fn g(&self) -> usize {
            match &self.0 {
                Some(inner) => inner.g() + 1,
                None => 1,
            }
        }
    }
}

impl b::Tb for Vec<other::Stmt> {
    fn g(&self) -> usize {
        100 + self.len()
    }
}

#[test]
fn foreign_premise_survives_on_original_trait_unbounded_default() {
    use m::Tr;
    let s = m::Stmt(Some(Box::new(m::Stmt(None))));
    assert_eq!(s.f(), 2);
    // The premise impl is an ordinary impl of the original trait.
    let v: Vec<other::Stmt> = vec![other::Stmt];
    assert_eq!(v.f(), 41);
}

#[test]
fn foreign_premise_survives_on_original_trait_bounded() {
    use b::Tb;
    let n = b::Node(Some(Box::new(b::Node(Some(Box::new(b::Node(None)))))));
    assert_eq!(n.g(), 3);
    let v: Vec<other::Stmt> = vec![other::Stmt, other::Stmt];
    assert_eq!(v.g(), 102);
}

// A two-member cycle with such a premise, recursing past the floor. The premise is not an edge of
// the cycle, and it is shared with the sibling, so both members register their re-entry fns.
#[decycle]
mod two {
    #[decycle]
    pub trait Tw {
        fn h(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Tw for A
    where
        B: Tw,
        crate::other::Stmt: Tw,
    {
        fn h(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                B.h(n - 1) + 1
            }
        }
    }

    impl Tw for B
    where
        A: Tw,
    {
        fn h(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                A.h(n - 1) + 1
            }
        }
    }
}

impl two::Tw for other::Stmt {
    fn h(&self, _n: u32) -> u32 {
        0
    }
}

#[test]
fn foreign_premise_in_a_two_member_cycle_past_the_floor() {
    use two::Tw;
    assert_eq!(two::A.h(100), 100);
    assert_eq!(two::B.h(101), 101);
}

// The same cycle at `recurse_level = 1`, entered at `B`: the first floor reached is `A`'s, before
// any frame of `A` has run, so only `B`'s frame can register `A`'s re-entry fn. It can do so only
// when it can prove what `A`'s impl needs, so the premise is shared with `B`.
#[decycle(recurse_level = 1)]
mod shallow {
    #[decycle]
    pub trait Ts {
        fn k(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Ts for A
    where
        B: Ts,
        crate::other::Stmt: Ts,
    {
        fn k(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                B.k(n - 1) + 1
            }
        }
    }

    impl Ts for B
    where
        A: Ts,
    {
        fn k(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                A.k(n - 1) + 1
            }
        }
    }
}

impl shallow::Ts for other::Stmt {
    fn k(&self, _n: u32) -> u32 {
        0
    }
}

#[test]
fn foreign_premise_shared_with_the_sibling_that_reaches_the_floor_first() {
    use shallow::Ts;
    assert_eq!(shallow::B.k(1), 1);
    assert_eq!(shallow::B.k(50), 50);
    assert_eq!(shallow::A.k(51), 51);
}

// The same, with the outside type named like a member (`crate::other::Stmt` beside the member
// `Stmt`). The sharing used to read the bound before the module's own types were renamed, so it
// matched the member by its last segment and kept the bound as an edge, while `finalize` reads it
// as a premise. The premise was not shared, and the recursion past the floor panicked again.
#[decycle(recurse_level = 1)]
mod same_name {
    #[decycle]
    pub trait Tn {
        fn k(&self, n: u32) -> u32;
    }

    pub struct Stmt;
    pub struct B;

    impl Tn for Stmt
    where
        B: Tn,
        crate::other::Stmt: Tn,
    {
        fn k(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                B.k(n - 1) + 1
            }
        }
    }

    impl Tn for B
    where
        Stmt: Tn,
    {
        fn k(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Stmt.k(n - 1) + 1
            }
        }
    }
}

impl same_name::Tn for other::Stmt {
    fn k(&self, _n: u32) -> u32 {
        0
    }
}

#[test]
fn foreign_premise_on_a_type_named_like_a_member_is_shared() {
    use same_name::Tn;
    assert_eq!(same_name::B.k(50), 50);
    assert_eq!(same_name::Stmt.k(51), 51);
}

// The same with generic members: `crate::other::Pair<T>` beside the member `Pair<T>`.
#[decycle(recurse_level = 1)]
mod same_name_generic {
    #[decycle]
    pub trait Tg {
        fn k(&self, n: u32) -> u32;
    }

    pub struct Pair<T>(pub T);
    pub struct B<T>(pub T);

    impl<T: Copy> Tg for Pair<T>
    where
        B<T>: Tg,
        crate::other::Pair<T>: Tg,
    {
        fn k(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                B(self.0).k(n - 1) + 1
            }
        }
    }

    impl<T: Copy> Tg for B<T>
    where
        Pair<T>: Tg,
    {
        fn k(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                Pair(self.0).k(n - 1) + 1
            }
        }
    }
}

impl<T> same_name_generic::Tg for other::Pair<T> {
    fn k(&self, _n: u32) -> u32 {
        0
    }
}

#[test]
fn foreign_premise_on_a_generic_type_named_like_a_member_is_shared() {
    use same_name_generic::Tg;
    assert_eq!(same_name_generic::B(1u8).k(50), 50);
    assert_eq!(same_name_generic::Pair(1u8).k(51), 51);
}
