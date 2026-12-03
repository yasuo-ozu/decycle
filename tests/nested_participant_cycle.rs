//! A cycle through a container that implements the cyclic trait itself.
//!
//! `Expr: Tr` is stated as `Wrap<Stmt>: Tr`, and `Wrap` has a blanket `impl<T: Tr> Tr for
//! Wrap<T>`. So the obligation walks `Expr -> Wrap<Stmt> -> Stmt -> Wrap<Expr> -> Expr` and
//! overflows (E0275) without decycle. The structural engine breaks it, so this compiles and runs.
//!
//! It is the program behind the obligation-graph unit tests (`decycle-impl/src/analysis`). `Wrap`
//! is a participant itself, and its bound must keep the nested `Stmt`/`Expr` endpoints.

#[decycle::decycle(structural)]
mod structural {
    #[decycle]
    pub trait Tr {
        fn depth(&self) -> u32;
    }

    pub struct Wrap<T>(pub T);

    pub enum Expr {
        Lit,
        Nest(Box<Stmt>),
    }
    pub enum Stmt {
        E(Box<Expr>),
    }

    impl<T: Tr> Tr for Wrap<T> {
        fn depth(&self) -> u32 {
            self.0.depth()
        }
    }

    impl Tr for Expr
    where
        Wrap<Stmt>: Tr,
    {
        fn depth(&self) -> u32 {
            match self {
                Expr::Lit => 0,
                Expr::Nest(s) => s.depth() + 1,
            }
        }
    }

    impl Tr for Stmt
    where
        Wrap<Expr>: Tr,
    {
        fn depth(&self) -> u32 {
            match self {
                Stmt::E(e) => e.depth(),
            }
        }
    }
}

// Only the structural engine is tested here. Under the ranked engine the same module overflows
// (`Wrap<Expr>: TrRanked<()>`): the blanket `impl<T: Tr> Tr for Wrap<T>` is not rank-lowered, so
// the rank chain runs through a link that is not lowered.

macro_rules! check {
    ($m:ident) => {{
        use $m::{Expr, Stmt, Tr, Wrap};
        // ( ( ( Lit ) ) ) — three turns of the Expr <-> Stmt cycle.
        let e = Expr::Nest(Box::new(Stmt::E(Box::new(Expr::Nest(Box::new(Stmt::E(
            Box::new(Expr::Lit),
        )))))));
        assert_eq!(e.depth(), 2);
        // The container's own impl is still usable, and still forwards.
        assert_eq!(Wrap(Expr::Lit).depth(), 0);
        assert_eq!(Wrap(Stmt::E(Box::new(Expr::Lit))).depth(), 0);
    }};
}

#[test]
fn the_structural_engine_breaks_a_cycle_through_a_participating_container() {
    check!(structural);
}
