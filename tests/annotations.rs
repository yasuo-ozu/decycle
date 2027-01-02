//! What each engine needs annotated, as the README's *What to annotate* table says. The
//! `wrap_types` engine reads only the name of a trait from `#[decycle] use`, so the trait needs
//! nothing where it is defined: here, a plain trait of this crate, one of another crate, and one of
//! `core`. The `unroll_traits` engine copies each trait, so it needs the trait announced there
//! (`engine_names::unroll_traits_needs_an_announced_trait` in `tests/ui.rs`). Wrapper types from
//! outside the module need nothing on either engine.

use traitdef::real::Weigh;

/// A plain trait of this crate, outside the module, with nothing on it.
pub trait Size {
    fn size(&self) -> usize;
}

#[decycle::decycle(wrap_types)]
mod plain_traits {
    #[decycle]
    use crate::Size;
    #[decycle]
    use ::core::fmt::Display;
    #[decycle]
    use traitdef::real::Weigh;

    pub struct A(pub Option<Box<B>>);
    pub struct B(pub Option<Box<A>>);

    impl Size for A
    where
        B: Size,
    {
        fn size(&self) -> usize {
            self.0.as_ref().map_or(0, |b| b.size()) + 1
        }
    }

    impl Size for B
    where
        A: Size,
    {
        fn size(&self) -> usize {
            self.0.as_ref().map_or(0, |a| a.size()) + 1
        }
    }

    impl Weigh for A
    where
        B: Weigh,
    {
        fn weigh(&self, depth: usize) -> usize {
            self.0.as_ref().map_or(depth, |b| b.weigh(depth + 1) + 1)
        }
    }

    impl Weigh for B
    where
        A: Weigh,
    {
        fn weigh(&self, depth: usize) -> usize {
            self.0.as_ref().map_or(depth, |a| a.weigh(depth + 1) + 100)
        }
    }

    impl Display for A
    where
        B: Display,
    {
        fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            match &self.0 {
                Some(b) => write!(f, "A({})", b),
                None => write!(f, "A"),
            }
        }
    }

    impl Display for B
    where
        A: Display,
    {
        fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            match &self.0 {
                Some(a) => write!(f, "B({})", a),
                None => write!(f, "B"),
            }
        }
    }
}

#[test]
fn wrap_types_needs_nothing_at_the_trait() {
    use plain_traits::{A, B};
    let a = A(Some(Box::new(B(Some(Box::new(A(None)))))));
    assert_eq!(a.size(), 3);
    // inner A at depth 2: 2; B: 2 + 100; outer A: 102 + 1
    assert_eq!(a.weigh(0), 103);
    assert_eq!(a.to_string(), "A(B(A))");
}

/// Announced where it is defined, which the `unroll_traits` engine needs.
#[decycle::decycle]
pub trait Depth {
    fn depth(&self) -> usize;
}

// `Vec` and `Box` come from outside the module, and need nothing. The `unroll_traits` engine peels
// `Vec<B>: Depth` down to `B: Depth`, and `Box<A>: Depth` down to `A: Depth`.
#[decycle::decycle]
mod unrolled_wrappers {
    #[decycle]
    use crate::Depth;

    pub struct A(pub Vec<B>);
    pub struct B(pub Option<Box<A>>);

    impl Depth for A
    where
        Vec<B>: Depth,
    {
        fn depth(&self) -> usize {
            self.0.iter().map(|b| b.depth()).max().unwrap_or(0) + 1
        }
    }

    impl Depth for B
    where
        Box<A>: Depth,
    {
        fn depth(&self) -> usize {
            self.0.as_ref().map_or(0, |a| a.depth()) + 1
        }
    }
}

// The `wrap_types` engine keeps a bound on a wrapper as it is, so the wrapper must implement the
// trait: here the module forwards it for `Box<T>`. The wrapper itself needs no annotation.
#[decycle::decycle(wrap_types)]
mod wrapped_wrappers {
    #[decycle]
    use crate::Depth;

    pub struct A(pub Option<Box<B>>);
    pub struct B(pub Option<Box<A>>);

    impl<T: Depth> Depth for Box<T> {
        fn depth(&self) -> usize {
            (**self).depth()
        }
    }

    impl Depth for A
    where
        Box<B>: Depth,
    {
        fn depth(&self) -> usize {
            self.0.as_ref().map_or(0, |b| b.depth()) + 1
        }
    }

    impl Depth for B
    where
        Box<A>: Depth,
    {
        fn depth(&self) -> usize {
            self.0.as_ref().map_or(0, |a| a.depth()) + 1
        }
    }
}

#[test]
fn wrappers_from_outside_need_nothing() {
    use unrolled_wrappers::{A, B};
    let a = A(vec![B(Some(Box::new(A(vec![])))), B(None)]);
    assert_eq!(a.depth(), 3);

    let a = wrapped_wrappers::A(Some(Box::new(wrapped_wrappers::B(Some(Box::new(
        wrapped_wrappers::A(None),
    ))))));
    assert_eq!(a.depth(), 3);
}
