//! Each check for "is this name the module's cycle item?" must consult scope, not only compare
//! idents or last path segments.

#![allow(dead_code)] // codegen fixtures: variants are built, never read
use decycle::decycle;

/// An impl's own generic param that shadows a cycle-head name is not rewritten to the module's
/// alias of the struct. The param `Stmt` below must stay the param (else E0207, E0277, overflow).
mod shadowed_generic_param {
    use super::decycle;

    #[decycle]
    mod m {
        #[decycle]
        pub trait Tr {
            fn f(&self) -> usize;
        }
        pub struct Stmt(pub Option<Box<Wrap<i64>>>);
        pub struct Wrap<T>(pub T);
        impl Tr for Stmt
        where
            Wrap<i64>: Tr,
        {
            fn f(&self) -> usize {
                self.0.as_ref().map(|w| w.f()).unwrap_or(1)
            }
        }
        // The parameter deliberately shadows the cycle head `Stmt`.
        impl<Stmt> Tr for Wrap<Stmt>
        where
            Stmt: Copy,
        {
            fn f(&self) -> usize {
                2
            }
        }
    }

    #[test]
    fn shadowing_param_is_not_aliased_to_the_struct() {
        use m::Tr;
        assert_eq!(m::Stmt(None).f(), 1);
        assert_eq!(m::Stmt(Some(Box::new(m::Wrap(0)))).f(), 2);
        assert_eq!(m::Wrap(0i64).f(), 2);
    }
}

/// A cycle-head name inside a std macro call (`matches!(self, Stmt::Leaf)`) is re-emitted under
/// the helper module's double glob. There the bare name is ambiguous if an outer scope also
/// defines it (E0659), so the alias pass also rewrites allowlisted expression macro tokens.
mod cycle_head_in_macro_tokens {
    use super::decycle;

    // The same name in the enclosing scope makes the double glob ambiguous.
    #[allow(dead_code)]
    pub struct Stmt;

    #[decycle]
    mod m {
        #[decycle]
        pub trait Tr {
            fn f(&self) -> usize;
        }
        pub enum Stmt {
            Leaf,
            Node(Box<Expr>),
        }
        pub struct Expr(pub Option<Box<Stmt>>);
        impl Tr for Stmt
        where
            Expr: Tr,
        {
            fn f(&self) -> usize {
                if matches!(self, Stmt::Leaf) {
                    1
                } else {
                    0
                }
            }
        }
        impl Tr for Expr
        where
            Stmt: Tr,
        {
            fn f(&self) -> usize {
                self.0.as_ref().map(|s| s.f()).unwrap_or(2)
            }
        }
    }

    #[test]
    fn macro_tokens_resolve_the_local_cycle_head() {
        use m::Tr;
        assert_eq!(m::Stmt::Leaf.f(), 1);
        assert_eq!(m::Stmt::Node(Box::new(m::Expr(None))).f(), 0);
        assert_eq!(m::Expr(Some(Box::new(m::Stmt::Leaf))).f(), 1);
        assert_eq!(m::Expr(None).f(), 2);
    }
}

/// A macro that treats idents as data keeps its tokens as written: `stringify!` keeps the user's
/// spelling, even for a cycle-head name. There is no outer shadow here, so the bare name
/// resolves through the glob.
mod stringify_is_left_verbatim {
    use super::decycle;

    #[decycle]
    mod m {
        #[decycle]
        pub trait Tr {
            fn name(&self) -> &'static str;
        }
        pub struct Stmt(pub Option<Box<Expr>>);
        pub struct Expr;
        impl Tr for Stmt
        where
            Expr: Tr,
        {
            fn name(&self) -> &'static str {
                stringify!(Stmt)
            }
        }
        impl Tr for Expr
        where
            Stmt: Tr,
        {
            fn name(&self) -> &'static str {
                // A non-allowlisted macro inside an allowlisted one: the inner `stringify!`
                // tokens stay as written too.
                assert_eq!(stringify!(Stmt), "Stmt");
                stringify!(Expr)
            }
        }
    }

    #[test]
    fn stringify_keeps_the_user_spelling() {
        use m::Tr;
        assert_eq!(m::Stmt(None).name(), "Stmt");
        assert_eq!(m::Expr.name(), "Expr");
    }
}
