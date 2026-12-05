//! The structural engine copies the generics and predicates of what it wraps and asserts about.

use decycle::decycle;

/// The terminator wraps the natural type, so it has exactly the same bounds.
///
/// `__ExprTerm<S>(Expr<S>)` is well-formed only if `S` meets what `Expr<S>` needs (else E0277 on
/// the generated struct). Both spellings are covered: `S: Clone` inline and `S: Default` in the
/// `where` clause.
mod terminator_carries_predicates {
    use super::*;

    #[decycle(structural)]
    mod ast {
        #[decycle]
        pub trait Tr {
            fn total(&self) -> usize;
        }

        pub enum Expr<S: Clone>
        where
            S: Default,
        {
            Leaf(S),
            Nest(Box<Expr<S>>),
        }

        // The cyclic bound below is wrapped, so structural strips it and asserts that the
        // container forwards the trait (see the `wrapped_bound_not_forwarded` case in
        // `tests/ui.rs`). This impl forwards it, like syan's `Box<T>: Parse<Atom>`.
        impl<T: Tr> Tr for Box<T> {
            fn total(&self) -> usize {
                (**self).total()
            }
        }

        impl<S: Clone + Default> Tr for Expr<S>
        where
            Box<Expr<S>>: Tr,
        {
            fn total(&self) -> usize {
                match self {
                    Expr::Leaf(_) => 1,
                    Expr::Nest(inner) => inner.total() + 1,
                }
            }
        }
    }

    #[test]
    fn compiles_and_runs() {
        use ast::{Expr, Tr};
        let e = Expr::Nest(Box::new(Expr::Nest(Box::new(Expr::Leaf(0u8)))));
        assert_eq!(e.total(), 3);
    }
}

/// The forwarding assertion is skipped when the stripped bound mentions an impl generic, even
/// only in an associated-type binding.
///
/// `Box<Expr<X>>: Tr<Assoc = X>` is a wrapped cyclic bound. The `const _` forwarding assertion is
/// generic only over the container's element, so `X` is not in scope there (E0412). This shape is
/// common: syan's `Spanned` derive always makes `Spanned<Span = __Syan_Span>`.
mod assoc_binding_keeps_the_guard_honest {
    use super::*;

    #[decycle(structural)]
    mod ast {
        #[decycle]
        pub trait Tr {
            type Assoc;
            fn get(&self) -> Self::Assoc;
        }

        pub enum Expr<X> {
            Leaf(X),
            Nest(Box<Expr<X>>),
        }

        impl<X: Clone + Default> Tr for Expr<X>
        where
            Box<Expr<X>>: Tr<Assoc = X>,
        {
            type Assoc = X;

            fn get(&self) -> X {
                match self {
                    Expr::Leaf(x) => x.clone(),
                    Expr::Nest(inner) => inner.get(),
                }
            }
        }
    }

    #[test]
    fn compiles_and_runs() {
        use ast::{Expr, Tr};
        let e: Expr<u8> = Expr::Nest(Box::new(Expr::Leaf(7)));
        assert_eq!(e.get(), 7);
    }
}
