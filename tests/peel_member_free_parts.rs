//! The ranked engine peels a wrapped cyclic bound to the cycle members inside it, and gives the
//! wrapper's other type arguments no bound: which of them the wrapper's impl constrains is up to
//! that impl, which decycle does not see. Each module below bounds a wrapper whose impl asks for
//! the trait on the member only, so each bound holds by that impl. They failed to compile when the
//! peel read every type argument as a premise on the trait (`u8: Loop`, `String: Loop`,
//! `PhantomData<T>: Loop`).
//!
//! The bodies call through the wrapper by the trait's path: inside a ranked body the bare name of a
//! `#[decycle]` trait reaches only the cycle members.

pub struct Map<K, V>(pub Vec<(K, V)>);

/// The tuple's impl bounds its first element only.
#[decycle::decycle]
pub mod tuple_with_u8 {
    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Loop for A
    where
        (B, u8): Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                crate::tuple_with_u8::Loop::step(&(B, 7u8), n - 1) + 1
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

impl<X: tuple_with_u8::Loop> tuple_with_u8::Loop for (X, u8) {
    fn step(&self, n: u32) -> u32 {
        self.0.step(n)
    }
}

/// The map's impl bounds its values only.
#[decycle::decycle]
pub mod map_key {
    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;

    impl Loop for A
    where
        crate::Map<String, B>: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                crate::map_key::Loop::step(&crate::Map(vec![(String::new(), B)]), n - 1) + 1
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

impl<K, V: map_key::Loop> map_key::Loop for Map<K, V> {
    fn step(&self, n: u32) -> u32 {
        self.0.iter().map(|(_, v)| v.step(n)).sum()
    }
}

/// A member-free part that mentions the impl's own parameter: reading it as a premise narrowed the
/// impl to the `T`s with `PhantomData<T>: Loop`, which is none.
#[decycle::decycle]
pub mod generic_part {
    use core::marker::PhantomData;

    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A<T>(pub PhantomData<T>);
    pub struct B;

    impl<T> Loop for A<T>
    where
        (B, PhantomData<T>): Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                crate::generic_part::Loop::step(&(B, PhantomData::<T>), n - 1) + 1
            }
        }
    }

    impl Loop for B
    where
        A<String>: Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                A::<String>(PhantomData).step(n - 1) + 1
            }
        }
    }
}

impl<X: generic_part::Loop, Y> generic_part::Loop for (X, Y) {
    fn step(&self, n: u32) -> u32 {
        self.0.step(n)
    }
}

/// A cycle member named by a path inside the wrapper is no edge, but a call through the wrapper's
/// own impl reaches it on that impl's bound, past the floor too.
#[decycle::decycle]
pub mod path_member_through_wrapper {
    #[decycle]
    pub trait Loop {
        fn step(&self, n: u32) -> u32;
    }

    pub struct A;
    pub struct B;
    pub struct C;

    impl Loop for A
    where
        (B, crate::path_member_through_wrapper::C): Loop,
    {
        fn step(&self, n: u32) -> u32 {
            if n == 0 {
                0
            } else {
                crate::path_member_through_wrapper::Loop::step(&(B, C), n - 1) + 1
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

    impl Loop for C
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

impl<X: path_member_through_wrapper::Loop, Y: path_member_through_wrapper::Loop>
    path_member_through_wrapper::Loop for (X, Y)
{
    fn step(&self, n: u32) -> u32 {
        self.0.step(n).max(self.1.step(n))
    }
}

#[test]
fn tuple_impl_bounding_one_element() {
    use tuple_with_u8::Loop;
    assert_eq!(tuple_with_u8::A.step(5), 5);
    assert_eq!(tuple_with_u8::A.step(100), 100);
}

#[test]
fn map_impl_bounding_its_values() {
    use map_key::Loop;
    assert_eq!(map_key::A.step(5), 5);
    assert_eq!(map_key::A.step(100), 100);
}

#[test]
fn member_free_part_mentioning_an_impl_parameter() {
    use core::marker::PhantomData;
    use generic_part::Loop;
    assert_eq!(generic_part::A::<String>(PhantomData).step(5), 5);
    assert_eq!(generic_part::B.step(100), 100);
}

#[test]
fn path_spelled_member_reached_through_the_wrapper() {
    use path_member_through_wrapper::Loop;
    assert_eq!(path_member_through_wrapper::A.step(5), 5);
    assert_eq!(path_member_through_wrapper::A.step(30), 30);
}
