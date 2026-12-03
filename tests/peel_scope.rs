//! A cycle member is recognised only by a bare ident. A multi-segment path is an outer type as a
//! whole, even when its last segment matches a member's name.
#![allow(dead_code)]

use decycle::decycle;

pub mod other {
    pub struct Stmt(pub usize);
    pub struct Wrap<T>(pub T);
}

// `crate::other::Stmt` is not peeled as if it were the local `Stmt` (else the foreign type gets
// rank-lowering obligations, `other::Stmt: TrRanked<((((..`). A real member inside a foreign
// wrapper is still found: only the head path is rejected, not its arguments.
#[decycle]
mod nested_member {
    #[decycle]
    pub trait Tr {
        fn f(&self) -> usize;
    }
    pub struct Stmt(pub Option<Box<Stmt>>);

    // `crate::other::Wrap<Stmt>` is foreign at the head, but the bare `Stmt` inside it is a
    // member, so this peels to `Stmt: Tr` and compiles.
    impl Tr for Stmt
    where
        crate::other::Wrap<Stmt>: Tr,
    {
        fn f(&self) -> usize {
            match &self.0 {
                Some(inner) => inner.f() + 1,
                None => 0,
            }
        }
    }
}

#[test]
fn member_nested_in_a_foreign_wrapper_is_still_peeled() {
    use nested_member::Tr;
    assert_eq!(nested_member::Stmt(None).f(), 0);
    assert_eq!(
        nested_member::Stmt(Some(Box::new(nested_member::Stmt(None)))).f(),
        1
    );
}

// A `self::`-qualified member is the same item as the bare spelling, as on the trait side, so it
// still peels.
#[decycle]
mod self_qualified_member {
    #[decycle]
    pub trait Tr {
        fn f(&self) -> usize;
    }
    pub struct Stmt(pub Option<Box<Stmt>>);

    impl Tr for Stmt
    where
        Box<self::Stmt>: Tr,
    {
        fn f(&self) -> usize {
            match &self.0 {
                Some(inner) => inner.f() + 1,
                None => 0,
            }
        }
    }
}

#[test]
fn self_qualified_member_still_peels() {
    use self_qualified_member::Tr;
    assert_eq!(self_qualified_member::Stmt(None).f(), 0);
}
