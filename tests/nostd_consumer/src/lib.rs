//! `no_std` fixture: a consumer that expands `#[decycle]` with default features off, so the
//! generated code is checked on a core-only target.
//!
//! It covers the setups supported without `std`:
//!
//!   * the `wrap_types` engine, which emits no runtime machinery;
//!   * the `unroll_traits` engine with `support_infinite_cycle = false`, which needs no re-entry
//!     registry (the registry is a `thread_local!`, so it needs `std`); and
//!   * the flatten-bounds engine, which only rewrites `where` clauses.
//!
//! It also announces a trait (`#[announce]` with `decycle::check`, via the `announce` feature)
//! and brings it into a module of each kind with `#[decycle] use`.
//!
//! Unbounded `unroll_traits` without `std` must fail with a diagnostic naming
//! `UnboundedReentryRequiresTheDecycleStdFeature`. This crate must build, so it does not check
//! that case.

#![no_std]

use decycle::decycle;

/// Structural engine: a classic `Expr` ↔ `Stmt` AST cycle.
#[decycle(wrap_types)]
pub mod structural_cycle {
    #[decycle]
    pub trait Eval {
        fn eval(&self) -> u32;
    }

    pub struct Expr(pub u32, pub Option<&'static Stmt>);
    pub struct Stmt(pub u32, pub Option<&'static Expr>);

    impl Eval for Expr
    where
        Stmt: Eval,
    {
        fn eval(&self) -> u32 {
            self.0 + self.1.map(|s| s.eval()).unwrap_or(0)
        }
    }

    impl Eval for Stmt
    where
        Expr: Eval,
    {
        fn eval(&self) -> u32 {
            self.0 + self.1.map(|e| e.eval()).unwrap_or(0)
        }
    }
}

/// Ranked engine, bounded, so it needs no registry.
#[decycle(support_infinite_cycle = false)]
pub mod ranked_bounded {
    #[decycle]
    pub trait Walk {
        fn walk(&self) -> u32;
    }

    pub struct A(pub u32);
    pub struct B(pub u32);

    impl Walk for A
    where
        B: Walk,
    {
        fn walk(&self) -> u32 {
            self.0
        }
    }

    impl Walk for B
    where
        A: Walk,
    {
        fn walk(&self) -> u32 {
            self.0
        }
    }
}

/// A trait announced with `decycle::check` in a `no_std` crate. `announce` is built here without
/// its `proc-macro-api` feature.
#[decycle::announce::announce(announce = ::decycle::announce, decycle::check)]
pub trait Announced {
    fn depth(&self) -> u32;
}

/// The same trait, announced for the `wrap_types` engine (`decycle::check(wrap_types)`).
#[decycle::announce::announce(announce = ::decycle::announce, decycle::check(wrap_types))]
pub trait AnnouncedStructural<T = u32> {
    fn depth(&self, t: T) -> u32;
}

/// `#[decycle] use` of announced traits, in both engines.
#[decycle(support_infinite_cycle = false)]
pub mod ranked_announced {
    #[decycle]
    use super::Announced;

    pub struct A(pub u32);
    pub struct B(pub u32);

    impl Announced for A
    where
        B: Announced,
    {
        fn depth(&self) -> u32 {
            self.0
        }
    }

    impl Announced for B
    where
        A: Announced,
    {
        fn depth(&self) -> u32 {
            self.0
        }
    }
}

#[decycle(wrap_types)]
pub mod structural_announced {
    #[decycle]
    use super::AnnouncedStructural;

    pub struct A(pub u32);
    pub struct B(pub u32);

    impl AnnouncedStructural for A
    where
        B: AnnouncedStructural,
    {
        fn depth(&self, t: u32) -> u32 {
            self.0 + t
        }
    }

    impl AnnouncedStructural for B
    where
        A: AnnouncedStructural,
    {
        fn depth(&self, t: u32) -> u32 {
            self.0 + t
        }
    }
}

/// `module = path` in both engines: the qualified items, an announced one among them, and the check
/// that the path names the module (spelled with `::core`, so it builds on a core-only target).
#[decycle(wrap_types, module = crate::structural_module_path)]
pub mod structural_module_path {
    #[decycle]
    pub trait Eval {
        fn eval(&self) -> u32;
    }

    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct Expr(pub u32, pub ::core::option::Option<&'static self::Stmt>);
    pub struct Stmt(pub u32, pub Option<&'static Expr>);

    impl Eval for Expr
    where
        Stmt: Eval,
    {
        fn eval(&self) -> u32 {
            self.0 + self.1.map(|s| s.eval()).unwrap_or(0)
        }
    }

    impl Eval for Stmt
    where
        Expr: Eval,
    {
        fn eval(&self) -> u32 {
            self.0 + self.1.map(|e| e.eval()).unwrap_or(0)
        }
    }
}

#[decycle(support_infinite_cycle = false, module = crate::ranked_module_path)]
pub mod ranked_module_path {
    #[decycle]
    pub trait Walk {
        fn walk(&self) -> u32;
    }

    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct A(pub u32, pub ::core::option::Option<&'static B>);
    pub struct B(pub u32);

    impl Walk for A
    where
        B: Walk,
    {
        fn walk(&self) -> u32 {
            self.0
        }
    }

    impl Walk for B
    where
        A: Walk,
    {
        fn walk(&self) -> u32 {
            self.0
        }
    }
}

/// A trait with a rule, announced in a `no_std` crate: `&'static T` needs `T: Sized2`.
#[decycle::announce::announce(
    announce = ::decycle::announce,
    meta = decycle::rules((&'static $t:ty) => { $t: crate::Sized2 })
)]
pub trait Sized2 {
    fn size2(&self) -> u32;
}

impl<T: Sized2> Sized2 for &'static T {
    fn size2(&self) -> u32 {
        (**self).size2()
    }
}

/// The flatten-bounds engine, with a `#[decycle] use` of an announced trait and an announced type
/// of its own.
#[decycle(flatten_bounds, module = crate::flatten_bounds_cycle)]
pub mod flatten_bounds_cycle {
    #[decycle]
    use super::Sized2;

    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct Expr(pub u32, pub ::core::option::Option<&'static Stmt>);
    pub struct Stmt(pub u32, pub Option<&'static Expr>);

    // Through the rule of `&'static T`.
    impl Sized2 for Expr
    where
        &'static Stmt: Sized2,
    {
        fn size2(&self) -> u32 {
            self.0 + self.1.map(|s| s.size2()).unwrap_or(0)
        }
    }

    impl Sized2 for Stmt
    where
        Expr: Sized2,
    {
        fn size2(&self) -> u32 {
            self.0 + self.1.map(|e| e.size2()).unwrap_or(0)
        }
    }
}
