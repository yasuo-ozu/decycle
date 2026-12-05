//! Regressions for the ranked engine's support passes, which run before `finalize`. Each case
//! checks a real value: these programs compiled to a wrong answer, were wrongly rejected, or
//! panicked the proc macro.

/// `super::`-rooted paths in value position keep pointing where the caller meant.
///
/// `finalize` re-emits each adopted impl one or two modules deeper. There `super::` names the
/// processed module, which glob-imports everything from the real parent. So if the module has its
/// own `helper`, an unlifted `super::helper()` quietly returns 1 instead of 100.
mod super_value_paths {
    pub fn helper() -> usize {
        100
    }

    pub const SEED: usize = 1000;

    pub struct Outer {
        pub n: usize,
    }
    impl Outer {
        pub fn weight(&self) -> usize {
            self.n * 3
        }
    }

    // `Shadow` exists only so the `match` in the body below has an arm that must NOT be taken.
    #[allow(dead_code)]
    pub enum Tag {
        Real,
        Shadow,
    }
    pub fn make_tag() -> Tag {
        Tag::Real
    }

    #[decycle::decycle]
    // The shadows below are unused when paths resolve correctly.
    #[allow(dead_code)]
    pub mod m {
        #[decycle]
        pub trait Tr {
            fn f(&self) -> usize;
        }

        // Each name the bodies reach through `super::` also exists here, one level too shallow.
        // Each shadow returns a different value, so a wrong resolution changes the result.
        pub fn helper() -> usize {
            1
        }
        pub const SEED: usize = 2;
        pub struct Outer {
            pub n: usize,
        }
        impl Outer {
            pub fn weight(&self) -> usize {
                self.n
            }
        }
        pub enum Tag {
            Real,
            Shadow,
        }
        pub fn make_tag() -> Tag {
            Tag::Shadow
        }

        pub struct A(pub Box<B>);
        pub struct B(pub Option<Box<A>>);

        impl Tr for A
        where
            B: Tr,
        {
            fn f(&self) -> usize {
                // A plain expression path (a free fn) and a const, both `super::`-rooted.
                super::helper() + super::SEED + self.0.f()
            }
        }

        impl Tr for B
        where
            A: Tr,
        {
            fn f(&self) -> usize {
                // A struct-literal path and a pattern path, matched against another `super::`
                // call. All three must name the outer items.
                let outer = super::Outer { n: 10 };
                let base = match super::make_tag() {
                    super::Tag::Real => outer.weight(),
                    super::Tag::Shadow => 0,
                };
                base + self.0.as_ref().map(|a| a.f()).unwrap_or(0)
            }
        }
    }

    #[test]
    fn super_rooted_value_paths_name_the_real_parent() {
        use m::Tr as _;
        // Correct: helper() = 100, SEED = 1000, `Outer{n:10}.weight()` = 30, `make_tag()` = Real.
        // The module's own items would give 1 + 2 + 0.
        assert_eq!(m::B(None).f(), 30);
        assert_eq!(m::A(Box::new(m::B(None))).f(), 100 + 1000 + 30);
        assert_eq!(
            m::B(Some(Box::new(m::A(Box::new(m::B(None)))))).f(),
            30 + 1130
        );
    }
}

/// A foreign bound target does not join a local sibling's premise group.
///
/// A bound on a foreign type (`crate::…::other::B: Tr`) must not be read as the member `B` just
/// because the last path segment matches. Otherwise `B`'s premises are copied into `A`'s impl, and
/// `A<NotClone>: Tr` no longer holds (E0599).
mod foreign_bound_target {
    pub mod other {
        pub struct B;
    }

    #[decycle::decycle]
    pub mod m {
        #[decycle]
        pub trait Tr {
            fn f(&self) -> usize;
        }

        pub struct A<T>(pub T);
        pub struct B<T>(pub T);

        // `A` is its own cycle. The second bound is a premise on a foreign type that only
        // shares its last segment with the member `B`.
        impl<T> Tr for A<T>
        where
            A<T>: Tr,
            crate::foreign_bound_target::other::B: Tr,
        {
            fn f(&self) -> usize {
                1
            }
        }

        // The sibling, whose `T: Clone` must stay put: nothing obligates `A` to prove it.
        impl<T> Tr for B<T>
        where
            T: Clone,
        {
            fn f(&self) -> usize {
                2
            }
        }
    }

    impl m::Tr for other::B {
        fn f(&self) -> usize {
            7
        }
    }

    /// Not `Clone` on purpose: a wrongly shared premise rejects it.
    pub struct NotClone;

    #[test]
    fn foreign_target_does_not_inject_a_siblings_premise() {
        use m::Tr as _;
        assert_eq!(m::A(NotClone).f(), 1);
        assert_eq!(m::B(1u8).f(), 2);
        assert_eq!(other::B.f(), 7);
    }
}

/// Raw identifiers work. Generated names put a user ident into a `format!`, and `Ident::new`
/// panics on the `#` of a raw identifier. A cycle head `r#loop` in a module `r#match` must not
/// abort the compilation.
mod raw_identifiers {
    #[decycle::decycle]
    #[allow(non_camel_case_types)]
    pub mod r#match {
        #[decycle]
        pub trait Tr {
            fn depth(&self) -> usize;
        }

        pub struct r#loop(pub Box<r#struct>);
        pub struct r#struct(pub Option<Box<r#loop>>);

        impl Tr for r#loop
        where
            r#struct: Tr,
        {
            fn depth(&self) -> usize {
                self.0.depth() + 1
            }
        }

        impl Tr for r#struct
        where
            r#loop: Tr,
        {
            fn depth(&self) -> usize {
                self.0.as_ref().map(|l| l.depth()).unwrap_or(0) + 1
            }
        }
    }

    #[test]
    fn raw_ident_cycle_head_and_module() {
        use r#match::Tr as _;
        let leaf = r#match::r#struct(None);
        assert_eq!(leaf.depth(), 1);
        let nested = r#match::r#loop(Box::new(r#match::r#struct(Some(Box::new(
            r#match::r#loop(Box::new(r#match::r#struct(None))),
        )))));
        assert_eq!(nested.depth(), 4);
    }
}
