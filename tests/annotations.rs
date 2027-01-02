//! What each engine needs annotated, as the README's *What to annotate* table says. The
//! `wrap_types` engine reads only the name of a trait from `#[decycle] use`, so the trait needs
//! nothing where it is defined: here, a plain trait of this crate, one of another crate, and one of
//! `core`. The `unroll_traits` engine copies each trait, so it needs the trait announced there
//! (`engine_names::unroll_traits_needs_an_announced_trait` in `tests/ui.rs`). Wrapper types from
//! outside the module need nothing on either engine.
//!
//! The `flatten_bounds` engine reads the rules of each trait from its announcement, so it needs the
//! trait announced too, and a stand-in for a trait you cannot change, which may carry the real
//! trait's rules. It follows a bound on a wrapper only through a rule of the trait or an impl of
//! the module.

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

// ----- `flatten_bounds` ---------------------------------------------------------------------------

// `flatten_bounds` reads each trait of a `#[decycle] use` from its announcement, for its rules, so
// the trait must be announced where it is defined, as with `unroll_traits`
// (`flatten_bounds::flatten_bounds_needs_an_announced_trait` in `tests/ui.rs`). `Depth` is, with
// `#[decycle]`, and has no rules: a cycle through the module's impls needs none.
#[decycle::decycle(flatten_bounds)]
mod flattened_announced {
    #[decycle]
    use crate::Depth;

    pub struct A(pub Option<Box<B>>);
    pub struct B(pub Option<Box<A>>);

    impl Depth for A
    where
        B: Depth,
    {
        fn depth(&self) -> usize {
            self.0.as_ref().map_or(0, |b| b.depth()) + 1
        }
    }

    impl Depth for B
    where
        A: Depth,
    {
        fn depth(&self) -> usize {
            self.0.as_ref().map_or(0, |a| a.depth()) + 1
        }
    }
}

// A trait you cannot change gets a stand-in, as with `unroll_traits`: here announce-std's for
// `core::fmt::Display`. The module's impls implement the real trait.
#[decycle::decycle(flatten_bounds)]
mod flattened_std_stand_in {
    #[decycle]
    use announce_std::fmt::Display;

    pub struct A(pub Option<Box<B>>);
    pub struct B(pub Option<Box<A>>);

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

/// Stands for a crate you cannot change: a trait and its impl for `Vec`.
pub mod third_party {
    pub trait Count {
        fn count(&self) -> usize;
    }

    impl<T: Count> Count for Vec<T> {
        fn count(&self) -> usize {
            self.iter().map(Count::count).sum()
        }
    }
}

/// A stand-in for `third_party::Count`, announced with the rule that its impl for `Vec` has.
pub mod stand {
    #[decycle::announce::announce(
        announce = ::decycle::announce,
        mock = crate::third_party::Count,
        allow_std_prelude = true,
        meta = decycle::rules((Vec<$t:ty>) => { $t: Count })
    )]
    pub trait Count {
        fn count(&self) -> usize;
    }
}

// The rule of the stand-in leads `Vec<Node>: Count` back to `Node`: a cycle, which is broken.
#[decycle::decycle(flatten_bounds)]
mod flattened_stand_in_rules {
    #[decycle]
    use crate::stand::Count;
    use crate::third_party::Count;

    pub struct Node(pub Vec<Node>);

    impl Count for Node
    where
        Vec<Node>: Count,
    {
        fn count(&self) -> usize {
            1 + self.0.count()
        }
    }
}

#[test]
fn flatten_bounds_needs_an_announced_trait() {
    use crate::third_party::Count as _;
    let a = flattened_announced::A(Some(Box::new(flattened_announced::B(Some(Box::new(
        flattened_announced::A(None),
    ))))));
    assert_eq!(a.depth(), 3);

    let a = flattened_std_stand_in::A(Some(Box::new(flattened_std_stand_in::B(Some(Box::new(
        flattened_std_stand_in::A(None),
    ))))));
    assert_eq!(a.to_string(), "A(B(A))");

    let node = flattened_stand_in_rules::Node(vec![
        flattened_stand_in_rules::Node(vec![]),
        flattened_stand_in_rules::Node(vec![flattened_stand_in_rules::Node(vec![])]),
    ]);
    assert_eq!(node.count(), 4);
}

/// Announced with rules for `Vec` and `Box`, the wrappers that `flatten_bounds` follows a bound
/// through.
#[decycle::announce::announce(
    announce = ::decycle::announce,
    allow_std_prelude = true,
    meta = decycle::rules(
        (Vec<$t:ty>) => { $t: Height },
        (Box<$t:ty>) => { $t: Height }
    )
)]
pub trait Height {
    fn height(&self) -> usize;
}

impl<T: Height> Height for Vec<T> {
    fn height(&self) -> usize {
        self.iter().map(Height::height).max().unwrap_or(0)
    }
}

impl<T: Height> Height for Box<T> {
    fn height(&self) -> usize {
        (**self).height()
    }
}

// `Vec` and `Box` need nothing themselves, but `flatten_bounds` follows `Vec<B>: Height` and
// `Box<A>: Height` only through the rules of `Height`. Without them, the bounds would be left as
// written, and rustc would overflow on the cycle (`flatten_bounds::unmatched_bound_on_a_cycle` in
// `tests/ui.rs`).
#[decycle::decycle(flatten_bounds)]
mod flattened_wrappers {
    #[decycle]
    use crate::Height;

    pub struct A(pub Vec<B>);
    pub struct B(pub Option<Box<A>>);

    impl Height for A
    where
        Vec<B>: Height,
    {
        fn height(&self) -> usize {
            self.0.height() + 1
        }
    }

    impl Height for B
    where
        Box<A>: Height,
    {
        fn height(&self) -> usize {
            self.0.as_ref().map_or(0, |a| a.height()) + 1
        }
    }
}

/// Announced with no rules.
#[decycle::decycle]
pub trait Level {
    fn level(&self) -> usize;
}

// An impl of the module is followed too, so a wrapper whose impl the module writes needs no rule.
#[decycle::decycle(flatten_bounds)]
mod flattened_module_impl {
    #[decycle]
    use crate::Level;

    pub struct A(pub Option<Box<B>>);
    pub struct B(pub Option<Box<A>>);

    impl<T: Level> Level for Box<T> {
        fn level(&self) -> usize {
            (**self).level()
        }
    }

    impl Level for A
    where
        Box<B>: Level,
    {
        fn level(&self) -> usize {
            self.0.as_ref().map_or(0, |b| b.level()) + 1
        }
    }

    impl Level for B
    where
        Box<A>: Level,
    {
        fn level(&self) -> usize {
            self.0.as_ref().map_or(0, |a| a.level()) + 1
        }
    }
}

#[test]
fn flatten_bounds_follows_wrappers_through_rules() {
    use flattened_wrappers::{A, B};
    let a = A(vec![B(Some(Box::new(A(vec![])))), B(None)]);
    assert_eq!(a.height(), 3);

    let a = flattened_module_impl::A(Some(Box::new(flattened_module_impl::B(Some(Box::new(
        flattened_module_impl::A(None),
    ))))));
    assert_eq!(a.level(), 3);
}
