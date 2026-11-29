//! Traits announced with a `repeater`: their relative types are carried through it, so a
//! `#[decycle] use` in another module binds the trait's own types, not the names of the module, and
//! the generic parameters in a carried type are renamed with the trait's.

decycle::announce::define_repeater!(crate::__repeater);

pub mod defs {
    pub struct Local(pub usize);
    pub struct Wrap<T>(pub T);

    #[decycle::announce::announce(announce = ::decycle::announce, repeater = crate::__repeater)]
    pub trait Measure {
        fn measure(&self, depth: usize) -> Local;
    }

    #[decycle::announce::announce(announce = ::decycle::announce, repeater = crate::__repeater)]
    pub trait Gen<T> {
        fn gen(&self, t: T, depth: usize) -> Wrap<T>;
    }
}

#[decycle::decycle]
mod user {
    // A `Local` of its own: the carried trait must not bind it.
    pub struct Local;

    #[decycle]
    use crate::defs::Measure;

    pub struct A(pub Option<Box<B>>);
    pub struct B(pub usize);

    impl Measure for A
    where
        B: Measure,
    {
        fn measure(&self, depth: usize) -> crate::defs::Local {
            match &self.0 {
                Some(b) => crate::defs::Local(b.measure(depth + 1).0 + 1),
                None => crate::defs::Local(depth),
            }
        }
    }

    impl Measure for B {
        fn measure(&self, depth: usize) -> crate::defs::Local {
            crate::defs::Local(self.0 * 10 + depth)
        }
    }
}

#[decycle::decycle]
mod generic_user {
    #[decycle]
    use crate::defs::Gen;

    pub struct A(pub Option<Box<B>>);
    pub struct B(pub usize);

    impl Gen<usize> for A
    where
        B: Gen<usize>,
    {
        fn gen(&self, t: usize, depth: usize) -> crate::defs::Wrap<usize> {
            match &self.0 {
                Some(b) => crate::defs::Wrap(b.gen(t, depth + 1).0 + 1),
                None => crate::defs::Wrap(t + depth),
            }
        }
    }

    impl Gen<usize> for B {
        fn gen(&self, t: usize, depth: usize) -> crate::defs::Wrap<usize> {
            crate::defs::Wrap(t + self.0 * 10 + depth)
        }
    }
}

#[test]
fn relative_type_binds_the_definition() {
    use defs::Measure as _;
    let _ = user::Local;
    let a = user::A(Some(Box::new(user::B(3))));
    // B: 3 * 10 + 1 = 31; A: 31 + 1 = 32
    assert_eq!(a.measure(0).0, 32);
}

#[test]
fn generic_parameter_in_a_carried_type() {
    use defs::Gen as _;
    let a = generic_user::A(Some(Box::new(generic_user::B(3))));
    // B: 5 + 30 + 1 = 36; A: 36 + 1 = 37
    assert_eq!(a.gen(5, 0).0, 37);
}
