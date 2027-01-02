//! A wrapper whose impl in the module asks another trait of its argument
//! (`impl<T: Clone> Tr for Wrap<T>`). `Wrap<Stmt>: Tr` then asks `Stmt: Clone`, which is no edge of
//! the cycle. The structural engine reads the wrapper's impl instead of taking the wrapper to need
//! `Stmt: Tr`, and a forwarding check on a wrapper around it gives its element the same bounds.
//!
//! Each scenario with a cycle recurses 300 levels. Where the ranked engine handles it too, it runs
//! under both.

#![allow(dead_code)]

macro_rules! under {
    ($name:ident [$($engine:ident)?] { $($items:tt)* }) => {
        #[decycle::decycle($($engine)?)]
        pub mod $name {
            $($items)*
        }
    };
}

// No cycle: `Wrap<Stmt>: Tr` needs only `Stmt: Clone`.
macro_rules! no_cycle {
    ($name:ident $(, $engine:ident)?) => {
        under! { $name [$($engine)?] {
            #[decycle]
            pub trait Tr {
                fn count(&self) -> usize;
            }
            #[derive(Clone)]
            pub struct Wrap<T>(pub T);
            #[derive(Clone)]
            pub struct Stmt(pub Option<Box<Wrap<Stmt>>>);
            impl<T: Clone> Tr for Wrap<T> {
                fn count(&self) -> usize {
                    let _copy: T = self.0.clone();
                    1
                }
            }
            impl Tr for Stmt
            where
                Wrap<Stmt>: Tr,
            {
                fn count(&self) -> usize {
                    1 + self.0.as_ref().map_or(0, |w| Tr::count(&**w))
                }
            }
        } }
    };
}
no_cycle!(no_cycle_ranked);
no_cycle!(no_cycle_structural, structural);

#[test]
fn a_bound_of_another_trait_is_no_cycle() {
    macro_rules! check {
        ($m:ident) => {{
            use $m::*;
            fn need<T: Tr>(t: &T) -> usize {
                t.count()
            }
            let s = Stmt(Some(Box::new(Wrap(Stmt(Some(Box::new(Wrap(Stmt(None)))))))));
            assert_eq!(need(&s), 2);
            assert_eq!(need(&Wrap(s)), 1);
        }};
    }
    check!(no_cycle_ranked);
    check!(no_cycle_structural);
}

// A cycle through the wrapper, whose impl also asks `T: Clone`.
macro_rules! cycle {
    ($name:ident $(, $engine:ident)?) => {
        under! { $name [$($engine)?] {
            #[decycle]
            pub trait Tr {
                fn count(&self) -> usize;
            }
            #[derive(Clone)]
            pub struct Wrap<T>(pub T);
            #[derive(Clone)]
            pub struct Stmt(pub Option<Box<Wrap<Stmt>>>);
            impl<T: Tr + Clone> Tr for Wrap<T> {
                fn count(&self) -> usize {
                    self.0.clone().count()
                }
            }
            impl Tr for Stmt
            where
                Wrap<Stmt>: Tr,
            {
                fn count(&self) -> usize {
                    1 + self.0.as_ref().map_or(0, |w| Tr::count(&**w))
                }
            }
        } }
    };
}
cycle!(cycle_ranked);
cycle!(cycle_structural, structural);

#[test]
fn a_cycle_through_a_wrapper_that_asks_another_trait() {
    macro_rules! check {
        ($m:ident) => {{
            use $m::*;
            let mut s = Stmt(None);
            for _ in 0..300 {
                s = Stmt(Some(Box::new(Wrap(s))));
            }
            assert_eq!(s.count(), 301);
            assert_eq!(Wrap(s).count(), 301);
        }};
    }
    check!(cycle_ranked);
    check!(cycle_structural);
}

// The same on a generic member: `Stmt<S>: Clone` needs the impl's `S: Clone`.
macro_rules! generic_member {
    ($name:ident $(, $engine:ident)?) => {
        under! { $name [$($engine)?] {
            #[decycle]
            pub trait Tr {
                fn count(&self) -> usize;
            }
            #[derive(Clone)]
            pub struct Wrap<T>(pub T);
            #[derive(Clone)]
            pub struct Stmt<S>(pub S, pub Option<Box<Wrap<Stmt<S>>>>);
            impl<T: Tr + Clone> Tr for Wrap<T> {
                fn count(&self) -> usize {
                    self.0.clone().count()
                }
            }
            impl<S: Clone> Tr for Stmt<S>
            where
                Wrap<Stmt<S>>: Tr,
            {
                fn count(&self) -> usize {
                    1 + self.1.as_ref().map_or(0, |w| Tr::count(&**w))
                }
            }
        } }
    };
}
generic_member!(generic_member_ranked);
generic_member!(generic_member_structural, structural);

#[test]
fn a_generic_member_behind_a_wrapper_that_asks_another_trait() {
    macro_rules! check {
        ($m:ident) => {{
            use $m::*;
            let mut s = Stmt(7u8, None);
            for _ in 0..300 {
                s = Stmt(7u8, Some(Box::new(Wrap(s))));
            }
            assert_eq!(s.count(), 301);
        }};
    }
    check!(generic_member_ranked);
    check!(generic_member_structural);
}

// `Box`'s impl is outside the module, so the bound `Box<Wrap<Stmt>>: Tr` is stripped and checked
// with `for<E: Tr> Box<Wrap<E>>: Tr`. `Wrap`'s impl asks `E: Clone` too, so the check gives `E`
// that bound. Structural only: the ranked engine gives E0277 here.
under! { nested_structural [structural] {
    #[decycle]
    pub trait Tr {
        fn count(&self) -> usize;
    }
    #[derive(Clone)]
    pub struct Wrap<T>(pub T);
    #[derive(Clone)]
    pub struct Stmt(pub Option<Box<Wrap<Stmt>>>);
    impl<T: Tr + Clone> Tr for Wrap<T> {
        fn count(&self) -> usize {
            self.0.clone().count()
        }
    }
    impl Tr for Stmt
    where
        Box<Wrap<Stmt>>: Tr,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, Tr::count)
        }
    }
} }

impl<T: nested_structural::Tr + ?Sized> nested_structural::Tr for Box<T> {
    fn count(&self) -> usize {
        (**self).count()
    }
}

#[test]
fn a_forwarding_check_carries_the_wrappers_bounds() {
    use nested_structural::*;
    let mut s = Stmt(None);
    for _ in 0..300 {
        s = Stmt(Some(Box::new(Wrap(s))));
    }
    assert_eq!(s.count(), 301);
}
