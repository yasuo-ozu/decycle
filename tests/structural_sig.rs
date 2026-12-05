//! Structural engine: carrying a method signature into terminator space.
#![allow(dead_code)]

use decycle::decycle;

#[decycle(structural)]
mod sig {
    #[decycle]
    pub trait Tr {
        type Out;
        type Key;
        /// A param typed through a `Self` projection. `Self::Out` mentions `Self`, so it needs the
        /// terminator cast (else E0308).
        fn seed(&self, s: Self::Out) -> i64;
        /// A projection that does not resolve to `Self` is forwarded unchanged. What counts is
        /// what the projection resolves to, not its spelling.
        fn plain(&self, k: Self::Key) -> i64;
        /// Impls may bind the receiver as `mut self`. The `mut` must not reach the bodiless
        /// `__run` decl ("patterns aren't allowed in functions without bodies").
        fn take(self) -> i64;
    }
    pub struct A(pub i64, pub Box<B>);
    pub struct B(pub i64);

    impl Tr for A
    where
        B: Tr,
    {
        type Out = Self;
        type Key = i64;
        fn seed(&self, s: Self::Out) -> i64 {
            self.0 + s.0
        }
        fn plain(&self, k: Self::Key) -> i64 {
            self.0 + k
        }
        fn take(mut self) -> i64 {
            self.0 += 5;
            self.0
        }
    }
    impl Tr for B
    where
        A: Tr,
    {
        type Out = Self;
        type Key = i64;
        fn seed(&self, s: Self::Out) -> i64 {
            self.0 + s.0
        }
        fn plain(&self, k: Self::Key) -> i64 {
            self.0 + k
        }
        fn take(mut self) -> i64 {
            self.0 += 5;
            self.0
        }
    }
}

#[test]
fn self_projection_param_is_cast() {
    use sig::Tr;
    assert_eq!(sig::B(1).seed(sig::B(2)), 3);
    assert_eq!(
        sig::A(1, Box::new(sig::B(0))).seed(sig::A(2, Box::new(sig::B(0)))),
        3
    );
}

#[test]
fn non_self_projection_param_is_forwarded_untouched() {
    use sig::Tr;
    assert_eq!(sig::B(1).plain(41), 42);
}

#[test]
fn mut_self_receiver_compiles_and_mutates() {
    use sig::Tr;
    // Checks the mutation: the `mut` stays on the copy with the user's body and off the bodiless
    // decl.
    assert_eq!(sig::B(10).take(), 15);
    assert_eq!(sig::A(10, Box::new(sig::B(0))).take(), 15);
}
